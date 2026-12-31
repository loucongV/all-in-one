//! Settings → Extensions → 角色 (File-Based Role Studio).
//!
//! Manages Orca-style role directories (`role.json` + `SOUL.md` + `MEMORY.md` + `memory/<topic>.md`)
//! across Global (`<app_data_dir>/roles/`) and Project (`<project>/.aio/roles/`) scopes, featuring
//! an in-page full-canvas Role Studio powered by AIO's OpenIDEA Tree-Sitter Markdown Editor
//! (`编辑 / 分屏预览 / 预览`), real Agent model/effort dropdowns, and full `memory/<topic>.md`
//! topic management.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use aio_agent::{AgentKind, SelectOption};
use aio_workbench::{
    ExtensionScope, RoleColor, RoleDefinition, RoleKind, RoleMeta, RoleScope, is_builtin_role_id,
    sanitize_role_id, sanitize_topic_slug,
};
use gpui::{
    AnyElement, AppContext as _, Context, Entity, FontWeight, InteractiveElement, IntoElement,
    MouseButton, ParentElement, SharedString, StatefulInteractiveElement, Styled, Subscription,
    Window, div, prelude::FluentBuilder as _, px,
};
use gpui_base::input::InputHighlighterFactory;
use gpui_component::{
    Sizable as _,
    button::{Button, ButtonVariants as _},
    input::{EditorState, InputEvent, InputState, TextareaState},
    menu::{DropdownMenu as _, PopupMenuItem},
};

use super::extensions::PendingDelete;
use super::workflows::TeamSubTab;
use super::row_divider;
use crate::app_view::{AioApp, DomainTab, SettingsSection};
use crate::theme::{
    ACCENT_AMBER, ACCENT_BLUE, ACCENT_GREEN, ACCENT_PURPLE, ACCENT_RED, ACCENT_RED_BG,
    ACCENT_RED_BORDER, ACCENT_RED_TEXT, BG_ACTIVE, BG_CANVAS, BG_HOVER, BG_INPUT, BG_PANEL,
    BORDER_SUBTLE, IconName, RADIUS_MD, RADIUS_SM, SUBBAR_HEIGHT, TEXT_MUTED, TEXT_PRIMARY,
    TEXT_SECONDARY, agent_icon, c, compact_button, compact_danger_button, compact_primary_button,
    icon, matched_dropdown_menu, text_caption, text_micro, text_ui, tip,
};
use crate::ui::{
    BadgeTone, badge, control_inset_shadow, icon_action_trigger, segmented_item, segmented_track,
    select_trigger_button, surface_card,
};
use crate::views::markdown::MarkdownTextViewCache;
use crate::views::markdown_editor::{
    MarkdownEditorMode, new_markdown_editor_state, render_markdown_code_canvas,
    render_markdown_mode_switcher,
};
use crate::views::modals::{form_input, form_textarea};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum RoleStudioView {
    #[default]
    Docs,
    Config,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum RoleStudioTab {
    #[default]
    Soul,
    Memory,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct RoleFormState {
    pub original_id: Option<String>,
    pub target_scope: RoleScope,
    pub dir_path: Option<PathBuf>,
    pub view: RoleStudioView,
    pub active_tab: RoleStudioTab,
    pub kind: RoleKind,
    pub color: RoleColor,
    pub agent: Option<AgentKind>,
    pub model: Option<String>,
    pub thought_level: Option<String>,
    pub mode: Option<String>,
    pub existing_skills: Vec<String>,
    pub existing_tags: Vec<String>,
    pub doc_mode: MarkdownEditorMode,
    /// `None` edits `MEMORY.md`; `Some(slug)` edits `memory/<slug>.md`.
    pub active_memory_topic: Option<String>,
    /// Cached draft of `MEMORY.md` when currently viewing a topic file.
    pub memory_index_draft: String,
    /// In-memory map of `topic_slug -> content` (loaded lazily / edited before save).
    pub topic_drafts: BTreeMap<String, String>,
    /// Topics known to exist on disk or newly created in this studio session.
    pub topics: Vec<String>,
    /// Whether the inline new-topic creator under `专题笔记` is currently expanded.
    pub creating_topic: bool,
    /// Topics marked for deletion on save (or deleted immediately when already persisted).
    pub pending_delete_topic: Option<String>,
}

pub(super) struct RoleEditorInputs {
    pub id_input: Entity<InputState>,
    pub name_input: Entity<InputState>,
    pub desc_input: Entity<TextareaState>,
    pub custom_model_input: Entity<InputState>,
    pub new_topic_input: Entity<InputState>,
    pub soul_editor: Entity<EditorState>,
    pub memory_editor: Entity<EditorState>,
    pub soul_preview_cache: MarkdownTextViewCache,
    pub memory_preview_cache: MarkdownTextViewCache,
    _editor_subs: Vec<Subscription>,
}

impl RoleEditorInputs {
    pub fn new(
        highlighter_factory: InputHighlighterFactory,
        window: &mut Window,
        cx: &mut Context<AioApp>,
    ) -> Self {
        let soul_hl = highlighter_factory.clone();
        let mem_hl = highlighter_factory;
        let soul_editor = cx.new(|cx| {
            new_markdown_editor_state(
                "# 角色定位\n\n写明工作方式、工程原则、验收标准与红线边界…",
                soul_hl,
                window,
                cx,
            )
        });
        let memory_editor = cx.new(|cx| {
            new_markdown_editor_state(
                "# Memory\n\n- [2026-04-01] 记录长期约定、踩坑与架构结论…",
                mem_hl,
                window,
                cx,
            )
        });
        let new_topic_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("专题名，如 api-rules"));
        let sub_soul = cx.subscribe(&soul_editor, |this, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change)
                && this
                    .extensions
                    .role_studio
                    .as_ref()
                    .is_some_and(|f| f.doc_mode != MarkdownEditorMode::Edit)
            {
                cx.notify();
            }
        });
        let sub_mem = cx.subscribe(&memory_editor, |this, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change)
                && this
                    .extensions
                    .role_studio
                    .as_ref()
                    .is_some_and(|f| f.doc_mode != MarkdownEditorMode::Edit)
            {
                cx.notify();
            }
        });
        let sub_topic_enter =
            cx.subscribe_in(&new_topic_input, window, |this, _, ev: &InputEvent, window, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    this.create_role_memory_topic(window, cx);
                }
            });
        Self {
            id_input: cx.new(|cx| InputState::new(window, cx).placeholder("例如 backend-dev")),
            name_input: cx.new(|cx| InputState::new(window, cx).placeholder("例如 后端工程师")),
            desc_input: cx.new(|cx| {
                TextareaState::new(window, cx)
                    .rows(2)
                    .placeholder("描述该角色的职责边界、专长与交付要求")
            }),
            custom_model_input: cx.new(|cx| {
                InputState::new(window, cx).placeholder("可选，留空沿用当前会话模型")
            }),
            new_topic_input,
            soul_editor,
            memory_editor,
            soul_preview_cache: MarkdownTextViewCache::default(),
            memory_preview_cache: MarkdownTextViewCache::default(),
            _editor_subs: vec![sub_soul, sub_mem, sub_topic_enter],
        }
    }
}

pub(crate) fn role_color_token(color: RoleColor) -> u32 {
    match color {
        RoleColor::Blue => ACCENT_BLUE,
        RoleColor::Green => ACCENT_GREEN,
        RoleColor::Amber => ACCENT_AMBER,
        RoleColor::Purple => ACCENT_PURPLE,
        RoleColor::Red => ACCENT_RED,
    }
}

pub(crate) fn role_badge_tone(color: RoleColor) -> BadgeTone {
    match color {
        RoleColor::Blue => BadgeTone::Blue,
        RoleColor::Green => BadgeTone::Green,
        RoleColor::Amber => BadgeTone::Amber,
        RoleColor::Purple => BadgeTone::Purple,
        RoleColor::Red => BadgeTone::Red,
    }
}

pub(crate) fn role_mode_label(mode: &str) -> &'static str {
    match mode.trim().to_ascii_lowercase().as_str() {
        "read-only" | "readonly" | "plan" => "只读规划",
        "edit" | "default" | "workspace-write" => "代码编辑",
        "full" | "full-access" | "yolo" => "全权限",
        _ => "自定义",
    }
}

impl AioApp {
    /// Opens Settings → 角色与流程 directly onto the `角色` sub-tab.
    pub fn open_roles_settings(&mut self, cx: &mut Context<Self>) {
        self.close_modal(cx);
        self.settings_section = SettingsSection::RolesAndWorkflows;
        self.transition_domain_to(DomainTab::Settings, cx);
        self.sync_team_settings_scope(cx);
        self.extensions.team_tab = TeamSubTab::Roles;
        self.extensions.role_studio = None;
        self.extensions.workflow_studio = None;
        cx.notify();
    }

    pub(super) fn extensions_role_scope(&self) -> (Option<String>, RoleScope) {
        match &self.extensions.team_scope {
            ExtensionScope::Global => (None, RoleScope::Global),
            ExtensionScope::Project { project_id, .. } => {
                (Some(project_id.clone()), RoleScope::Project)
            }
        }
    }

    pub(super) fn visible_roles_in_extensions(&self) -> Vec<RoleDefinition> {
        let (pid, scope) = self.extensions_role_scope();
        match scope {
            RoleScope::Global => self.service.list_roles_by_scope(None, RoleScope::Global),
            RoleScope::Project => self.service.list_roles_for_project(pid.as_deref()),
        }
    }

    pub(super) fn open_new_role_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (_, scope) = self.extensions_role_scope();
        self.extensions.role_inputs.id_input.update(cx, |s, cx| {
            s.set_value("", window, cx);
        });
        self.extensions.role_inputs.name_input.update(cx, |s, cx| {
            s.set_value("", window, cx);
        });
        self.extensions.role_inputs.desc_input.update(cx, |s, cx| {
            s.set_value("", window, cx);
        });
        self.extensions
            .role_inputs
            .custom_model_input
            .update(cx, |s, cx| {
                s.set_value("", window, cx);
            });
        self.extensions
            .role_inputs
            .new_topic_input
            .update(cx, |s, cx| {
                s.set_value("", window, cx);
            });
        let initial_soul = "# 角色定位\n\n## 核心职责\n- \n\n## 工程红线\n- \n";
        let initial_mem = "# Memory\n\n> 按日期记录长期经验与项目避坑点；长篇细节可新建左侧专题笔记。\n";
        self.extensions
            .role_inputs
            .soul_editor
            .update(cx, |s, cx| {
                s.set_value(initial_soul, window, cx);
            });
        self.extensions
            .role_inputs
            .memory_editor
            .update(cx, |s, cx| {
                s.set_value(initial_mem, window, cx);
            });
        self.extensions.error = None;
        self.extensions.role_studio = Some(RoleFormState {
            original_id: None,
            target_scope: scope,
            dir_path: None,
            view: RoleStudioView::Config,
            active_tab: RoleStudioTab::Soul,
            kind: RoleKind::Worker,
            color: RoleColor::Blue,
            agent: None,
            model: None,
            thought_level: None,
            mode: None,
            existing_skills: Vec::new(),
            existing_tags: Vec::new(),
            doc_mode: MarkdownEditorMode::Edit,
            active_memory_topic: None,
            memory_index_draft: initial_mem.to_owned(),
            topic_drafts: BTreeMap::new(),
            topics: Vec::new(),
            creating_topic: false,
            pending_delete_topic: None,
        });
        self.extensions.role_inputs.id_input.update(cx, |s, cx| {
            s.focus(window, cx);
        });
        cx.notify();
    }

    pub(super) fn open_edit_role_form(
        &mut self,
        role: &RoleDefinition,
        target_scope: RoleScope,
        initial_view: RoleStudioView,
        initial_tab: RoleStudioTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.extensions.role_inputs.id_input.update(cx, |s, cx| {
            s.set_value(role.meta.id.clone(), window, cx);
        });
        self.extensions.role_inputs.name_input.update(cx, |s, cx| {
            s.set_value(role.meta.name.clone(), window, cx);
        });
        self.extensions.role_inputs.desc_input.update(cx, |s, cx| {
            s.set_value(role.meta.description.clone(), window, cx);
        });
        self.extensions
            .role_inputs
            .custom_model_input
            .update(cx, |s, cx| {
                s.set_value(role.meta.model.clone().unwrap_or_default(), window, cx);
            });
        self.extensions
            .role_inputs
            .new_topic_input
            .update(cx, |s, cx| {
                s.set_value("", window, cx);
            });
        self.extensions
            .role_inputs
            .soul_editor
            .update(cx, |s, cx| {
                s.set_value(role.soul.clone(), window, cx);
            });
        self.extensions
            .role_inputs
            .memory_editor
            .update(cx, |s, cx| {
                s.set_value(role.memory.clone(), window, cx);
            });
        let mut topic_drafts = BTreeMap::new();
        for slug in &role.memory_topics {
            if let Ok(content) = aio_workbench::read_role_memory(&role.dir_path, Some(slug)) {
                topic_drafts.insert(slug.clone(), content);
            }
        }
        self.extensions.error = None;
        self.extensions.role_studio = Some(RoleFormState {
            original_id: Some(role.meta.id.clone()),
            target_scope,
            dir_path: (role.scope == target_scope).then(|| role.dir_path.clone()),
            view: initial_view,
            active_tab: initial_tab,
            kind: role.meta.kind,
            color: role.meta.color,
            agent: role.meta.agent,
            model: role.meta.model.clone(),
            thought_level: role.meta.thought_level.clone(),
            mode: role.meta.mode.clone(),
            existing_skills: role.meta.skills.clone(),
            existing_tags: role.meta.tags.clone(),
            doc_mode: MarkdownEditorMode::Edit,
            active_memory_topic: None,
            memory_index_draft: role.memory.clone(),
            topic_drafts,
            topics: role.memory_topics.clone(),
            creating_topic: false,
            pending_delete_topic: None,
        });
        cx.notify();
    }

    /// Flushes the live `memory_editor` buffer back into `RoleFormState`'s index or topic draft
    /// before switching files or saving.
    fn sync_active_memory_buffer(&mut self, cx: &mut Context<Self>) {
        let live_text = self
            .extensions
            .role_inputs
            .memory_editor
            .read(cx)
            .value()
            .to_string();
        if let Some(form) = self.extensions.role_studio.as_mut() {
            match form.active_memory_topic.clone() {
                None => form.memory_index_draft = live_text,
                Some(slug) => {
                    form.topic_drafts.insert(slug, live_text);
                }
            }
        }
    }

    fn select_role_memory_file(
        &mut self,
        target: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sync_active_memory_buffer(cx);
        let next_text = {
            let Some(form) = self.extensions.role_studio.as_mut() else {
                return;
            };
            form.active_tab = RoleStudioTab::Memory;
            form.active_memory_topic = target.clone();
            form.pending_delete_topic = None;
            match target {
                None => form.memory_index_draft.clone(),
                Some(slug) => form.topic_drafts.get(&slug).cloned().unwrap_or_default(),
            }
        };
        self.extensions
            .role_inputs
            .memory_editor
            .update(cx, |ed, cx| {
                ed.set_value(next_text, window, cx);
            });
        cx.notify();
    }

    fn create_role_memory_topic(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let raw = self
            .extensions
            .role_inputs
            .new_topic_input
            .read(cx)
            .value()
            .trim()
            .to_owned();
        let slug = match sanitize_topic_slug(&raw) {
            Ok(s) => s,
            Err(err) => {
                self.extensions.error = Some(err.to_string());
                cx.notify();
                return;
            }
        };
        self.sync_active_memory_buffer(cx);
        let template = format!("# {slug}\n\n");
        if let Some(form) = self.extensions.role_studio.as_mut() {
            if !form.topics.contains(&slug) {
                form.topics.push(slug.clone());
                form.topics.sort();
            }
            form.topic_drafts
                .entry(slug.clone())
                .or_insert_with(|| template.clone());
            form.active_tab = RoleStudioTab::Memory;
            form.active_memory_topic = Some(slug.clone());
            form.creating_topic = false;
        }
        self.extensions
            .role_inputs
            .new_topic_input
            .update(cx, |s, cx| s.set_value("", window, cx));
        let loaded = self
            .extensions
            .role_studio
            .as_ref()
            .and_then(|f| f.topic_drafts.get(&slug).cloned())
            .unwrap_or(template);
        self.extensions
            .role_inputs
            .memory_editor
            .update(cx, |ed, cx| ed.set_value(loaded, window, cx));
        self.extensions.error = None;
        cx.notify();
    }

    fn delete_role_memory_topic(
        &mut self,
        slug: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sync_active_memory_buffer(cx);
        let (pid, _) = self.extensions_role_scope();
        let (orig_id, target_scope, was_active) = {
            let Some(form) = self.extensions.role_studio.as_mut() else {
                return;
            };
            form.topics.retain(|t| t != &slug);
            form.topic_drafts.remove(&slug);
            form.pending_delete_topic = None;
            let was_active = form.active_memory_topic.as_deref() == Some(slug.as_str());
            if was_active {
                form.active_memory_topic = None;
            }
            (form.original_id.clone(), form.target_scope, was_active)
        };
        if let Some(role_id) = orig_id {
            let _ = self.service.delete_role_topic_for_scope(
                pid.as_deref(),
                target_scope,
                &role_id,
                &slug,
            );
        }
        if was_active
            && let Some(idx_text) = self
                .extensions
                .role_studio
                .as_ref()
                .map(|f| f.memory_index_draft.clone())
        {
            self.extensions
                .role_inputs
                .memory_editor
                .update(cx, |ed, cx| ed.set_value(idx_text, window, cx));
        }
        self.show_toast(format!("已删除专题记忆 `memory/{slug}.md`"), cx);
        cx.notify();
    }

    pub(super) fn submit_role_form(&mut self, cx: &mut Context<Self>) {
        self.sync_active_memory_buffer(cx);
        let Some(form) = self.extensions.role_studio.clone() else {
            return;
        };
        let raw_id = self
            .extensions
            .role_inputs
            .id_input
            .read(cx)
            .value()
            .trim()
            .to_owned();
        let name = self
            .extensions
            .role_inputs
            .name_input
            .read(cx)
            .value()
            .trim()
            .to_owned();
        let description = self
            .extensions
            .role_inputs
            .desc_input
            .read(cx)
            .value()
            .trim()
            .to_owned();
        let model = if form.agent.is_some() {
            form.model.clone()
        } else {
            let raw = self
                .extensions
                .role_inputs
                .custom_model_input
                .read(cx)
                .value()
                .trim()
                .to_owned();
            (!raw.is_empty()).then_some(raw)
        };
        let soul = self
            .extensions
            .role_inputs
            .soul_editor
            .read(cx)
            .value()
            .to_string();
        let memory = form.memory_index_draft.clone();

        let id = match sanitize_role_id(form.original_id.as_deref().unwrap_or(&raw_id)) {
            Ok(v) => v,
            Err(err) => {
                self.extensions.error = Some(err.to_string());
                cx.notify();
                return;
            }
        };
        if name.is_empty() {
            self.extensions.error = Some("请填写角色显示名称".to_owned());
            cx.notify();
            return;
        }
        let (pid, _) = self.extensions_role_scope();
        let meta = RoleMeta {
            id: id.clone(),
            name: name.clone(),
            description,
            kind: form.kind,
            color: form.color,
            agent: form.agent,
            model,
            thought_level: form.thought_level.clone(),
            mode: form.mode.clone(),
            skills: form.existing_skills.clone(),
            tags: form.existing_tags.clone(),
            builtin: is_builtin_role_id(&id),
        };
        match self.service.save_role_definition(
            pid.as_deref(),
            form.target_scope,
            meta,
            &soul,
            Some(&memory),
        ) {
            Ok(saved) => {
                for (slug, body) in &form.topic_drafts {
                    if let Err(err) = self.service.save_role_topic_for_scope(
                        pid.as_deref(),
                        form.target_scope,
                        &saved.meta.id,
                        slug,
                        body,
                    ) {
                        self.extensions.error = Some(format!("保存专题 `{slug}` 失败：{err}"));
                        cx.notify();
                        return;
                    }
                }
                if let Some(st) = self.extensions.role_studio.as_mut() {
                    st.original_id = Some(saved.meta.id.clone());
                    st.dir_path = Some(saved.dir_path.clone());
                }
                self.extensions.error = None;
                let scope_note = match saved.scope {
                    RoleScope::Global => "全局",
                    RoleScope::Project => "项目覆盖",
                };
                self.show_toast(
                    format!("已保存角色「{}」（{scope_note}）", saved.meta.name),
                    cx,
                );
                cx.notify();
            }
            Err(err) => {
                self.extensions.error = Some(format!("保存角色失败：{err}"));
                cx.notify();
            }
        }
    }

    pub(super) fn confirm_delete_role(
        &mut self,
        role_id: String,
        scope: RoleScope,
        cx: &mut Context<Self>,
    ) {
        self.extensions.pending_delete = None;
        let (pid, _) = self.extensions_role_scope();
        match self
            .service
            .delete_role_definition(pid.as_deref(), scope, &role_id)
        {
            Ok(()) => {
                let msg = match scope {
                    RoleScope::Project => format!("已移除项目级角色覆盖 `{role_id}`"),
                    RoleScope::Global => format!("已删除角色 `{role_id}`"),
                };
                self.show_toast(msg, cx);
                cx.notify();
            }
            Err(err) => {
                self.extensions.error = Some(format!("删除角色失败：{err}"));
                cx.notify();
            }
        }
    }

    pub(super) fn reset_builtin_role_ui(&mut self, role_id: String, cx: &mut Context<Self>) {
        match self.service.reset_builtin_role_definition(&role_id) {
            Ok(restored) => {
                self.show_toast(
                    format!("已恢复内置角色「{}」默认模板", restored.meta.name),
                    cx,
                );
                cx.notify();
            }
            Err(err) => {
                self.extensions.error = Some(format!("恢复内置角色失败：{err}"));
                cx.notify();
            }
        }
    }

    pub(super) fn import_claude_agents_ui(&mut self, cx: &mut Context<Self>) {
        let (pid, scope) = self.extensions_role_scope();
        match self
            .service
            .import_claude_agents_for_scope(pid.as_deref(), scope)
        {
            Ok(report) => {
                if report.imported.is_empty() {
                    let hint = if !report.skipped.is_empty() {
                        format!(
                            "未导入新角色（跳过 {} 项：{}）",
                            report.skipped.len(),
                            report.skipped[0]
                        )
                    } else {
                        "未发现新的 .claude/agents/*.md 文件".to_owned()
                    };
                    self.show_toast(hint, cx);
                } else {
                    self.show_toast(
                        format!(
                            "已从 Claude Agents 导入 {} 个角色（跳过 {} 个）",
                            report.imported.len(),
                            report.skipped.len()
                        ),
                        cx,
                    );
                }
                cx.notify();
            }
            Err(err) => {
                self.extensions.error = Some(format!("导入 Claude Agents 失败：{err}"));
                cx.notify();
            }
        }
    }

    pub(super) fn import_orca_bots_ui(&mut self, cx: &mut Context<Self>) {
        let (pid, scope) = self.extensions_role_scope();
        match self
            .service
            .import_orca_bots_for_scope(pid.as_deref(), scope)
        {
            Ok(report) => {
                if report.imported.is_empty() {
                    let hint = if !report.skipped.is_empty() {
                        format!(
                            "未导入新角色（跳过 {} 项：{}）",
                            report.skipped.len(),
                            report.skipped[0]
                        )
                    } else {
                        "未发现新的 ~/.orca/bots/ 目录".to_owned()
                    };
                    self.show_toast(hint, cx);
                } else {
                    self.show_toast(
                        format!(
                            "已从 Orca Bots 导入 {} 个角色（跳过 {} 个）",
                            report.imported.len(),
                            report.skipped.len()
                        ),
                        cx,
                    );
                }
                cx.notify();
            }
            Err(err) => {
                self.extensions.error = Some(format!("导入 Orca Bots 失败：{err}"));
                cx.notify();
            }
        }
    }

    pub(super) fn render_roles_toolbar_actions(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let weak = cx.entity().downgrade();
        div()
            .flex()
            .items_center()
            .gap_1p5()
            .child(
                Button::new("ext-role-import-menu")
                    .xsmall()
                    .ghost()
                    .h(px(28.0))
                    .px_2p5()
                    .rounded(px(RADIUS_MD))
                    .bg(c(BG_INPUT))
                    .border_1()
                    .border_color(c(BORDER_SUBTLE))
                    .shadow(control_inset_shadow())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .text_size(text_caption())
                            .text_color(c(TEXT_PRIMARY))
                            .child(icon(IconName::Download, 12.0).text_color(c(TEXT_SECONDARY)))
                            .child("导入")
                            .child(icon(IconName::ChevronDown, 11.5).text_color(c(TEXT_MUTED))),
                    )
                    .dropdown_menu(move |menu, _window, _cx| {
                        let w1 = weak.clone();
                        let w2 = weak.clone();
                        menu.item(
                            PopupMenuItem::new("导入 .claude/agents/*.md").on_click(
                                move |_, _, cx| {
                                    if let Some(app) = w1.upgrade() {
                                        app.update(cx, |this, cx| {
                                            this.import_claude_agents_ui(cx);
                                        });
                                    }
                                },
                            ),
                        )
                        .item(
                            PopupMenuItem::new("导入 ~/.orca/bots/").on_click(move |_, _, cx| {
                                if let Some(app) = w2.upgrade() {
                                    app.update(cx, |this, cx| {
                                        this.import_orca_bots_ui(cx);
                                    });
                                }
                            }),
                        )
                    }),
            )
            .child(
                compact_primary_button("ext-role-add")
                    .px_3()
                    .label("新建角色")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_new_role_form(window, cx);
                    })),
            )
    }

    pub(super) fn render_roles_list_card(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let roles = self.visible_roles_in_extensions();
        let (_, view_scope) = self.extensions_role_scope();

        if roles.is_empty() {
            return surface_card()
                .px_5()
                .py_8()
                .flex()
                .flex_col()
                .items_center()
                .gap_2p5()
                .child(icon(IconName::Sparkles, 22.0).text_color(c(TEXT_MUTED)))
                .child(
                    div()
                        .text_size(text_ui())
                        .text_color(c(TEXT_SECONDARY))
                        .child("暂无可用角色"),
                )
                .child(
                    compact_primary_button("ext-role-empty-add")
                        .px_3()
                        .label("新建角色")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_new_role_form(window, cx);
                        })),
                );
        }

        let mut card = surface_card();
        for (idx, role) in roles.iter().enumerate() {
            if idx > 0 {
                card = card.child(row_divider());
            }
            card = card.child(self.render_role_row(idx, role, view_scope, cx));
        }
        card
    }

    fn render_role_row(
        &self,
        idx: usize,
        role: &RoleDefinition,
        view_scope: RoleScope,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let dot_color = role_color_token(role.meta.color);
        let role_id = role.meta.id.clone();
        let is_builtin = is_builtin_role_id(&role.meta.id);
        let can_delete = match role.scope {
            RoleScope::Project => true,
            RoleScope::Global => !is_builtin,
        };
        let is_confirming = matches!(
            &self.extensions.pending_delete,
            Some(PendingDelete::Role { role_id: tid, scope })
                if tid == &role.meta.id && *scope == role.scope
        );
        let mem_lines = role
            .memory
            .lines()
            .filter(|l| l.trim_start().starts_with("- "))
            .count();
        let topic_count = role.memory_topics.len();

        let role_for_row = role.clone();
        let role_for_edit = role.clone();
        let role_for_soul = role.clone();
        let role_for_mem = role.clone();
        let role_for_clone = role.clone();
        let id_for_reset = role_id.clone();
        let id_for_del = role_id.clone();
        let id_for_confirm = role_id.clone();
        let del_scope = role.scope;

        div()
            .id(SharedString::from(format!("ext-role-row-{idx}")))
            .px_4()
            .py_3()
            .cursor_pointer()
            .hover(|s| s.bg(c(BG_HOVER)))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.open_edit_role_form(
                    &role_for_row,
                    role_for_row.scope,
                    RoleStudioView::Docs,
                    RoleStudioTab::Soul,
                    window,
                    cx,
                );
            }))
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .flex_wrap()
                                    .child(
                                        div()
                                            .size(px(8.0))
                                            .rounded_full()
                                            .flex_shrink_0()
                                            .bg(c(dot_color)),
                                    )
                                    .child(
                                        div()
                                            .text_size(text_ui())
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(c(TEXT_PRIMARY))
                                            .child(role.meta.name.clone()),
                                    )
                                    .child(
                                        div()
                                            .font_family("JetBrains Mono")
                                            .text_size(text_micro())
                                            .text_color(c(TEXT_MUTED))
                                            .child(role.meta.id.clone()),
                                    )
                                    .child(badge(
                                        role.meta.kind.label_zh(),
                                        role_badge_tone(role.meta.color),
                                    ))
                                    .when(role.overrides_global, |r| {
                                        r.child(badge("覆盖全局", BadgeTone::Amber))
                                    })
                                    .when(
                                        view_scope == RoleScope::Project
                                            && role.scope == RoleScope::Global,
                                        |r| r.child(badge("全局继承", BadgeTone::Neutral)),
                                    )
                                    .when(
                                        view_scope == RoleScope::Project
                                            && role.scope == RoleScope::Project
                                            && !role.overrides_global,
                                        |r| r.child(badge("项目专属", BadgeTone::Green)),
                                    )
                                    .when(is_builtin && role.scope == RoleScope::Global, |r| {
                                        r.child(badge("内置", BadgeTone::Neutral))
                                    }),
                            )
                            .when(!role.meta.description.trim().is_empty(), |col| {
                                col.child(
                                    div()
                                        .text_size(text_caption())
                                        .text_color(c(TEXT_SECONDARY))
                                        .child(role.meta.description.clone()),
                                )
                            })
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .flex_wrap()
                                    .text_size(text_micro())
                                    .text_color(c(TEXT_MUTED))
                                    .when_some(role.meta.agent, |row, kind| {
                                        row.child(badge(
                                            kind.name(),
                                            crate::ui::agent_badge_tone(kind),
                                        ))
                                    })
                                    .when_some(role.meta.mode.as_deref(), |row, m| {
                                        row.child(badge(role_mode_label(m), BadgeTone::Neutral))
                                    })
                                    .when_some(role.meta.model.as_deref(), |row, m| {
                                        row.child(badge(m.to_owned(), BadgeTone::Neutral))
                                    })
                                    .child(if topic_count > 0 {
                                        format!("记忆 {mem_lines} 条 · {topic_count} 专题")
                                    } else {
                                        format!("记忆 {mem_lines} 条")
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("ext-role-actions-{idx}")))
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap_1()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(|_, _, cx| cx.stop_propagation())
                            .when(
                                view_scope == RoleScope::Project && role.scope == RoleScope::Global,
                                |row| {
                                    row.child(
                                        compact_button(SharedString::from(format!(
                                            "ext-role-override-{idx}"
                                        )))
                                        .px_2p5()
                                        .label("覆写到项目")
                                        .tooltip("复制一份到当前项目 .aio/roles/ 进行专属定制")
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.open_edit_role_form(
                                                &role_for_clone,
                                                RoleScope::Project,
                                                RoleStudioView::Docs,
                                                RoleStudioTab::Soul,
                                                window,
                                                cx,
                                            );
                                        })),
                                    )
                                },
                            )
                            .child(
                                compact_button(SharedString::from(format!(
                                    "ext-role-soul-btn-{idx}"
                                )))
                                .px_2()
                                .label("SOUL")
                                .tooltip("直接打开编辑 SOUL.md 角色定义")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.open_edit_role_form(
                                        &role_for_soul,
                                        role_for_soul.scope,
                                        RoleStudioView::Docs,
                                        RoleStudioTab::Soul,
                                        window,
                                        cx,
                                    );
                                })),
                            )
                            .child(
                                compact_button(SharedString::from(format!(
                                    "ext-role-mem-btn-{idx}"
                                )))
                                .px_2()
                                .label("记忆")
                                .tooltip("管理 MEMORY.md 与 memory/*.md 专题笔记")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.open_edit_role_form(
                                        &role_for_mem,
                                        role_for_mem.scope,
                                        RoleStudioView::Docs,
                                        RoleStudioTab::Memory,
                                        window,
                                        cx,
                                    );
                                })),
                            )
                            .child(
                                icon_action_trigger(
                                    SharedString::from(format!("ext-role-edit-{idx}")),
                                    false,
                                )
                                .tooltip(tip("编辑角色配置"))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.open_edit_role_form(
                                        &role_for_edit,
                                        role_for_edit.scope,
                                        RoleStudioView::Config,
                                        RoleStudioTab::Soul,
                                        window,
                                        cx,
                                    );
                                }))
                                .child(icon(IconName::Pencil, 13.0)),
                            )
                            .when(is_builtin && role.scope == RoleScope::Global, |row| {
                                row.child(
                                    icon_action_trigger(
                                        SharedString::from(format!("ext-role-reset-{idx}")),
                                        false,
                                    )
                                    .tooltip(tip("恢复内置默认模板"))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.reset_builtin_role_ui(id_for_reset.clone(), cx);
                                    }))
                                    .child(icon(IconName::Undo2, 13.0)),
                                )
                            })
                            .when(can_delete, |row| {
                                row.child(
                                    icon_action_trigger(
                                        SharedString::from(format!("ext-role-del-{idx}")),
                                        is_confirming,
                                    )
                                    .tooltip(tip(if del_scope == RoleScope::Project {
                                        "移除项目覆盖（回退到全局）"
                                    } else {
                                        "删除角色"
                                    }))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.extensions.pending_delete =
                                            Some(PendingDelete::Role {
                                                role_id: id_for_del.clone(),
                                                scope: del_scope,
                                            });
                                        cx.notify();
                                    }))
                                    .child(icon(IconName::Trash, 13.0).text_color(c(
                                        if is_confirming {
                                            ACCENT_RED
                                        } else {
                                            TEXT_SECONDARY
                                        },
                                    ))),
                                )
                            }),
                    ),
            )
            .when(is_confirming, |col| {
                col.child(
                    div()
                        .id(SharedString::from(format!("ext-role-confirm-{idx}")))
                        .px_3()
                        .py_2()
                        .rounded(px(RADIUS_MD))
                        .bg(c(ACCENT_RED_BG))
                        .border_1()
                        .border_color(c(ACCENT_RED_BORDER))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(|_, _, cx| cx.stop_propagation())
                        .child(
                            div()
                                .text_size(text_caption())
                                .text_color(c(ACCENT_RED_TEXT))
                                .child(if del_scope == RoleScope::Project {
                                    format!("确认移除项目级覆盖 `{id_for_confirm}`？")
                                } else {
                                    format!(
                                        "确认删除角色 `{id_for_confirm}` 及其 SOUL/MEMORY 文件？"
                                    )
                                }),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .child(
                                    compact_button(SharedString::from(format!(
                                        "ext-role-del-no-{idx}"
                                    )))
                                    .px_2p5()
                                    .label("取消")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.extensions.pending_delete = None;
                                        cx.notify();
                                    })),
                                )
                                .child(
                                    compact_danger_button(SharedString::from(format!(
                                        "ext-role-del-yes-{idx}"
                                    )))
                                    .px_2p5()
                                    .label("确认删除")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.confirm_delete_role(
                                            id_for_confirm.clone(),
                                            del_scope,
                                            cx,
                                        );
                                    })),
                                ),
                        ),
                )
            })
    }

    /// Full-canvas in-page Role Studio filling the Settings island with a clean 2-tab
    /// architecture (`角色文档` | `角色配置`) so writing docs/memory and editing metadata
    /// never crowd into 4 cramped columns.
    pub(super) fn render_role_studio_page(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(form) = self.extensions.role_studio.as_ref() else {
            return div().into_any_element();
        };
        let is_edit = form.original_id.is_some();
        let display_name = self
            .extensions
            .role_inputs
            .name_input
            .read(cx)
            .value()
            .trim()
            .to_owned();
        let title_text = if !display_name.is_empty() {
            display_name
        } else if let Some(id) = &form.original_id {
            id.clone()
        } else {
            "新建角色".to_owned()
        };
        let scope_badge = match form.target_scope {
            RoleScope::Global => ("全局", BadgeTone::Neutral),
            RoleScope::Project => ("项目覆盖", BadgeTone::Amber),
        };
        let dir_path = form.dir_path.clone();
        let error_msg = self.extensions.error.clone();
        let dot_color = role_color_token(form.color);

        let view_switcher = segmented_track()
            .child(
                segmented_item("role-studio-view-docs", form.view == RoleStudioView::Docs)
                    .px_3()
                    .gap_1p5()
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(f) = this.extensions.role_studio.as_mut() {
                            f.view = RoleStudioView::Docs;
                            cx.notify();
                        }
                    }))
                    .child(icon(IconName::FileText, 12.5))
                    .child("角色文档"),
            )
            .child(
                segmented_item(
                    "role-studio-view-config",
                    form.view == RoleStudioView::Config,
                )
                .px_3()
                .gap_1p5()
                .on_click(cx.listener(|this, _, _, cx| {
                    if let Some(f) = this.extensions.role_studio.as_mut() {
                        f.view = RoleStudioView::Config;
                        cx.notify();
                    }
                }))
                .child(icon(IconName::SlidersHorizontal, 12.5))
                .child("角色配置"),
            );

        let active_workspace = match form.view {
            RoleStudioView::Docs => self.render_role_studio_files_workspace(form, cx),
            RoleStudioView::Config => self.render_role_studio_config_page(form, cx),
        };

        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .h_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            // Top Studio Toolbar
            .child(
                div()
                    .h(px(SUBBAR_HEIGHT + 4.0))
                    .flex_shrink_0()
                    .px_4()
                    .border_b_1()
                    .border_color(c(BORDER_SUBTLE))
                    .bg(c(BG_PANEL))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                compact_button("role-studio-back")
                                    .px_2()
                                    .icon(IconName::ArrowLeft)
                                    .label("角色列表")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.extensions.role_studio = None;
                                        this.extensions.error = None;
                                        cx.notify();
                                    })),
                            )
                            .child(div().w(px(1.0)).h(px(16.0)).bg(c(BORDER_SUBTLE)))
                            .child(
                                div()
                                    .size(px(8.0))
                                    .rounded_full()
                                    .flex_shrink_0()
                                    .bg(c(dot_color)),
                            )
                            .child(
                                div()
                                    .max_w(px(180.0))
                                    .truncate()
                                    .text_size(text_ui())
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(c(TEXT_PRIMARY))
                                    .child(title_text),
                            )
                            .when_some(form.original_id.clone(), |row, id| {
                                row.child(
                                    div()
                                        .font_family("JetBrains Mono")
                                        .text_size(text_micro())
                                        .text_color(c(TEXT_MUTED))
                                        .child(id),
                                )
                            })
                            .child(badge(scope_badge.0, scope_badge.1)),
                    )
                    .child(div().flex_shrink_0().child(view_switcher))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .justify_end()
                            .gap_2()
                            .when_some(dir_path, |row, path| {
                                row.child(
                                    compact_button("role-studio-open-dir")
                                        .px_2p5()
                                        .icon(IconName::FolderOpen)
                                        .label("打开目录")
                                        .tooltip(
                                            "在系统文件管理器中打开角色目录（可配合外部编辑器直接改文件）",
                                        )
                                        .on_click(cx.listener(move |_, _, _, cx| {
                                            cx.reveal_path(&path);
                                        })),
                                )
                            })
                            .child(
                                compact_primary_button("role-studio-save")
                                    .px_2p5()
                                    .icon(IconName::Save)
                                    .label(if is_edit { "保存角色" } else { "创建角色" })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.submit_role_form(cx);
                                    })),
                            ),
                    ),
            )
            // Error banner if any
            .when_some(error_msg, |col, err| {
                col.child(
                    div()
                        .flex_shrink_0()
                        .px_4()
                        .py_2()
                        .bg(c(ACCENT_RED_BG))
                        .border_b_1()
                        .border_color(c(ACCENT_RED_BORDER))
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_size(text_caption())
                                .text_color(c(ACCENT_RED_TEXT))
                                .child(err),
                        )
                        .child(
                            div()
                                .id("role-studio-err-close")
                                .cursor_pointer()
                                .text_color(c(ACCENT_RED_TEXT))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.extensions.error = None;
                                    cx.notify();
                                }))
                                .child("×"),
                        ),
                )
            })
            // Active Workspace (`角色文档` or `角色配置`)
            .child(active_workspace)
            .into_any_element()
    }

    fn render_role_studio_config_page(
        &self,
        form: &RoleFormState,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_edit = form.original_id.is_some();
        let field = |label: &'static str, hint: Option<&'static str>, control: AnyElement| {
            div()
                .flex()
                .flex_col()
                .gap_1p5()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(
                            div()
                                .text_size(text_caption())
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(c(TEXT_PRIMARY))
                                .child(label),
                        )
                        .when_some(hint, |row, h| {
                            row.child(
                                div()
                                    .id(SharedString::from(format!("role-field-tip-{label}")))
                                    .flex()
                                    .items_center()
                                    .cursor_default()
                                    .tooltip(tip(h))
                                    .child(icon(IconName::Info, 12.0).text_color(c(TEXT_MUTED))),
                            )
                        }),
                )
                .child(control)
        };

        let kind_switcher = segmented_track().w_full().children(
            [RoleKind::Worker, RoleKind::Coordinator, RoleKind::Reviewer]
                .into_iter()
                .map(|k| {
                    segmented_item(SharedString::from(format!("role-kind-{k:?}")), form.kind == k)
                        .flex_1()
                        .justify_center()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(f) = this.extensions.role_studio.as_mut() {
                                f.kind = k;
                                cx.notify();
                            }
                        }))
                        .child(k.label_zh())
                }),
        );

        let color_picker = div()
            .h(px(30.0))
            .flex()
            .items_center()
            .gap_2p5()
            .children(RoleColor::ALL.into_iter().map(|col| {
                let selected = form.color == col;
                div()
                    .id(SharedString::from(format!("role-color-{col:?}")))
                    .size(px(24.0))
                    .rounded_full()
                    .cursor_pointer()
                    .border_2()
                    .border_color(c(if selected {
                        TEXT_PRIMARY
                    } else {
                        BORDER_SUBTLE
                    }))
                    .flex()
                    .items_center()
                    .justify_center()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(f) = this.extensions.role_studio.as_mut() {
                            f.color = col;
                            cx.notify();
                        }
                    }))
                    .child(
                        div()
                            .size(px(13.0))
                            .rounded_full()
                            .bg(c(role_color_token(col))),
                    )
            }));

        let mut agent_switcher = segmented_track().w_full().child(
            segmented_item("role-agent-none", form.agent.is_none())
                .flex_1()
                .justify_center()
                .on_click(cx.listener(|this, _, _, cx| {
                    if let Some(f) = this.extensions.role_studio.as_mut() {
                        f.agent = None;
                        cx.notify();
                    }
                }))
                .child("不限定"),
        );
        for kind in AgentKind::ALL {
            let selected = form.agent == Some(kind);
            agent_switcher = agent_switcher.child(
                segmented_item(
                    SharedString::from(format!("role-agent-{}", kind.id())),
                    selected,
                )
                .flex_1()
                .justify_center()
                .gap_1p5()
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(f) = this.extensions.role_studio.as_mut() {
                        if f.agent != Some(kind) {
                            f.agent = Some(kind);
                            f.model = None;
                            // Clear thought level if switching to Claude Code (no effort knob).
                            if this
                                .service
                                .provider(kind)
                                .options()
                                .available_thought_levels
                                .is_empty()
                            {
                                f.thought_level = None;
                            }
                        }
                        cx.notify();
                    }
                }))
                .child(agent_icon(kind, 13.0))
                .child(kind.name()),
            );
        }

        let mode_options: [(Option<&'static str>, &'static str); 4] = [
            (None, "不限定"),
            (Some("read-only"), "只读规划"),
            (Some("edit"), "代码编辑"),
            (Some("full"), "全权限"),
        ];
        let mode_switcher = segmented_track().w_full().children(mode_options.into_iter().map(
            |(val, label)| {
                let selected = form.mode.as_deref() == val;
                let id_suffix = val.unwrap_or("none");
                segmented_item(SharedString::from(format!("role-mode-{id_suffix}")), selected)
                    .flex_1()
                    .justify_center()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(f) = this.extensions.role_studio.as_mut() {
                            f.mode = val.map(str::to_owned);
                            cx.notify();
                        }
                    }))
                    .child(label)
            },
        ));

        // Real model dropdown when an Agent is picked; optional custom input when `不限定`.
        let model_control: AnyElement = if let Some(kind) = form.agent {
            let env = self.extensions.env.clone();
            let cur_model = form.model.clone();
            let known = self.service.known_models_for_agent(kind, &env);
            let trigger_label = cur_model
                .as_ref()
                .map(|val| {
                    known
                        .iter()
                        .find(|o| &o.value == val)
                        .map(|o| o.name.clone())
                        .unwrap_or_else(|| val.clone())
                })
                .unwrap_or_else(|| "沿用会话默认".to_owned());
            let service = Arc::clone(&self.service);
            let weak = cx.entity().downgrade();
            matched_dropdown_menu(
                select_trigger_button("role-model-dropdown").w_full().child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(text_caption())
                                .text_color(c(TEXT_PRIMARY))
                                .child(trigger_label),
                        )
                        .child(
                            icon(IconName::ChevronDown, 13.5)
                                .flex_shrink_0()
                                .text_color(c(TEXT_MUTED)),
                        ),
                ),
                true,
                320.0,
                move |mut menu, _, _| {
                    let options: Vec<SelectOption> = service.known_models_for_agent(kind, &env);
                    let mut choices: Vec<(Option<String>, String)> =
                        vec![(None, "沿用会话默认".to_owned())];
                    for o in &options {
                        choices.push((Some(o.value.clone()), o.name.clone()));
                    }
                    if let Some(cur) = &cur_model
                        && !choices.iter().any(|(v, _)| v.as_ref() == Some(cur))
                    {
                        choices.push((Some(cur.clone()), cur.clone()));
                    }
                    for (val, lbl) in choices {
                        let weak_c = weak.clone();
                        menu = menu.item(
                            PopupMenuItem::new(lbl)
                                .checked(val == cur_model)
                                .on_click(move |_, _, cx| {
                                    let _ = weak_c.update(cx, |app, cx| {
                                        if let Some(f) = app.extensions.role_studio.as_mut() {
                                            f.model = val.clone();
                                            cx.notify();
                                        }
                                    });
                                }),
                        );
                    }
                    if options.is_empty() && cur_model.is_none() {
                        menu = menu.separator().item(
                            PopupMenuItem::new("连接一次该智能体后将自动加载模型列表")
                                .disabled(true),
                        );
                    }
                    menu.max_h(px(280.0)).scrollable(true)
                },
            )
            .into_any_element()
        } else {
            div()
                .w_full()
                .child(form_input(&self.extensions.role_inputs.custom_model_input, false))
                .into_any_element()
        };

        // Real thought-level selector (driven by Agent provider options, hidden for Claude Code).
        let thought_options: Vec<SelectOption> = match form.agent {
            Some(kind) => self.service.provider(kind).options().available_thought_levels,
            None => vec![
                SelectOption {
                    value: "low".into(),
                    name: "低 (low)".into(),
                    description: None,
                },
                SelectOption {
                    value: "medium".into(),
                    name: "中 (medium)".into(),
                    description: None,
                },
                SelectOption {
                    value: "high".into(),
                    name: "高 (high)".into(),
                    description: None,
                },
                SelectOption {
                    value: "xhigh".into(),
                    name: "极高 (xhigh)".into(),
                    description: None,
                },
            ],
        };
        let show_thought_row = !thought_options.is_empty();
        let thought_control = {
            let cur_thought = form.thought_level.clone();
            let trigger_label = cur_thought
                .as_ref()
                .map(|val| {
                    thought_options
                        .iter()
                        .find(|o| &o.value == val)
                        .map(|o| o.name.clone())
                        .unwrap_or_else(|| val.clone())
                })
                .unwrap_or_else(|| "不限定".to_owned());
            let weak = cx.entity().downgrade();
            matched_dropdown_menu(
                select_trigger_button("role-thought-dropdown").w_full().child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(text_caption())
                                .text_color(c(TEXT_PRIMARY))
                                .child(trigger_label),
                        )
                        .child(
                            icon(IconName::ChevronDown, 13.5)
                                .flex_shrink_0()
                                .text_color(c(TEXT_MUTED)),
                        ),
                ),
                true,
                320.0,
                move |mut menu, _, _| {
                    let mut choices: Vec<(Option<String>, String)> =
                        vec![(None, "不限定".to_owned())];
                    for o in &thought_options {
                        choices.push((Some(o.value.clone()), o.name.clone()));
                    }
                    for (val, lbl) in choices {
                        let weak_c = weak.clone();
                        menu = menu.item(
                            PopupMenuItem::new(lbl)
                                .checked(val == cur_thought)
                                .on_click(move |_, _, cx| {
                                    let _ = weak_c.update(cx, |app, cx| {
                                        if let Some(f) = app.extensions.role_studio.as_mut() {
                                            f.thought_level = val.clone();
                                            cx.notify();
                                        }
                                    });
                                }),
                        );
                    }
                    menu
                },
            )
        };

        let section_header = |ic: IconName, title: &'static str| {
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(icon(ic, 13.5).text_color(c(TEXT_SECONDARY)))
                .child(
                    div()
                        .text_size(text_ui())
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(c(TEXT_PRIMARY))
                        .child(title),
                )
        };

        div()
            .id("role-studio-config-scroll")
            .flex_1()
            .min_h_0()
            .w_full()
            .bg(c(BG_CANVAS))
            .overflow_y_scroll()
            .child(
                div()
                    .w_full()
                    .max_w(px(720.0))
                    .mx_auto()
                    .px_6()
                    .py_6()
                    .flex()
                    .flex_col()
                    .gap_5()
                    .child(
                        surface_card()
                            .p_5()
                            .flex()
                            .flex_col()
                            .gap_4()
                            .child(section_header(IconName::Sparkles, "基础信息"))
                            .child(if !is_edit {
                                div()
                                    .flex()
                                    .items_start()
                                    .gap_4()
                                    .child(div().flex_1().min_w_0().child(field(
                                        "角色 ID",
                                        Some("小写字母、数字、连字符，对应角色目录名"),
                                        form_input(&self.extensions.role_inputs.id_input, false)
                                            .into_any_element(),
                                    )))
                                    .child(div().flex_1().min_w_0().child(field(
                                        "显示名称",
                                        None,
                                        form_input(&self.extensions.role_inputs.name_input, false)
                                            .into_any_element(),
                                    )))
                                    .into_any_element()
                            } else {
                                field(
                                    "显示名称",
                                    None,
                                    form_input(&self.extensions.role_inputs.name_input, false)
                                        .into_any_element(),
                                )
                                .into_any_element()
                            })
                            .child(field(
                                "职责简介",
                                None,
                                form_textarea(
                                    &self.extensions.role_inputs.desc_input,
                                    74.0,
                                    false,
                                    false,
                                )
                                .into_any_element(),
                            ))
                            .child(
                                div()
                                    .flex()
                                    .items_start()
                                    .gap_5()
                                    .child(div().flex_1().min_w_0().child(field(
                                        "角色定位",
                                        None,
                                        kind_switcher.into_any_element(),
                                    )))
                                    .child(div().flex_shrink_0().child(field(
                                        "标识颜色",
                                        None,
                                        color_picker.into_any_element(),
                                    ))),
                            ),
                    )
                    .child(
                        surface_card()
                            .p_5()
                            .flex()
                            .flex_col()
                            .gap_4()
                            .child(section_header(IconName::SlidersHorizontal, "执行环境与模型"))
                            .child(field(
                                "自动切换智能体",
                                Some("切换该角色时自动切换到对应 Agent（空闲会话生效）"),
                                agent_switcher.into_any_element(),
                            ))
                            .child(field(
                                "自动切换权限模式",
                                Some("自动映射到目标 Agent 对应的权限挡位"),
                                mode_switcher.into_any_element(),
                            ))
                            .child(
                                div()
                                    .flex()
                                    .items_start()
                                    .gap_4()
                                    .child(div().flex_1().min_w_0().child(field(
                                        "推荐模型",
                                        Some(if form.agent.is_some() {
                                            "从目标智能体可用模型中选择，留空沿用会话当前模型"
                                        } else {
                                            "选择智能体后可下拉选择；不限定时也可手动填写模型名"
                                        }),
                                        model_control,
                                    )))
                                    .when(show_thought_row, |row| {
                                        row.child(div().flex_1().min_w_0().child(field(
                                            "思考深度",
                                            Some("切换角色时自动同步推理强度"),
                                            thought_control.into_any_element(),
                                        )))
                                    }),
                            ),
                    ),
            )
            .into_any_element()
    }

    /// Unified 2-Pane Role File Workspace: left file rail (`SOUL.md`, `MEMORY.md`,
    /// `memory/*.md` with inline `+` topic creation) paired with a spacious single-column
    /// Markdown canvas (default `Edit`, toggleable to `Split` or `Preview` on demand).
    fn render_role_studio_files_workspace(
        &self,
        form: &RoleFormState,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_soul_active = form.active_tab == RoleStudioTab::Soul;
        let is_index_active =
            form.active_tab == RoleStudioTab::Memory && form.active_memory_topic.is_none();
        let active_mode = form.doc_mode;
        let active_label = if is_soul_active {
            "SOUL.md · 角色定义".to_owned()
        } else {
            match &form.active_memory_topic {
                None => "MEMORY.md · 长期记忆索引".to_owned(),
                Some(slug) => format!("memory/{slug}.md · 专题笔记"),
            }
        };

        let mode_switcher = render_markdown_mode_switcher(
            "role-doc-mode",
            active_mode,
            |this, next, cx| {
                if let Some(f) = this.extensions.role_studio.as_mut() {
                    f.doc_mode = next;
                    cx.notify();
                }
            },
            cx,
        );

        let mut topic_list = div().flex().flex_col().gap_0p5();
        for (i, slug) in form.topics.iter().enumerate() {
            let selected = form.active_tab == RoleStudioTab::Memory
                && form.active_memory_topic.as_deref() == Some(slug.as_str());
            let slug_open = slug.clone();
            let slug_del = slug.clone();
            let row_group = SharedString::from(format!("role-topic-row-{i}"));
            topic_list = topic_list.child(
                div()
                    .id(SharedString::from(format!("role-topic-item-{slug}")))
                    .group(row_group.clone())
                    .h(px(30.0))
                    .px_2p5()
                    .rounded(px(RADIUS_SM))
                    .cursor_pointer()
                    .bg(c(if selected { BG_ACTIVE } else { BG_PANEL }))
                    .hover(|s| s.bg(c(if selected { BG_ACTIVE } else { BG_HOVER })))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_1()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.select_role_memory_file(Some(slug_open.clone()), window, cx);
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .child(icon(IconName::FileText, 12.0).text_color(c(if selected {
                                ACCENT_BLUE
                            } else {
                                TEXT_MUTED
                            })))
                            .child(
                                div()
                                    .truncate()
                                    .font_family("JetBrains Mono")
                                    .text_size(text_caption())
                                    .text_color(c(if selected {
                                        TEXT_PRIMARY
                                    } else {
                                        TEXT_SECONDARY
                                    }))
                                    .child(format!("{slug}.md")),
                            ),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("role-topic-del-{slug}")))
                            .w(px(20.0))
                            .h(px(20.0))
                            .rounded(px(RADIUS_SM))
                            .opacity(0.0)
                            .group_hover(row_group, |s| s.opacity(1.0))
                            .hover(|s| s.bg(c(ACCENT_RED_BG)))
                            .flex()
                            .items_center()
                            .justify_center()
                            .tooltip(tip("删除专题笔记"))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.delete_role_memory_topic(slug_del.clone(), window, cx);
                            }))
                            .child(icon(IconName::Trash, 11.5).text_color(c(ACCENT_RED))),
                    ),
            );
        }

        let editor_canvas = if is_soul_active {
            render_markdown_code_canvas(
                "role-studio-soul",
                &self.extensions.role_inputs.soul_editor,
                active_mode,
                &self.extensions.role_inputs.soul_preview_cache,
                cx,
            )
        } else {
            render_markdown_code_canvas(
                "role-studio-memory",
                &self.extensions.role_inputs.memory_editor,
                active_mode,
                &self.extensions.role_inputs.memory_preview_cache,
                cx,
            )
        };

        div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .h_full()
            .flex()
            .overflow_hidden()
            // Unified Role File Rail (`SOUL.md`, `MEMORY.md`, `memory/*.md`)
            .child(
                div()
                    .w(px(220.0))
                    .flex_shrink_0()
                    .h_full()
                    .bg(c(BG_PANEL))
                    .border_r_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .id("role-files-rail-scroll")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .child(
                                div()
                                    .w_full()
                                    .p_2p5()
                                    .flex()
                                    .flex_col()
                                    .gap_2()
                                    .child(
                                        div()
                                            .px_2()
                                            .text_size(text_micro())
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(c(TEXT_MUTED))
                                            .child("角色文档"),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap_0p5()
                                            .child(
                                                div()
                                                    .id("role-file-soul-item")
                                                    .h(px(32.0))
                                                    .px_2p5()
                                                    .rounded(px(RADIUS_SM))
                                                    .cursor_pointer()
                                                    .bg(c(if is_soul_active {
                                                        BG_ACTIVE
                                                    } else {
                                                        BG_PANEL
                                                    }))
                                                    .hover(|s| {
                                                        s.bg(c(if is_soul_active {
                                                            BG_ACTIVE
                                                        } else {
                                                            BG_HOVER
                                                        }))
                                                    })
                                                    .flex()
                                                    .items_center()
                                                    .justify_between()
                                                    .gap_1p5()
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        if let Some(f) =
                                                            this.extensions.role_studio.as_mut()
                                                        {
                                                            f.active_tab = RoleStudioTab::Soul;
                                                            cx.notify();
                                                        }
                                                    }))
                                                    .child(
                                                        div()
                                                            .flex()
                                                            .items_center()
                                                            .gap_1p5()
                                                            .min_w_0()
                                                            .child(
                                                                icon(IconName::Sparkles, 13.0)
                                                                    .text_color(c(
                                                                        if is_soul_active {
                                                                            ACCENT_BLUE
                                                                        } else {
                                                                            TEXT_MUTED
                                                                        },
                                                                    )),
                                                            )
                                                            .child(
                                                                div()
                                                                    .font_family("JetBrains Mono")
                                                                    .text_size(text_caption())
                                                                    .font_weight(if is_soul_active {
                                                                        FontWeight::MEDIUM
                                                                    } else {
                                                                        FontWeight::NORMAL
                                                                    })
                                                                    .text_color(c(
                                                                        if is_soul_active {
                                                                            TEXT_PRIMARY
                                                                        } else {
                                                                            TEXT_SECONDARY
                                                                        },
                                                                    ))
                                                                    .child("SOUL.md"),
                                                            ),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_size(text_micro())
                                                            .text_color(c(TEXT_MUTED))
                                                            .child("定义"),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .id("role-mem-index-item")
                                                    .h(px(32.0))
                                                    .px_2p5()
                                                    .rounded(px(RADIUS_SM))
                                                    .cursor_pointer()
                                                    .bg(c(if is_index_active {
                                                        BG_ACTIVE
                                                    } else {
                                                        BG_PANEL
                                                    }))
                                                    .hover(|s| {
                                                        s.bg(c(if is_index_active {
                                                            BG_ACTIVE
                                                        } else {
                                                            BG_HOVER
                                                        }))
                                                    })
                                                    .flex()
                                                    .items_center()
                                                    .justify_between()
                                                    .gap_1p5()
                                                    .on_click(cx.listener(|this, _, window, cx| {
                                                        this.select_role_memory_file(
                                                            None, window, cx,
                                                        );
                                                    }))
                                                    .child(
                                                        div()
                                                            .flex()
                                                            .items_center()
                                                            .gap_1p5()
                                                            .min_w_0()
                                                            .child(
                                                                icon(IconName::Brain, 13.0)
                                                                    .text_color(c(
                                                                        if is_index_active {
                                                                            ACCENT_BLUE
                                                                        } else {
                                                                            TEXT_MUTED
                                                                        },
                                                                    )),
                                                            )
                                                            .child(
                                                                div()
                                                                    .font_family("JetBrains Mono")
                                                                    .text_size(text_caption())
                                                                    .font_weight(if is_index_active {
                                                                        FontWeight::MEDIUM
                                                                    } else {
                                                                        FontWeight::NORMAL
                                                                    })
                                                                    .text_color(c(
                                                                        if is_index_active {
                                                                            TEXT_PRIMARY
                                                                        } else {
                                                                            TEXT_SECONDARY
                                                                        },
                                                                    ))
                                                                    .child("MEMORY.md"),
                                                            ),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_size(text_micro())
                                                            .text_color(c(TEXT_MUTED))
                                                            .child("记忆"),
                                                    ),
                                            ),
                                    )
                                    .child(div().h(px(1.0)).bg(c(BORDER_SUBTLE)))
                                    .child(
                                        div()
                                            .pl_2()
                                            .pr_0p5()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .gap_1()
                                            .child(
                                                div()
                                                    .text_size(text_micro())
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(c(TEXT_MUTED))
                                                    .child(format!(
                                                        "专题笔记 (memory/ · {})",
                                                        form.topics.len()
                                                    )),
                                            )
                                            .child(
                                                icon_action_trigger(
                                                    "role-topic-add-toggle",
                                                    form.creating_topic,
                                                )
                                                .tooltip(tip(if form.creating_topic {
                                                    "收起新建专题"
                                                } else {
                                                    "新建专题笔记"
                                                }))
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    let next = this
                                                        .extensions
                                                        .role_studio
                                                        .as_mut()
                                                        .map(|f| {
                                                            f.creating_topic = !f.creating_topic;
                                                            f.creating_topic
                                                        })
                                                        .unwrap_or(false);
                                                    if next {
                                                        this.extensions
                                                            .role_inputs
                                                            .new_topic_input
                                                            .update(cx, |s, cx| {
                                                                s.set_value("", window, cx);
                                                                s.focus(window, cx);
                                                            });
                                                    }
                                                    cx.notify();
                                                }))
                                                .child(icon(IconName::Plus, 12.5)),
                                            ),
                                    )
                                    .when(form.creating_topic, |col| {
                                        col.child(
                                            div()
                                                .p_2()
                                                .rounded(px(RADIUS_MD))
                                                .bg(c(BG_CANVAS))
                                                .border_1()
                                                .border_color(c(BORDER_SUBTLE))
                                                .flex()
                                                .flex_col()
                                                .gap_1p5()
                                                .child(form_input(
                                                    &self.extensions.role_inputs.new_topic_input,
                                                    false,
                                                ))
                                                .child(
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .justify_end()
                                                        .gap_1()
                                                        .child(
                                                            compact_button(
                                                                "role-topic-create-cancel",
                                                            )
                                                            .px_2()
                                                            .label("取消")
                                                            .on_click(cx.listener(
                                                                |this, _, _, cx| {
                                                                    if let Some(f) = this
                                                                        .extensions
                                                                        .role_studio
                                                                        .as_mut()
                                                                    {
                                                                        f.creating_topic = false;
                                                                    }
                                                                    cx.notify();
                                                                },
                                                            )),
                                                        )
                                                        .child(
                                                            compact_primary_button(
                                                                "role-topic-create-confirm",
                                                            )
                                                            .px_2p5()
                                                            .label("创建")
                                                            .on_click(cx.listener(
                                                                |this, _, window, cx| {
                                                                    this.create_role_memory_topic(
                                                                        window, cx,
                                                                    );
                                                                },
                                                            )),
                                                        ),
                                                ),
                                        )
                                    })
                                    .when(form.topics.is_empty() && !form.creating_topic, |col| {
                                        col.child(
                                            div()
                                                .px_2()
                                                .py_1()
                                                .text_size(text_micro())
                                                .text_color(c(TEXT_MUTED))
                                                .child(
                                                    "暂无专题，点击右上角 + 新建或由 Agent 自动沉淀。",
                                                ),
                                        )
                                    })
                                    .child(topic_list),
                            ),
                    ),
            )
            // Unified Full-Bleed Markdown Editor Canvas
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .child(
                        div()
                            .h(px(38.0))
                            .flex_shrink_0()
                            .px_4()
                            .bg(c(BG_PANEL))
                            .border_b_1()
                            .border_color(c(BORDER_SUBTLE))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .font_family("JetBrains Mono")
                                    .text_size(text_micro())
                                    .text_color(c(TEXT_SECONDARY))
                                    .child(active_label),
                            )
                            .child(mode_switcher),
                    )
                    .child(editor_canvas),
            )
            .into_any_element()
    }
}
