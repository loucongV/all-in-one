//! Developer Knowledge Base & Vault view (`DomainTab::Vault`):
//! manages structured Secrets (OS keyring/DPAPI), parameterized Commands (`{{var}}`),
//! Markdown Notes, and environment Quicklinks.

mod render;
pub(crate) use render::{env_badge_colors, kind_icon};

use std::collections::BTreeMap;
use std::sync::Arc;

use aio_platform::ssh::Host;
use aio_workbench::{
    VaultEntry, VaultEntryDraft, VaultEntryKind, VaultEnv, VaultSecretField, VaultSecretPayload,
    VaultTerminalBinding, WorkbenchService, parse_tags, score_vault_entry,
};
use crate::views::markdown_editor::MarkdownEditorMode;
use gpui::{AppContext as _, ClipboardItem, Context, Entity, EventEmitter, Subscription, Window};
use gpui_component::input::{InputEvent, InputState, TextareaState};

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
            _subs: vec![sub_search, sub_secret, sub_tags, sub_extra],
        }
    }

    pub fn handle_escape(&mut self, cx: &mut Context<Self>) -> bool {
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
        cx.notify();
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
