//! Developer AI Knowledge Base (LLM Wiki) & Encrypted Secret Vault modal state (`DomainTab::Vault`):
//! - Main page (`DomainTab::Vault`): 100% pure native Markdown LLM Wiki (`raw/`, `wiki/`,
//!   `index.md`, `log.md`, `SCHEMA.md`), FTS5 search, backlinks, and live AgentStage curation.
//! - Global modal (`Ctrl+Shift+K` or sidebar/badge trigger): Encrypted Secret Vault for
//!   OS-encrypted passwords/tokens/API keys, terminal `sudo` autofill, and `secret://` refs.

mod render;
mod wiki_render;

use std::path::PathBuf;
use std::sync::Arc;

use aio_platform::ssh::Host;
use aio_workbench::{
    VaultEntry, VaultEntryDraft, VaultEntryKind, VaultEnv, VaultSecretField, VaultSecretPayload,
    VaultTerminalBinding, WikiDocument, WikiDocumentSummary, WikiSearchHit, WikiSection,
    WorkbenchService, create_raw_capture, delete_wiki_document, ensure_wiki_layout,
    list_wiki_documents, parse_tags, read_wiki_document, resolve_wikilink_path, score_vault_entry,
    search_wiki, write_wiki_document,
};
use crate::views::markdown_editor::{MarkdownEditorMode, new_markdown_editor_state};
use crate::views::modals::vault_picker::VaultPickerContext;
use gpui::{AppContext as _, ClipboardItem, Context, Entity, EventEmitter, Subscription, Window};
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
    pub(super) wiki_root_editing: bool,
    pub(super) wiki_root_input: Entity<InputState>,
    pub(super) wiki_docs: Vec<WikiDocumentSummary>,
    pub(super) wiki_search_input: Entity<InputState>,
    pub(super) wiki_search_hits: Vec<WikiSearchHit>,
    pub(super) selected_doc_path: Option<String>,
    pub(super) active_doc: Option<WikiDocument>,
    pub(super) doc_editing: bool,
    pub(super) doc_editor_input: Entity<EditorState>,
    pub(super) doc_editor_mode: MarkdownEditorMode,
    pub(super) doc_dirty: bool,
    pub(super) confirm_delete_doc: Option<String>,

    // Quick Raw Capture (Inbox) composer state
    pub(super) capture_open: bool,
    pub(super) capture_title_input: Entity<InputState>,
    pub(super) capture_body_input: Entity<EditorState>,
    pub(super) capture_editor_mode: MarkdownEditorMode,
    pub(super) capture_error: Option<String>,

    // Encrypted Secret Vault state (DPAPI / Keychain / sudo autofill)
    pub(super) entries: Vec<VaultEntry>,
    pub(super) ssh_hosts: Vec<Host>,
    pub(super) env_filter: Option<VaultEnv>,
    pub(super) search_input: Entity<InputState>,
    pub(super) selected_id: Option<String>,

    pub(super) revealed_id: Option<String>,
    pub(super) revealed_payload: Option<VaultSecretPayload>,
    pub(super) confirm_delete_id: Option<String>,

    // Create / edit secret form state (rendered inside the unified Secrets modal)
    pub(super) editing: bool,
    pub(super) editing_id: Option<String>,
    pub(super) form_show_extra_secrets: bool,
    pub(super) form_env: Option<VaultEnv>,
    pub(super) form_tags: Vec<String>,
    pub(super) form_pinned: bool,
    pub(super) form_binding: Option<VaultTerminalBinding>,
    pub(super) form_has_existing_secret: bool,
    pub(super) form_secret_dirty: bool,
    pub(super) form_error: Option<String>,

    pub(super) title_input: Entity<InputState>,
    pub(super) tags_input: Entity<InputState>,
    pub(super) username_input: Entity<InputState>,
    pub(super) target_input: Entity<InputState>,
    pub(super) secret_input: Entity<InputState>,
    pub(super) extra_secrets_input: Entity<TextareaState>,
    pub(super) notes_input: Entity<TextareaState>,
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
        let ssh_hosts = service.load_hosts().unwrap_or_default();
        let selected_id = entries
            .iter()
            .find(|e| e.kind == VaultEntryKind::Secret)
            .map(|e| e.id.clone());

        let wiki_root = service.wiki_root();
        let _ = ensure_wiki_layout(&wiki_root);
        let wiki_docs = list_wiki_documents(&wiki_root).unwrap_or_default();
        let initial_doc_path = wiki_docs
            .iter()
            .find(|d| d.rel_path == "index.md")
            .or_else(|| wiki_docs.first())
            .map(|d| d.rel_path.clone());
        let active_doc = initial_doc_path
            .as_deref()
            .and_then(|p| read_wiki_document(&wiki_root, p, &wiki_docs).ok());

        let wiki_root_input = cx.new(|cx| {
            let mut st = InputState::new(window, cx).placeholder("输入本地知识库文件夹路径...");
            st.set_value(wiki_root.to_string_lossy().into_owned(), window, cx);
            st
        });
        let wiki_search_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("全文检索 Wiki / 收件箱 / 标签..."));
        let doc_editor_input = cx.new(|cx| {
            new_markdown_editor_state(
                "输入 Markdown 正文，支持 [[双向链接]] 与 secret://<凭据名>（Ctrl+F 可页内搜索）...",
                highlighter_factory.clone(),
                window,
                cx,
            )
        });
        let capture_title_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("标题（可选，留空自动按时间命名）...")
        });
        let capture_body_input = cx.new(|cx| {
            new_markdown_editor_state(
                "随手粘贴文档、报错日志、排查记录、会议纪要或任何零散想法...\n支持 Markdown 语法高亮、折叠与 Ctrl+F 搜索；点击上方「保存并让 AI 整理」即可自动归档进 Wiki",
                highlighter_factory,
                window,
                cx,
            )
        });

        let search_input = cx.new(|cx| InputState::new(window, cx).placeholder("检索凭据名 / 账号 / 标签..."));
        let title_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("输入凭据名称，如：WSL sudo 密码 / 测试环境 MySQL..."));
        let tags_input = cx.new(|cx| InputState::new(window, cx).placeholder("输入标签后按回车"));
        let username_input = cx.new(|cx| InputState::new(window, cx).placeholder("用户名 / 账号 / AppID"));
        let target_input = cx.new(|cx| InputState::new(window, cx).placeholder("主机 / 地址 / URL"));
        let secret_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("输入密码、Token 或密钥")
                .masked(true)
        });
        let extra_secrets_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("每行 名称=值（例如 AK=xxx）")
                .rows(3)
        });
        let notes_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("补充使用说明、适用范围或轮换周期...")
                .rows(5)
        });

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
        let sub_wiki_root =
            cx.subscribe_in(&wiki_root_input, window, |this, _, event: &InputEvent, window, cx| {
                if !this.wiki_root_editing {
                    return;
                }
                match event {
                    InputEvent::PressEnter { .. } => {
                        this.confirm_wiki_root_change(window, cx);
                    }
                    InputEvent::Blur => {
                        this.wiki_root_editing = false;
                        cx.notify();
                    }
                    _ => {}
                }
            });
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
        let sub_secret = cx.subscribe_in(&secret_input, window, |this, _, event: &InputEvent, window, cx| match event {
            InputEvent::Change => {
                this.form_secret_dirty = true;
                cx.notify();
            }
            InputEvent::PressEnter { .. } if this.editing => {
                this.save_form(window, cx);
            }
            _ => {}
        });
        let sub_tags = cx.subscribe_in(&tags_input, window, |this, _, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) && this.editing {
                this.add_form_tags(window, cx);
            }
        });
        let sub_extra =
            cx.subscribe_in(&extra_secrets_input, window, |this, _, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    this.form_secret_dirty = true;
                    cx.notify();
                }
            });

        Self {
            service,
            wiki_root,
            wiki_root_editing: false,
            wiki_root_input,
            wiki_docs,
            wiki_search_input,
            wiki_search_hits: Vec::new(),
            selected_doc_path: initial_doc_path,
            active_doc,
            doc_editing: false,
            doc_editor_input,
            doc_editor_mode: MarkdownEditorMode::Split,
            doc_dirty: false,
            confirm_delete_doc: None,
            capture_open: false,
            capture_title_input,
            capture_body_input,
            capture_editor_mode: MarkdownEditorMode::Edit,
            capture_error: None,
            entries,
            ssh_hosts,
            env_filter: None,
            search_input,
            selected_id,
            revealed_id: None,
            revealed_payload: None,
            confirm_delete_id: None,
            editing: false,
            editing_id: None,
            form_show_extra_secrets: false,
            form_env: None,
            form_tags: Vec::new(),
            form_pinned: false,
            form_binding: None,
            form_has_existing_secret: false,
            form_secret_dirty: false,
            form_error: None,
            title_input,
            tags_input,
            username_input,
            target_input,
            secret_input,
            extra_secrets_input,
            notes_input,
            _subs: vec![
                sub_wiki_search,
                sub_doc_editor,
                sub_capture_body,
                sub_wiki_root,
                sub_search,
                sub_secret,
                sub_tags,
                sub_extra,
            ],
        }
    }

    pub fn raw_doc_count(&self) -> usize {
        self.wiki_docs
            .iter()
            .filter(|d| d.section == WikiSection::Raw)
            .count()
    }

    pub fn open_wiki_doc_by_path(&mut self, rel_path: String, cx: &mut Context<Self>) {
        self.open_wiki_doc(rel_path, cx);
    }

    pub fn handle_escape(&mut self, cx: &mut Context<Self>) -> bool {
        if self.wiki_root_editing {
            self.wiki_root_editing = false;
            cx.notify();
            return true;
        }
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
        self.ssh_hosts = self.service.load_hosts().unwrap_or_default();
        if let Some(sel) = &self.selected_id
            && !self
                .entries
                .iter()
                .any(|e| e.kind == VaultEntryKind::Secret && &e.id == sel)
        {
            self.selected_id = self
                .entries
                .iter()
                .find(|e| e.kind == VaultEntryKind::Secret)
                .map(|e| e.id.clone());
            self.clear_revealed();
        }
        if self.selected_id.is_none() {
            self.selected_id = self
                .entries
                .iter()
                .find(|e| e.kind == VaultEntryKind::Secret)
                .map(|e| e.id.clone());
        }
        self.reload_wiki(cx);
    }

    pub fn reload_wiki(&mut self, cx: &mut Context<Self>) {
        self.wiki_root = self.service.wiki_root();
        let _ = ensure_wiki_layout(&self.wiki_root);
        self.wiki_docs = list_wiki_documents(&self.wiki_root).unwrap_or_default();
        if let Some(path) = self.selected_doc_path.clone() {
            if self.wiki_docs.iter().any(|d| d.rel_path == path) {
                self.active_doc =
                    read_wiki_document(&self.wiki_root, &path, &self.wiki_docs).ok();
            } else {
                self.selected_doc_path = self
                    .wiki_docs
                    .iter()
                    .find(|d| d.rel_path == "index.md")
                    .or_else(|| self.wiki_docs.first())
                    .map(|d| d.rel_path.clone());
                self.active_doc = self
                    .selected_doc_path
                    .as_deref()
                    .and_then(|p| read_wiki_document(&self.wiki_root, p, &self.wiki_docs).ok());
            }
        } else if let Some(first) = self
            .wiki_docs
            .iter()
            .find(|d| d.rel_path == "index.md")
            .or_else(|| self.wiki_docs.first())
        {
            self.selected_doc_path = Some(first.rel_path.clone());
            self.active_doc =
                read_wiki_document(&self.wiki_root, &first.rel_path, &self.wiki_docs).ok();
        }
        self.refresh_wiki_search(cx);
        cx.notify();
    }

    pub(super) fn refresh_wiki_search(&mut self, cx: &Context<Self>) {
        let q = self.wiki_search_input.read(cx).value().trim().to_owned();
        if q.is_empty() {
            self.wiki_search_hits.clear();
        } else {
            self.wiki_search_hits = search_wiki(&self.wiki_root, &q, 24).unwrap_or_default();
        }
    }

    pub(super) fn open_wiki_doc(&mut self, rel_path: String, cx: &mut Context<Self>) {
        self.capture_open = false;
        self.doc_editing = false;
        self.doc_dirty = false;
        self.confirm_delete_doc = None;
        self.selected_doc_path = Some(rel_path.clone());
        self.active_doc = read_wiki_document(&self.wiki_root, &rel_path, &self.wiki_docs).ok();
        cx.notify();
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
        match write_wiki_document(&self.wiki_root, &path, &body, false) {
            Ok(_) => {
                self.doc_editing = false;
                self.doc_dirty = false;
                self.reload_wiki(cx);
                cx.emit(VaultEvent::Toast(format!("已保存 {path}")));
            }
            Err(err) => {
                cx.emit(VaultEvent::Toast(format!("{err}")));
            }
        }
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

    pub(super) fn save_raw_capture(
        &mut self,
        trigger_ai_ingest: bool,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let title = self.capture_title_input.read(cx).value().to_string();
        let body = self.capture_body_input.read(cx).value().to_string();
        if body.trim().is_empty() {
            self.capture_error = Some("请输入或粘贴需要沉淀的原始内容".to_owned());
            cx.notify();
            return;
        }
        match create_raw_capture(&self.wiki_root, &title, &body) {
            Ok(rel_path) => {
                self.capture_open = false;
                self.capture_error = None;
                self.reload_wiki(cx);
                self.open_wiki_doc(rel_path.clone(), cx);
                if trigger_ai_ingest {
                    cx.emit(VaultEvent::TriggerWikiIngest {
                        raw_paths: vec![rel_path],
                    });
                } else {
                    cx.emit(VaultEvent::Toast("已保存到收件箱 (raw/)".to_owned()));
                }
            }
            Err(err) => {
                self.capture_error = Some(format!("{err}"));
                cx.notify();
            }
        }
    }

    pub(super) fn confirm_wiki_root_change(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let raw = self.wiki_root_input.read(cx).value().trim().to_owned();
        let next = if raw.is_empty() { None } else { Some(raw) };
        match self.service.set_wiki_root(next) {
            Ok(resolved) => {
                self.wiki_root_editing = false;
                self.wiki_root = resolved.clone();
                self.wiki_root_input.update(cx, |s, cx| {
                    s.set_value(resolved.to_string_lossy().into_owned(), window, cx);
                });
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

    pub(super) fn delete_selected_wiki_doc(&mut self, rel_path: &str, cx: &mut Context<Self>) {
        match delete_wiki_document(&self.wiki_root, rel_path) {
            Ok(()) => {
                self.confirm_delete_doc = None;
                self.doc_editing = false;
                self.reload_wiki(cx);
                cx.emit(VaultEvent::Toast(format!("已删除 {rel_path}")));
            }
            Err(err) => {
                cx.emit(VaultEvent::Toast(format!("{err}")));
            }
        }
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
        self.ssh_hosts = self.service.load_hosts().unwrap_or_default();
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
                    e.kind == VaultEntryKind::Secret
                        && (e.title.to_ascii_lowercase() == needle
                            || e.title.to_ascii_lowercase().replace(' ', "-") == needle
                            || e.title.to_ascii_lowercase().contains(&needle))
                })
                .map(|e| e.id.clone());
            if matched.is_some() {
                self.selected_id = matched;
            }
        }
        let valid = self.selected_id.as_deref().is_some_and(|id| {
            self.entries
                .iter()
                .any(|e| e.kind == VaultEntryKind::Secret && e.id == id)
        });
        if !valid {
            self.selected_id = self
                .entries
                .iter()
                .find(|e| e.kind == VaultEntryKind::Secret)
                .map(|e| e.id.clone());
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
                    submit_enter: true,
                });
            }
            VaultPickerContext::Agent => {
                cx.emit(VaultEvent::AttachEntryToAgent {
                    entry: Box::new(entry),
                });
            }
            VaultPickerContext::General => {
                if entry.has_secret {
                    self.copy_primary_secret(&entry.id, cx);
                } else if !entry.username.trim().is_empty() {
                    self.copy_plain(&entry.id, "账号", entry.username.clone(), cx);
                } else {
                    self.copy_secret_ref(&entry.title, cx);
                }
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

    pub(super) fn legacy_non_secret_count(&self) -> usize {
        self.entries
            .iter()
            .filter(|e| e.kind != VaultEntryKind::Secret)
            .count()
    }

    pub(super) fn migrate_legacy_entries_to_wiki(&mut self, cx: &mut Context<Self>) {
        let legacy: Vec<VaultEntry> = self
            .entries
            .iter()
            .filter(|e| e.kind != VaultEntryKind::Secret)
            .cloned()
            .collect();
        if legacy.is_empty() {
            return;
        }
        let mut migrated = 0usize;
        for entry in legacy {
            let mut body = String::new();
            body.push_str(&format!("# {}\n\n", entry.title));
            body.push_str(&format!("- 迁移自旧版：{}\n", entry.kind.label_zh()));
            if let Some(env) = entry.env {
                body.push_str(&format!("- 环境：{}\n", env.label_zh()));
            }
            if !entry.tags.is_empty() {
                body.push_str(&format!("- 标签：{}\n", entry.tags.join(", ")));
            }
            if !entry.target.trim().is_empty() {
                body.push_str(&format!("- 地址：{}\n", entry.target.trim()));
            }
            body.push('\n');
            if !entry.content.trim().is_empty() {
                if entry.kind == VaultEntryKind::Command {
                    body.push_str("```bash\n");
                    body.push_str(entry.content.trim());
                    body.push_str("\n```\n\n");
                } else {
                    body.push_str(entry.content.trim());
                    body.push_str("\n\n");
                }
            }
            if !entry.notes.trim().is_empty() {
                body.push_str("## 备注\n\n");
                body.push_str(entry.notes.trim());
                body.push('\n');
            }
            if create_raw_capture(&self.wiki_root, &entry.title, &body).is_ok()
                && self.service.delete_vault_entry(&entry.id).is_ok()
            {
                migrated += 1;
            }
        }
        self.entries = self.service.list_vault_entries();
        self.reload_wiki(cx);
        if migrated > 0 {
            cx.emit(VaultEvent::Toast(format!(
                "已将 {migrated} 条旧笔记/命令/链接迁移至知识库收件箱 (raw/)"
            )));
        }
        cx.notify();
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
        self.form_show_extra_secrets = false;
        self.form_env = None;
        self.form_tags.clear();
        self.form_pinned = false;
        self.form_binding = None;
        self.form_has_existing_secret = false;
        self.form_secret_dirty = true;
        self.form_error = None;
        self.confirm_delete_id = None;
        self.ssh_hosts = self.service.load_hosts().unwrap_or_default();

        self.title_input.update(cx, |s, cx| s.set_value("", window, cx));
        self.tags_input.update(cx, |s, cx| s.set_value("", window, cx));
        self.username_input
            .update(cx, |s, cx| s.set_value("", window, cx));
        self.target_input.update(cx, |s, cx| s.set_value("", window, cx));
        self.secret_input.update(cx, |s, cx| {
            s.set_placeholder("输入密码、Token 或密钥", window, cx);
            s.set_value("", window, cx);
        });
        self.extra_secrets_input
            .update(cx, |s, cx| s.set_value("", window, cx));
        self.notes_input.update(cx, |s, cx| s.set_value("", window, cx));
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
        self.form_env = entry.env;
        self.form_tags = entry.tags.clone();
        self.form_pinned = entry.pinned;
        self.form_binding = entry.terminal_binding.clone();
        self.form_has_existing_secret = entry.has_secret || !entry.extra_secret_labels.is_empty();
        self.form_show_extra_secrets = !entry.extra_secret_labels.is_empty();
        self.form_error = None;
        self.confirm_delete_id = None;
        self.ssh_hosts = self.service.load_hosts().unwrap_or_default();

        let existing_secret = if self.form_has_existing_secret {
            self.service.load_vault_secret(&entry.id).ok().flatten()
        } else {
            None
        };

        self.title_input
            .update(cx, |s, cx| s.set_value(entry.title.clone(), window, cx));
        self.tags_input
            .update(cx, |s, cx| s.set_value("", window, cx));
        self.username_input
            .update(cx, |s, cx| s.set_value(entry.username.clone(), window, cx));
        self.target_input
            .update(cx, |s, cx| s.set_value(entry.target.clone(), window, cx));
        self.secret_input.update(cx, |s, cx| {
            let ph = if entry.has_secret {
                "留空保留原密码"
            } else {
                "输入密码、Token 或密钥"
            };
            s.set_placeholder(ph, window, cx);
            s.set_value(
                existing_secret
                    .as_ref()
                    .map(|p| p.primary.clone())
                    .unwrap_or_default(),
                window,
                cx,
            );
        });
        let extras_text = existing_secret
            .as_ref()
            .map(|p| format_extra_secrets(&p.extras))
            .unwrap_or_default();
        self.extra_secrets_input
            .update(cx, |s, cx| s.set_value(extras_text, window, cx));
        self.notes_input
            .update(cx, |s, cx| s.set_value(entry.notes.clone(), window, cx));
        // Reset dirty flag AFTER programmatically populating inputs.
        self.form_secret_dirty = false;
        self.title_input.update(cx, |s, cx| s.focus(window, cx));
        cx.notify();
    }

    pub(super) fn save_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let title = self.title_input.read(cx).value().trim().to_owned();
        if title.is_empty() {
            self.form_error = Some("请填写凭据名称".to_owned());
            self.title_input.update(cx, |s, cx| s.focus(window, cx));
            cx.notify();
            return;
        }
        let target = self.target_input.read(cx).value().trim().to_owned();

        let secret_update = {
            let primary = self.secret_input.read(cx).value().to_string();
            let extras = parse_extra_secrets(&self.extra_secrets_input.read(cx).value());
            if self.editing_id.is_some()
                && !self.form_secret_dirty
                && self.form_has_existing_secret
            {
                None
            } else {
                Some(VaultSecretPayload { primary, extras })
            }
        };

        let mut tags = self.form_tags.clone();
        append_vault_tags(&mut tags, &self.tags_input.read(cx).value());

        let draft = VaultEntryDraft {
            id: self.editing_id.clone(),
            kind: VaultEntryKind::Secret,
            title,
            env: self.form_env,
            tags,
            pinned: self.form_pinned,
            username: self.username_input.read(cx).value().trim().to_owned(),
            target,
            content: String::new(),
            notes: self.notes_input.read(cx).value().to_string(),
            terminal_binding: self.form_binding.clone(),
            secret_update,
        };

        match self.service.upsert_vault_entry(draft) {
            Ok(saved) => {
                self.editing = false;
                self.editing_id = None;
                self.form_error = None;
                self.selected_id = Some(saved.id.clone());
                self.clear_revealed();
                self.entries = self.service.list_vault_entries();
                cx.emit(VaultEvent::Toast(format!("已保存加密凭据「{}」", saved.title)));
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
                    self.selected_id = self
                        .entries
                        .iter()
                        .find(|e| e.kind == VaultEntryKind::Secret)
                        .map(|e| e.id.clone());
                }
                cx.emit(VaultEvent::Toast("已删除加密凭据".to_owned()));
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
        self.entries
            .iter()
            .filter(|e| e.kind == VaultEntryKind::Secret)
            .count()
    }

    pub(super) fn filtered_secrets(&self, cx: &Context<Self>) -> Vec<VaultEntry> {
        let query = self.search_input.read(cx).value().to_string();
        let mut scored: Vec<(i32, VaultEntry)> = self
            .entries
            .iter()
            .filter(|e| e.kind == VaultEntryKind::Secret)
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
        self.entries
            .iter()
            .find(|e| e.kind == VaultEntryKind::Secret && e.id == id)
            .cloned()
    }
}

pub(super) fn parse_extra_secrets(raw: &str) -> Vec<VaultSecretField> {
    raw.lines()
        .filter_map(|line| {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                return None;
            }
            let (k, v) = trimmed
                .split_once('=')
                .or_else(|| trimmed.split_once(':'))?;
            let label = k.trim();
            let value = v.trim();
            if label.is_empty() || value.is_empty() {
                return None;
            }
            Some(VaultSecretField {
                label: label.to_owned(),
                value: value.to_owned(),
            })
        })
        .collect()
}

pub(super) fn append_vault_tags(tags: &mut Vec<String>, raw: &str) {
    for tag in parse_tags(raw) {
        if !tags.iter().any(|existing| existing.eq_ignore_ascii_case(&tag)) {
            tags.push(tag);
        }
    }
}

pub(super) fn format_extra_secrets(fields: &[VaultSecretField]) -> String {
    fields
        .iter()
        .map(|f| format!("{}={}", f.label, f.value))
        .collect::<Vec<_>>()
        .join("\n")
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
