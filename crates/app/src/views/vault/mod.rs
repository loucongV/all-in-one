//! Developer Knowledge Base & Vault view (`DomainTab::Vault`):
//! manages structured Secrets (OS keyring/DPAPI), parameterized Commands (`{{var}}`),
//! Markdown Notes, and environment Quicklinks.

mod render;
mod wiki_render;
pub(crate) use render::{env_badge_colors, kind_icon};

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use aio_platform::ssh::Host;
use aio_workbench::{
    VaultEntry, VaultEntryDraft, VaultEntryKind, VaultEnv, VaultSecretField, VaultSecretPayload,
    VaultTerminalBinding, WikiAiStreamEvent, WikiAiTaskKind, WikiChangeKind, WikiChangeProposal,
    WikiDocument, WikiDocumentSummary, WikiSearchHit, WorkbenchService, append_log_entry,
    apply_proposal, compute_line_diff, create_raw_capture, delete_wiki_document,
    ensure_wiki_layout, list_wiki_documents, parse_tags, read_wiki_document,
    resolve_wikilink_path, scan_plaintext_secrets, score_vault_entry, search_wiki,
    write_wiki_document,
};
use crate::views::markdown_editor::MarkdownEditorMode;
use gpui::{AppContext as _, ClipboardItem, Context, Entity, EventEmitter, Subscription, Window};
use gpui_component::input::{InputEvent, InputState, TextareaState};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KnowledgePaneMode {
    Wiki,
    Secrets,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum WikiResizeTarget {
    Left,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum WikiAiRole {
    User,
    Assistant,
}

#[derive(Debug, Clone)]
pub(super) struct WikiAiMessage {
    pub id: String,
    pub role: WikiAiRole,
    pub kind: WikiAiTaskKind,
    pub text: String,
    pub tool_logs: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VaultFilter {
    All,
    Pinned,
    Kind(VaultEntryKind),
}

pub enum VaultEvent {
    FillSecretToTerminal {
        entry_id: String,
        submit_enter: bool,
    },
    SendCommandToTerminal {
        entry: VaultEntry,
        execute: bool,
    },
    AttachEntryToAgent {
        entry: VaultEntry,
    },
    OpenUrl(String),
    Toast(String),
}

impl EventEmitter<VaultEvent> for VaultView {}

pub struct VaultView {
    pub(super) service: Arc<WorkbenchService>,
    pub(super) mode: KnowledgePaneMode,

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
    pub(super) doc_editor_input: Entity<TextareaState>,
    pub(super) doc_editor_mode: MarkdownEditorMode,
    pub(super) doc_dirty: bool,
    pub(super) confirm_delete_doc: Option<String>,

    // Quick Raw Capture (Inbox) composer state
    pub(super) capture_open: bool,
    pub(super) capture_title_input: Entity<InputState>,
    pub(super) capture_body_input: Entity<TextareaState>,
    pub(super) capture_error: Option<String>,

    // New Wiki page inline state
    pub(super) new_page_open: bool,
    pub(super) new_page_name_input: Entity<InputState>,

    // Right AI Knowledge Base Manager + Diff Proposal review queue
    pub(super) wiki_left_width: f32,
    pub(super) wiki_ai_open: bool,
    pub(super) wiki_ai_width: f32,
    pub(super) wiki_resizing: Option<WikiResizeTarget>,
    pub(super) wiki_ai_input: Entity<InputState>,
    pub(super) wiki_ai_running: bool,
    pub(super) wiki_ai_status: Option<String>,
    pub(super) wiki_ai_active_kind: Option<WikiAiTaskKind>,
    pub(super) wiki_ai_messages: Vec<WikiAiMessage>,
    pub(super) pending_proposals: Vec<WikiChangeProposal>,
    pub(super) reviewing_proposals: bool,
    pub(super) selected_proposal_id: Option<String>,
    pub(super) staging_dir: Option<PathBuf>,

    // Encrypted Secret Vault state (DPAPI / Keychain / sudo autofill)
    pub(super) entries: Vec<VaultEntry>,
    pub(super) ssh_hosts: Vec<Host>,
    pub(super) filter: VaultFilter,
    pub(super) tag_filter: Option<String>,
    pub(super) search_input: Entity<InputState>,
    pub(super) selected_id: Option<String>,
    pub(super) detail_open: bool,

    pub(super) revealed_id: Option<String>,
    pub(super) revealed_payload: Option<VaultSecretPayload>,
    pub(super) confirm_delete_id: Option<String>,

    // Create / edit full-canvas editorial page state
    pub(super) editing: bool,
    pub(super) editing_id: Option<String>,
    pub(super) form_show_extra_secrets: bool,
    pub(super) form_md_mode: MarkdownEditorMode,
    pub(super) form_kind: VaultEntryKind,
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
    pub(super) content_input: Entity<TextareaState>,
    pub(super) notes_input: Entity<TextareaState>,
    _subs: Vec<Subscription>,
}

impl VaultView {
    pub fn new(service: Arc<WorkbenchService>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let entries = service.list_vault_entries();
        let ssh_hosts = service.load_hosts().unwrap_or_default();
        let selected_id = entries.first().map(|e| e.id.clone());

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
            TextareaState::new(window, cx)
                .placeholder("输入 Markdown 正文，支持 [[双向链接]] 与 secret://<凭据名>...")
                .rows(16)
        });
        let capture_title_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("标题（可选，留空自动按时间命名）...")
        });
        let capture_body_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("随手粘贴文档、报错日志、排查记录、会议纪要或任何零散想法...\n点击下方「保存并让 AI 整理」即可自动编译归档进 Wiki")
                .rows(14)
        });
        let new_page_name_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("页面名称，如：deploy/k8s-troubleshooting")
        });
        let wiki_ai_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("向 AI 提问或下达整理指令（Enter 发送）...")
        });

        let search_input = cx.new(|cx| InputState::new(window, cx).placeholder("搜索..."));
        let title_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("输入名称，如：WSL sudo 密码 / 测试环境 MySQL..."));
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
        let content_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("输入命令（支持 {{变量}} 占位符）或 Markdown 正文...")
                .rows(10)
        });
        let notes_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("补充使用说明、注意事项或相关背景...")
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
                    this.doc_dirty = true;
                    cx.notify();
                }
            });
        let sub_wiki_root =
            cx.subscribe_in(&wiki_root_input, window, |this, _, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) && this.wiki_root_editing {
                    this.confirm_wiki_root_change(window, cx);
                }
            });
        let sub_new_page =
            cx.subscribe_in(&new_page_name_input, window, |this, _, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) && this.new_page_open {
                    this.confirm_new_wiki_page(window, cx);
                }
            });
        let sub_wiki_ai =
            cx.subscribe_in(&wiki_ai_input, window, |this, _, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) && !this.wiki_ai_running {
                    this.submit_wiki_ai_prompt(WikiAiTaskKind::Query, window, cx);
                }
            });
        let sub_search = cx.subscribe_in(&search_input, window, |_, _, event: &InputEvent, _, cx| {
            if matches!(event, InputEvent::Change) {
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
            mode: KnowledgePaneMode::Wiki,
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
            capture_error: None,
            new_page_open: false,
            new_page_name_input,
            wiki_left_width: 264.0,
            wiki_ai_open: true,
            wiki_ai_width: 368.0,
            wiki_resizing: None,
            wiki_ai_input,
            wiki_ai_running: false,
            wiki_ai_status: None,
            wiki_ai_active_kind: None,
            wiki_ai_messages: Vec::new(),
            pending_proposals: Vec::new(),
            reviewing_proposals: false,
            selected_proposal_id: None,
            staging_dir: None,
            entries,
            ssh_hosts,
            filter: VaultFilter::All,
            tag_filter: None,
            search_input,
            selected_id,
            detail_open: false,
            revealed_id: None,
            revealed_payload: None,
            confirm_delete_id: None,
            editing: false,
            editing_id: None,
            form_show_extra_secrets: false,
            form_md_mode: MarkdownEditorMode::Edit,
            form_kind: VaultEntryKind::Secret,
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
            content_input,
            notes_input,
            _subs: vec![
                sub_wiki_search,
                sub_doc_editor,
                sub_wiki_root,
                sub_new_page,
                sub_wiki_ai,
                sub_search,
                sub_secret,
                sub_tags,
                sub_extra,
            ],
        }
    }

    pub fn handle_escape(&mut self, cx: &mut Context<Self>) -> bool {
        if self.wiki_root_editing {
            self.wiki_root_editing = false;
            cx.notify();
            return true;
        }
        if self.new_page_open {
            self.new_page_open = false;
            cx.notify();
            return true;
        }
        if self.capture_open {
            self.capture_open = false;
            self.capture_error = None;
            cx.notify();
            return true;
        }
        if self.reviewing_proposals {
            self.reviewing_proposals = false;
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
        if self.detail_open {
            self.detail_open = false;
            self.clear_revealed();
            cx.notify();
            return true;
        }
        false
    }

    pub fn reload(&mut self, cx: &mut Context<Self>) {
        self.entries = self.service.list_vault_entries();
        self.ssh_hosts = self.service.load_hosts().unwrap_or_default();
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

    pub(super) fn reload_wiki(&mut self, cx: &mut Context<Self>) {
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
        self.mode = KnowledgePaneMode::Wiki;
        self.capture_open = false;
        self.reviewing_proposals = false;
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
        self.mode = KnowledgePaneMode::Wiki;
        self.capture_open = true;
        self.reviewing_proposals = false;
        self.doc_editing = false;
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
        window: &mut Window,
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
                    self.wiki_ai_open = true;
                    self.run_wiki_ai_task(
                        WikiAiTaskKind::Ingest,
                        String::new(),
                        vec![rel_path],
                        window,
                        cx,
                    );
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

    pub(super) fn confirm_new_wiki_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let raw_name = self.new_page_name_input.read(cx).value().trim().to_owned();
        if raw_name.is_empty() {
            return;
        }
        let rel = if raw_name.starts_with("wiki/") || raw_name.starts_with("raw/") {
            raw_name.clone()
        } else {
            format!("wiki/{raw_name}")
        };
        let title = std::path::Path::new(&raw_name)
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or(raw_name);
        let today = chrono::Local::now().format("%Y-%m-%d");
        let template = format!(
            "---\ntitle: \"{}\"\ntype: concept\ntags: []\nupdated: \"{today}\"\n---\n\n# {}\n\n",
            title.replace('"', "'"),
            title
        );
        match write_wiki_document(&self.wiki_root, &rel, &template, false) {
            Ok(saved_path) => {
                self.new_page_open = false;
                self.new_page_name_input
                    .update(cx, |s, cx| s.set_value("", window, cx));
                self.reload_wiki(cx);
                self.open_wiki_doc(saved_path, cx);
                self.begin_edit_active_doc(window, cx);
            }
            Err(err) => {
                cx.emit(VaultEvent::Toast(format!("新建页面失败：{err}")));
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
                self.discard_all_proposals(cx);
                self.reload_wiki(cx);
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

    pub(super) fn submit_wiki_ai_prompt(
        &mut self,
        kind: WikiAiTaskKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = self.wiki_ai_input.read(cx).value().trim().to_owned();
        if matches!(kind, WikiAiTaskKind::Query | WikiAiTaskKind::Custom) && text.is_empty() {
            return;
        }
        self.wiki_ai_input
            .update(cx, |s, cx| s.set_value("", window, cx));
        self.run_wiki_ai_task(kind, text, Vec::new(), window, cx);
    }

    pub(super) fn run_wiki_ai_task(
        &mut self,
        kind: WikiAiTaskKind,
        user_input: String,
        raw_targets: Vec<String>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.wiki_ai_running {
            cx.emit(VaultEvent::Toast("AI 知识库管理员正在执行任务，请稍候".to_owned()));
            return;
        }
        self.wiki_ai_open = true;
        self.wiki_ai_running = true;
        self.wiki_ai_active_kind = Some(kind);
        self.wiki_ai_status = Some(format!("正在启动「{}」...", kind.label_zh()));

        let user_label = if !user_input.trim().is_empty() {
            user_input.trim().to_owned()
        } else if !raw_targets.is_empty() {
            format!("{}：{}", kind.label_zh(), raw_targets.join("、"))
        } else {
            kind.label_zh().to_owned()
        };
        self.wiki_ai_messages.push(WikiAiMessage {
            id: uuid::Uuid::new_v4().to_string(),
            role: WikiAiRole::User,
            kind,
            text: user_label,
            tool_logs: Vec::new(),
        });
        let assistant_msg_id = uuid::Uuid::new_v4().to_string();
        self.wiki_ai_messages.push(WikiAiMessage {
            id: assistant_msg_id.clone(),
            role: WikiAiRole::Assistant,
            kind,
            text: String::new(),
            tool_logs: Vec::new(),
        });
        cx.notify();

        let mut rx = self
            .service
            .spawn_wiki_agent_task(kind, user_input, raw_targets);

        cx.spawn(async move |weak, cx| {
            while let Some(ev) = rx.recv().await {
                let msg_id = assistant_msg_id.clone();
                let updated = weak.update(cx, |this, cx| match ev {
                    WikiAiStreamEvent::Status(s) => {
                        this.wiki_ai_status = Some(s);
                        cx.notify();
                    }
                    WikiAiStreamEvent::Delta(chunk) => {
                        if let Some(m) = this.wiki_ai_messages.iter_mut().find(|m| m.id == msg_id) {
                            m.text.push_str(&chunk);
                        }
                        cx.notify();
                    }
                    WikiAiStreamEvent::ToolActivity(act) => {
                        this.wiki_ai_status = Some(act.clone());
                        if let Some(m) = this.wiki_ai_messages.iter_mut().find(|m| m.id == msg_id)
                            && m.tool_logs.last().map(String::as_str) != Some(act.as_str())
                        {
                            m.tool_logs.push(act);
                        }
                        cx.notify();
                    }
                    WikiAiStreamEvent::Completed {
                        answer,
                        proposals,
                        staging_dir,
                    } => {
                        this.wiki_ai_running = false;
                        this.wiki_ai_status = None;
                        this.wiki_ai_active_kind = None;
                        if let Some(m) = this.wiki_ai_messages.iter_mut().find(|m| m.id == msg_id)
                            && m.text.trim().is_empty()
                        {
                            m.text = if answer.trim().is_empty() {
                                "已完成处理。".to_owned()
                            } else {
                                answer
                            };
                        }
                        if !proposals.is_empty() {
                            if let Some(old_stage) = this.staging_dir.take() {
                                let _ = std::fs::remove_dir_all(old_stage);
                            }
                            let count = proposals.len();
                            this.selected_proposal_id = proposals.first().map(|p| p.id.clone());
                            this.pending_proposals = proposals;
                            this.staging_dir = Some(staging_dir);
                            this.reviewing_proposals = true;
                            cx.emit(VaultEvent::Toast(format!(
                                "AI 生成了 {count} 处 Wiki 变更，请审阅 Diff 后采纳"
                            )));
                        }
                        cx.notify();
                    }
                    WikiAiStreamEvent::Failed(err) => {
                        this.wiki_ai_running = false;
                        this.wiki_ai_status = None;
                        this.wiki_ai_active_kind = None;
                        if let Some(m) = this.wiki_ai_messages.iter_mut().find(|m| m.id == msg_id) {
                            if !m.text.is_empty() {
                                m.text.push_str("\n\n");
                            }
                            m.text.push_str(&format!("**执行失败**：{err}"));
                        }
                        cx.emit(VaultEvent::Toast(format!("AI 知识库任务失败：{err}")));
                        cx.notify();
                    }
                });
                if updated.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    pub(super) fn save_ai_answer_as_proposal(&mut self, answer_text: &str, cx: &mut Context<Self>) {
        let trimmed = answer_text.trim();
        if trimmed.is_empty() {
            return;
        }
        let today = chrono::Local::now().format("%Y-%m-%d");
        let slug = format!("query-note-{}", chrono::Local::now().format("%H%M%S"));
        let rel_path = format!("wiki/{today}-{slug}.md");
        let content = format!(
            "---\ntitle: \"问答沉淀 ({today})\"\ntype: synthesis\ntags: [query]\nupdated: \"{today}\"\n---\n\n# 问答沉淀\n\n{trimmed}\n"
        );
        let diff_lines = compute_line_diff("", &content);
        let added_lines = diff_lines.len();
        let secret_warnings = scan_plaintext_secrets(&content);
        let proposal = WikiChangeProposal {
            id: uuid::Uuid::new_v4().to_string(),
            rel_path,
            kind: WikiChangeKind::Create,
            old_content: String::new(),
            new_content: content,
            added_lines,
            removed_lines: 0,
            diff_lines,
            secret_warnings,
        };
        self.selected_proposal_id = Some(proposal.id.clone());
        self.pending_proposals.push(proposal);
        self.reviewing_proposals = true;
        cx.emit(VaultEvent::Toast("已生成 Wiki 新增提案，请在 Diff 视图确认落盘".to_owned()));
        cx.notify();
    }

    pub(super) fn accept_proposal(&mut self, proposal_id: &str, cx: &mut Context<Self>) {
        let Some(pos) = self.pending_proposals.iter().position(|p| p.id == proposal_id) else {
            return;
        };
        let proposal = self.pending_proposals[pos].clone();
        if let Err(err) = apply_proposal(&self.wiki_root, &proposal) {
            cx.emit(VaultEvent::Toast(format!("采纳失败：{err}")));
            return;
        }
        self.pending_proposals.remove(pos);
        if self.pending_proposals.is_empty() {
            self.cleanup_staging();
            self.reviewing_proposals = false;
            self.selected_proposal_id = None;
        } else {
            self.selected_proposal_id = self.pending_proposals.first().map(|p| p.id.clone());
        }
        self.reload_wiki(cx);
        if proposal.kind != WikiChangeKind::Delete {
            self.selected_doc_path = Some(proposal.rel_path.clone());
            self.active_doc =
                read_wiki_document(&self.wiki_root, &proposal.rel_path, &self.wiki_docs).ok();
        }
        cx.emit(VaultEvent::Toast(format!("已采纳变更：{}", proposal.rel_path)));
        cx.notify();
    }

    pub(super) fn reject_proposal(&mut self, proposal_id: &str, cx: &mut Context<Self>) {
        self.pending_proposals.retain(|p| p.id != proposal_id);
        if self.pending_proposals.is_empty() {
            self.cleanup_staging();
            self.reviewing_proposals = false;
            self.selected_proposal_id = None;
        } else if self.selected_proposal_id.as_deref() == Some(proposal_id) {
            self.selected_proposal_id = self.pending_proposals.first().map(|p| p.id.clone());
        }
        cx.notify();
    }

    pub(super) fn accept_all_proposals(&mut self, cx: &mut Context<Self>) {
        let mut applied = 0usize;
        let mut blocked = 0usize;
        let mut touched_log = false;
        let mut remaining = Vec::new();
        let all = std::mem::take(&mut self.pending_proposals);
        for p in all {
            if p.rel_path == "log.md" {
                touched_log = true;
            }
            match apply_proposal(&self.wiki_root, &p) {
                Ok(()) => applied += 1,
                Err(_) => {
                    blocked += 1;
                    remaining.push(p);
                }
            }
        }
        if applied > 0 && !touched_log {
            let _ = append_log_entry(
                &self.wiki_root,
                WikiAiTaskKind::Ingest,
                &format!("采纳 {applied} 处 AI Wiki 变更"),
            );
        }
        self.pending_proposals = remaining;
        if self.pending_proposals.is_empty() {
            self.cleanup_staging();
            self.reviewing_proposals = false;
            self.selected_proposal_id = None;
        } else {
            self.selected_proposal_id = self.pending_proposals.first().map(|p| p.id.clone());
        }
        self.reload_wiki(cx);
        let msg = if blocked > 0 {
            format!("已采纳 {applied} 处变更，{blocked} 处因含疑似明文密钥被拦截")
        } else {
            format!("已全部采纳 {applied} 处 AI Wiki 变更")
        };
        cx.emit(VaultEvent::Toast(msg));
        cx.notify();
    }

    pub(super) fn discard_all_proposals(&mut self, cx: &mut Context<Self>) {
        self.pending_proposals.clear();
        self.selected_proposal_id = None;
        self.reviewing_proposals = false;
        self.cleanup_staging();
        cx.notify();
    }

    fn cleanup_staging(&mut self) {
        if let Some(dir) = self.staging_dir.take() {
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    pub(super) fn clear_revealed(&mut self) {
        self.revealed_id = None;
        self.revealed_payload = None;
    }

    pub(super) fn select_entry(&mut self, id: String, cx: &mut Context<Self>) {
        if self.selected_id.as_deref() == Some(id.as_str()) && self.detail_open {
            self.detail_open = false;
            self.clear_revealed();
            cx.notify();
            return;
        }
        if self.selected_id.as_deref() != Some(id.as_str()) {
            self.clear_revealed();
        }
        self.selected_id = Some(id);
        self.detail_open = true;
        self.confirm_delete_id = None;
        cx.notify();
    }

    pub(super) fn apply_kind_placeholders(
        &self,
        kind: VaultEntryKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let title_ph = match kind {
            VaultEntryKind::Secret => "输入凭证名称，如：WSL sudo 密码 / 测试环境 MySQL...",
            VaultEntryKind::Command => "输入命令名称，如：查看 Pod 实时日志...",
            VaultEntryKind::Note => "输入笔记标题，如：线上故障排查手册...",
            VaultEntryKind::Link => "输入链接名称，如：测试环境 Kibana 控制台...",
        };
        let content_ph = match kind {
            VaultEntryKind::Command => "输入命令模板，支持 {{变量名}} 占位符（发送终端前自动弹窗填空）...",
            VaultEntryKind::Note => "输入 Markdown 正文，支持标题、列表、表格、代码块与任务清单...",
            _ => "输入正文内容...",
        };
        self.title_input
            .update(cx, |s, cx| s.set_placeholder(title_ph, window, cx));
        self.content_input
            .update(cx, |s, cx| s.set_placeholder(content_ph, window, cx));
    }

    pub(super) fn set_form_kind(
        &mut self,
        kind: VaultEntryKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.form_kind = kind;
        self.form_md_mode = if kind == VaultEntryKind::Note {
            MarkdownEditorMode::Split
        } else {
            MarkdownEditorMode::Edit
        };
        self.apply_kind_placeholders(kind, window, cx);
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

    pub fn start_new_entry(
        &mut self,
        kind: VaultEntryKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.clear_revealed();
        self.editing = true;
        self.editing_id = None;
        self.form_show_extra_secrets = false;
        self.form_md_mode = if kind == VaultEntryKind::Note {
            MarkdownEditorMode::Split
        } else {
            MarkdownEditorMode::Edit
        };
        self.form_kind = kind;
        self.form_env = None;
        self.form_tags.clear();
        self.form_pinned = false;
        self.form_binding = None;
        self.form_has_existing_secret = false;
        self.form_secret_dirty = true;
        self.form_error = None;
        self.confirm_delete_id = None;
        self.ssh_hosts = self.service.load_hosts().unwrap_or_default();

        self.apply_kind_placeholders(kind, window, cx);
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
        self.content_input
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
        self.form_kind = entry.kind;
        self.form_env = entry.env;
        self.form_tags = entry.tags.clone();
        self.form_pinned = entry.pinned;
        self.form_binding = entry.terminal_binding.clone();
        self.form_has_existing_secret = entry.has_secret || !entry.extra_secret_labels.is_empty();
        self.form_show_extra_secrets = !entry.extra_secret_labels.is_empty();
        self.form_md_mode = if entry.kind == VaultEntryKind::Note {
            MarkdownEditorMode::Split
        } else {
            MarkdownEditorMode::Edit
        };
        self.apply_kind_placeholders(entry.kind, window, cx);
        self.form_error = None;
        self.confirm_delete_id = None;
        self.ssh_hosts = self.service.load_hosts().unwrap_or_default();

        let existing_secret = if entry.kind == VaultEntryKind::Secret && self.form_has_existing_secret {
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
        self.content_input
            .update(cx, |s, cx| s.set_value(entry.content.clone(), window, cx));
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
            self.form_error = Some("请填写条目标题".to_owned());
            self.title_input.update(cx, |s, cx| s.focus(window, cx));
            cx.notify();
            return;
        }
        let target = self.target_input.read(cx).value().trim().to_owned();
        let content = self.content_input.read(cx).value().to_string();
        if self.form_kind == VaultEntryKind::Command && content.trim().is_empty() {
            self.form_error = Some("请填写命令内容".to_owned());
            cx.notify();
            return;
        }
        if self.form_kind == VaultEntryKind::Link && target.is_empty() {
            self.form_error = Some("请填写常用链接 URL".to_owned());
            cx.notify();
            return;
        }

        let secret_update = if self.form_kind == VaultEntryKind::Secret {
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
        } else {
            None
        };

        let mut tags = self.form_tags.clone();
        append_vault_tags(&mut tags, &self.tags_input.read(cx).value());

        let draft = VaultEntryDraft {
            id: self.editing_id.clone(),
            kind: self.form_kind,
            title,
            env: self.form_env,
            tags,
            pinned: self.form_pinned,
            username: self.username_input.read(cx).value().trim().to_owned(),
            target,
            content,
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
                cx.emit(VaultEvent::Toast(format!("已保存「{}」", saved.title)));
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
                cx.emit(VaultEvent::Toast("已删除知识库条目".to_owned()));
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

    pub(super) fn filtered_entries(&self, cx: &Context<Self>) -> Vec<VaultEntry> {
        let query = self.search_input.read(cx).value().to_string();
        let mut scored: Vec<(i32, VaultEntry)> = self
            .entries
            .iter()
            .filter(|e| match self.filter {
                VaultFilter::All => true,
                VaultFilter::Pinned => e.pinned,
                VaultFilter::Kind(k) => e.kind == k,
            })
            .filter(|e| {
                self.tag_filter.as_ref().is_none_or(|tag| {
                    e.tags.iter().any(|t| t.eq_ignore_ascii_case(tag))
                })
            })
            .filter_map(|e| score_vault_entry(e, &query).map(|score| (score, e.clone())))
            .collect();
        scored.sort_by(|a, b| {
            b.0.cmp(&a.0)
                .then_with(|| b.1.updated_at.cmp(&a.1.updated_at))
        });
        scored.into_iter().map(|(_, e)| e).collect()
    }

    pub(super) fn all_tags(&self) -> Vec<(String, usize)> {
        let mut counts: BTreeMap<String, usize> = BTreeMap::new();
        for entry in &self.entries {
            for tag in &entry.tags {
                *counts.entry(tag.clone()).or_insert(0) += 1;
            }
        }
        let mut items: Vec<(String, usize)> = counts.into_iter().collect();
        items.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        items
    }

    pub(super) fn selected_entry(&self) -> Option<VaultEntry> {
        let id = self.selected_id.as_deref()?;
        self.entries.iter().find(|e| e.id == id).cloned()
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
