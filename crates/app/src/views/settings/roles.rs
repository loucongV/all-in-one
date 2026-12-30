//! Settings → Extensions → 角色 (File-Based Roles) management tab and editor modal.
//!
//! Manages Orca-style role directories (`role.json` + `SOUL.md` + `MEMORY.md` + `memory/<topic>.md`)
//! across Global (`<app_data_dir>/roles/`) and Project (`<project>/.aio/roles/`) scopes, including
//! one-click imports from `.claude/agents/` and `~/.orca/bots/`.

use aio_agent::AgentKind;
use aio_workbench::{
    ExtensionScope, RoleColor, RoleDefinition, RoleKind, RoleMeta, RoleScope, is_builtin_role_id,
    sanitize_role_id,
};
use gpui::{
    AnyElement, AppContext as _, Context, Entity, FontWeight, InteractiveElement, IntoElement,
    MouseButton, ParentElement, ScrollHandle, SharedString, StatefulInteractiveElement, Styled,
    Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{
    Sizable as _,
    button::{Button, ButtonVariants as _},
    input::{InputState, Textarea, TextareaState},
    menu::{DropdownMenu as _, PopupMenuItem},
    scroll::ScrollableElement as _,
};

use super::extensions::{ActiveExtensionEditor, ExtensionsSubTab, PendingDelete};
use super::{row_divider, setting_row};
use crate::app_view::{ActiveModal, AioApp, DomainTab, SettingsSection};
use crate::theme::{
    ACCENT_AMBER, ACCENT_BLUE, ACCENT_BLUE_BG, ACCENT_BLUE_BORDER, ACCENT_GREEN, ACCENT_PURPLE,
    ACCENT_RED, ACCENT_RED_BG, ACCENT_RED_BORDER, ACCENT_RED_TEXT, BG_INPUT, BG_PANEL,
    BORDER_STRONG, BORDER_SUBTLE, IconName, ModalSize, RADIUS_MD, TEXT_MUTED, TEXT_PRIMARY,
    TEXT_PROSE, TEXT_SECONDARY, TypographyExt as _, agent_icon, c, compact_button,
    compact_danger_button, compact_primary_button, icon, text_caption, text_micro, text_ui, tip,
};
use crate::ui::{
    BadgeTone, badge, control_inset_shadow, icon_action_trigger, segmented_item, segmented_track,
    surface_card,
};
use crate::views::markdown::{MarkdownTextViewCache, render_markdown_with_mermaid};
use crate::views::modals::{form_input, modal_shell};

const ROLE_MODAL_HEIGHT: f32 = 660.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum RoleDocTab {
    #[default]
    Soul,
    Memory,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct RoleFormState {
    pub original_id: Option<String>,
    pub target_scope: RoleScope,
    pub kind: RoleKind,
    pub color: RoleColor,
    pub agent: Option<AgentKind>,
    pub mode: Option<String>,
    pub existing_skills: Vec<String>,
    pub existing_tags: Vec<String>,
    pub doc_tab: RoleDocTab,
    pub preview_mode: bool,
}

pub(super) struct RoleEditorInputs {
    pub id_input: Entity<InputState>,
    pub name_input: Entity<InputState>,
    pub desc_input: Entity<InputState>,
    pub model_input: Entity<InputState>,
    pub thought_input: Entity<InputState>,
    pub soul_input: Entity<TextareaState>,
    pub memory_input: Entity<TextareaState>,
    pub preview_cache: MarkdownTextViewCache,
    pub scroll_handle: ScrollHandle,
}

impl RoleEditorInputs {
    pub fn new(window: &mut Window, cx: &mut Context<AioApp>) -> Self {
        Self {
            id_input: cx.new(|cx| InputState::new(window, cx).placeholder("例如 backend-dev")),
            name_input: cx.new(|cx| InputState::new(window, cx).placeholder("例如 后端工程师")),
            desc_input: cx.new(|cx| {
                InputState::new(window, cx).placeholder("一句话描述该角色的职责边界与专长")
            }),
            model_input: cx.new(|cx| {
                InputState::new(window, cx).placeholder("可选，留空沿用当前会话模型")
            }),
            thought_input: cx.new(|cx| {
                InputState::new(window, cx).placeholder("可选，如 high / medium / low")
            }),
            soul_input: cx.new(|cx| {
                TextareaState::new(window, cx)
                    .rows(10)
                    .placeholder("# 角色定位\n\n写明工作方式、工程原则、验收标准与禁止事项…")
            }),
            memory_input: cx.new(|cx| {
                TextareaState::new(window, cx)
                    .rows(10)
                    .placeholder("# Role Memory\n\n- [2026-04-01] 记录长期约定、踩坑与架构结论…")
            }),
            preview_cache: MarkdownTextViewCache::default(),
            scroll_handle: ScrollHandle::new(),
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
    /// Opens Settings → Extensions directly onto the `角色` sub-tab.
    pub fn open_roles_settings(&mut self, cx: &mut Context<Self>) {
        self.close_modal(cx);
        self.settings_section = SettingsSection::Extensions;
        self.transition_domain_to(DomainTab::Settings, cx);
        self.open_extensions_settings(cx);
        self.extensions.tab = ExtensionsSubTab::Roles;
        cx.notify();
    }

    pub(super) fn extensions_role_scope(&self) -> (Option<String>, RoleScope) {
        match &self.extensions.scope {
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
        self.extensions.role_inputs.model_input.update(cx, |s, cx| {
            s.set_value("", window, cx);
        });
        self.extensions
            .role_inputs
            .thought_input
            .update(cx, |s, cx| {
                s.set_value("", window, cx);
            });
        self.extensions.role_inputs.soul_input.update(cx, |s, cx| {
            s.set_value("# 角色定位\n\n", window, cx);
        });
        self.extensions
            .role_inputs
            .memory_input
            .update(cx, |s, cx| {
                s.set_value("# Role Memory\n", window, cx);
            });
        self.extensions.error = None;
        self.extensions
            .role_inputs
            .scroll_handle
            .set_offset(gpui::point(px(0.0), px(0.0)));
        self.extensions.editor = Some(ActiveExtensionEditor::RoleForm(RoleFormState {
            original_id: None,
            target_scope: scope,
            kind: RoleKind::Worker,
            color: RoleColor::Blue,
            agent: None,
            mode: None,
            existing_skills: Vec::new(),
            existing_tags: Vec::new(),
            doc_tab: RoleDocTab::Soul,
            preview_mode: false,
        }));
        self.active_modal = Some(ActiveModal::ExtensionEditor);
        self.extensions.role_inputs.id_input.update(cx, |s, cx| {
            s.focus(window, cx);
        });
        cx.notify();
    }

    pub(super) fn open_edit_role_form(
        &mut self,
        role: &RoleDefinition,
        target_scope: RoleScope,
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
        self.extensions.role_inputs.model_input.update(cx, |s, cx| {
            s.set_value(role.meta.model.clone().unwrap_or_default(), window, cx);
        });
        self.extensions
            .role_inputs
            .thought_input
            .update(cx, |s, cx| {
                s.set_value(
                    role.meta.thought_level.clone().unwrap_or_default(),
                    window,
                    cx,
                );
            });
        self.extensions.role_inputs.soul_input.update(cx, |s, cx| {
            s.set_value(role.soul.clone(), window, cx);
        });
        self.extensions
            .role_inputs
            .memory_input
            .update(cx, |s, cx| {
                s.set_value(role.memory.clone(), window, cx);
            });
        self.extensions.error = None;
        self.extensions
            .role_inputs
            .scroll_handle
            .set_offset(gpui::point(px(0.0), px(0.0)));
        self.extensions.editor = Some(ActiveExtensionEditor::RoleForm(RoleFormState {
            original_id: Some(role.meta.id.clone()),
            target_scope,
            kind: role.meta.kind,
            color: role.meta.color,
            agent: role.meta.agent,
            mode: role.meta.mode.clone(),
            existing_skills: role.meta.skills.clone(),
            existing_tags: role.meta.tags.clone(),
            doc_tab: RoleDocTab::Soul,
            preview_mode: false,
        }));
        self.active_modal = Some(ActiveModal::ExtensionEditor);
        self.extensions.role_inputs.name_input.update(cx, |s, cx| {
            s.focus(window, cx);
        });
        cx.notify();
    }

    pub(super) fn submit_role_form(&mut self, cx: &mut Context<Self>) {
        let Some(ActiveExtensionEditor::RoleForm(form)) = self.extensions.editor.clone() else {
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
        let model_raw = self
            .extensions
            .role_inputs
            .model_input
            .read(cx)
            .value()
            .trim()
            .to_owned();
        let thought_raw = self
            .extensions
            .role_inputs
            .thought_input
            .read(cx)
            .value()
            .trim()
            .to_owned();
        let soul = self
            .extensions
            .role_inputs
            .soul_input
            .read(cx)
            .value()
            .to_string();
        let memory = self
            .extensions
            .role_inputs
            .memory_input
            .read(cx)
            .value()
            .to_string();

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
            model: (!model_raw.is_empty()).then_some(model_raw),
            thought_level: (!thought_raw.is_empty()).then_some(thought_raw),
            mode: form.mode,
            skills: form.existing_skills,
            tags: form.existing_tags,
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
                self.extensions.editor = None;
                self.extensions.error = None;
                if matches!(self.active_modal, Some(ActiveModal::ExtensionEditor)) {
                    self.active_modal = None;
                }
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
    ) -> gpui::Div {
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

        let role_for_edit = role.clone();
        let role_for_clone = role.clone();
        let id_for_reset = role_id.clone();
        let id_for_del = role_id.clone();
        let id_for_confirm = role_id.clone();
        let del_scope = role.scope;

        div()
            .px_4()
            .py_3()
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
                                    .child(badge(role.meta.kind.label_zh(), role_badge_tone(role.meta.color)))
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
                                        row.child(badge(kind.name(), crate::ui::agent_badge_tone(kind)))
                                    })
                                    .when_some(role.meta.mode.as_deref(), |row, m| {
                                        row.child(badge(role_mode_label(m), BadgeTone::Neutral))
                                    })
                                    .when_some(role.meta.model.as_deref(), |row, m| {
                                        row.child(badge(m.to_owned(), BadgeTone::Neutral))
                                    })
                                    .child(format!("记忆 {mem_lines} 条")),
                            ),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap_1p5()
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
                                                window,
                                                cx,
                                            );
                                        })),
                                    )
                                },
                            )
                            .child(
                                icon_action_trigger(
                                    SharedString::from(format!("ext-role-edit-{idx}")),
                                    false,
                                )
                                .tooltip(tip("编辑角色定义与记忆"))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.open_edit_role_form(
                                        &role_for_edit,
                                        role_for_edit.scope,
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
                        .child(
                            div()
                                .text_size(text_caption())
                                .text_color(c(ACCENT_RED_TEXT))
                                .child(if del_scope == RoleScope::Project {
                                    format!("确认移除项目级覆盖 `{id_for_confirm}`？")
                                } else {
                                    format!("确认删除角色 `{id_for_confirm}` 及其 SOUL/MEMORY 文件？")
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

    pub(super) fn render_role_editor_modal(
        &self,
        form: &RoleFormState,
        error_banner: Option<gpui::Div>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_edit = form.original_id.is_some();
        let title = match &form.original_id {
            Some(id) => format!("编辑角色 · {id}"),
            None => "新建角色".to_owned(),
        };
        let scope_subtitle = match form.target_scope {
            RoleScope::Global => "全局角色 (~/.aio/roles/)".to_owned(),
            RoleScope::Project => format!("项目覆盖 ({} · .aio/roles/)", self.extensions.scope.label()),
        };

        let kind_switcher = segmented_track()
            .children([RoleKind::Worker, RoleKind::Coordinator, RoleKind::Reviewer].into_iter().map(
                |k| {
                    segmented_item(
                        SharedString::from(format!("role-kind-{k:?}")),
                        form.kind == k,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(ActiveExtensionEditor::RoleForm(f)) =
                            this.extensions.editor.as_mut()
                        {
                            f.kind = k;
                            cx.notify();
                        }
                    }))
                    .child(k.label_zh())
                },
            ));

        let color_picker = div()
            .flex()
            .items_center()
            .gap_2()
            .children(RoleColor::ALL.into_iter().map(|col| {
                let selected = form.color == col;
                div()
                    .id(SharedString::from(format!("role-color-{col:?}")))
                    .size(px(22.0))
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
                        if let Some(ActiveExtensionEditor::RoleForm(f)) =
                            this.extensions.editor.as_mut()
                        {
                            f.color = col;
                            cx.notify();
                        }
                    }))
                    .child(div().size(px(12.0)).rounded_full().bg(c(role_color_token(col))))
            }));

        let mut agent_row = div().flex().flex_wrap().items_center().gap_1p5();
        agent_row = agent_row.child(
            div()
                .id("role-agent-none")
                .h(px(26.0))
                .px_2()
                .rounded(px(RADIUS_MD))
                .border_1()
                .border_color(c(if form.agent.is_none() {
                    ACCENT_BLUE_BORDER
                } else {
                    BORDER_SUBTLE
                }))
                .bg(c(if form.agent.is_none() {
                    ACCENT_BLUE_BG
                } else {
                    BG_INPUT
                }))
                .cursor_pointer()
                .flex()
                .items_center()
                .text_size(text_caption())
                .text_color(c(if form.agent.is_none() {
                    ACCENT_BLUE
                } else {
                    TEXT_SECONDARY
                }))
                .on_click(cx.listener(|this, _, _, cx| {
                    if let Some(ActiveExtensionEditor::RoleForm(f)) =
                        this.extensions.editor.as_mut()
                    {
                        f.agent = None;
                        cx.notify();
                    }
                }))
                .child("不限定"),
        );
        for kind in AgentKind::ALL {
            let selected = form.agent == Some(kind);
            agent_row = agent_row.child(
                div()
                    .id(SharedString::from(format!("role-agent-{}", kind.id())))
                    .h(px(26.0))
                    .px_2()
                    .rounded(px(RADIUS_MD))
                    .border_1()
                    .border_color(c(if selected {
                        ACCENT_BLUE_BORDER
                    } else {
                        BORDER_SUBTLE
                    }))
                    .bg(c(if selected { ACCENT_BLUE_BG } else { BG_INPUT }))
                    .cursor_pointer()
                    .hover(|s| s.border_color(c(BORDER_STRONG)))
                    .flex()
                    .items_center()
                    .gap_1()
                    .text_size(text_caption())
                    .text_color(c(if selected {
                        ACCENT_BLUE
                    } else {
                        TEXT_SECONDARY
                    }))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(ActiveExtensionEditor::RoleForm(f)) =
                            this.extensions.editor.as_mut()
                        {
                            f.agent = Some(kind);
                            cx.notify();
                        }
                    }))
                    .child(agent_icon(kind, 12.5))
                    .child(kind.name()),
            );
        }

        let mode_options: [(Option<&'static str>, &'static str); 4] = [
            (None, "不限定"),
            (Some("read-only"), "只读规划"),
            (Some("edit"), "代码编辑"),
            (Some("full"), "全权限"),
        ];
        let mode_switcher = segmented_track().children(mode_options.into_iter().map(
            |(val, label)| {
                let selected = form.mode.as_deref() == val;
                let id_suffix = val.unwrap_or("none");
                segmented_item(
                    SharedString::from(format!("role-mode-{id_suffix}")),
                    selected,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(ActiveExtensionEditor::RoleForm(f)) =
                        this.extensions.editor.as_mut()
                    {
                        f.mode = val.map(str::to_owned);
                        cx.notify();
                    }
                }))
                .child(label)
            },
        ));

        let is_soul_tab = form.doc_tab == RoleDocTab::Soul;
        let is_preview = form.preview_mode;
        let doc_preview = is_preview.then(|| {
            let text = if is_soul_tab {
                self.extensions
                    .role_inputs
                    .soul_input
                    .read(cx)
                    .value()
                    .to_string()
            } else {
                self.extensions
                    .role_inputs
                    .memory_input
                    .read(cx)
                    .value()
                    .to_string()
            };
            render_markdown_with_mermaid(
                &self.extensions.role_inputs.preview_cache,
                if is_soul_tab {
                    "ext-role-soul-preview"
                } else {
                    "ext-role-memory-preview"
                },
                &text,
                cx,
            )
        });

        let hint = |text: &'static str| -> Option<AnyElement> {
            Some(
                div()
                    .text_size(text_micro())
                    .text_color(c(TEXT_MUTED))
                    .child(text)
                    .into_any_element(),
            )
        };

        modal_shell(ModalSize::Lg.width_px())
            .h(px(ROLE_MODAL_HEIGHT))
            .max_h_full()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(self.render_modal_header(
                title,
                Some(scope_subtitle),
                "ext-modal-close-role",
                cx,
            ))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .child(
                        div()
                            .id("ext-role-modal-scroll")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.extensions.role_inputs.scroll_handle)
                            .child(
                                div()
                                    .w_full()
                                    .px_5()
                                    .py_4()
                                    .flex()
                                    .flex_col()
                                    .gap_3()
                                    .when_some(error_banner, |col, b| col.child(b))
                                    .child(
                                        surface_card()
                                            .flex_shrink_0()
                                            .when(!is_edit, |card| {
                                                card.child(setting_row(
                                                    "角色 ID",
                                                    hint("小写字母、数字、连字符，对应目录名"),
                                                    div().w(px(260.)).max_w_full().child(form_input(
                                                        &self.extensions.role_inputs.id_input,
                                                        false,
                                                    )),
                                                ))
                                                .child(row_divider())
                                            })
                                            .child(setting_row(
                                                "显示名称",
                                                None,
                                                div().w(px(260.)).max_w_full().child(form_input(
                                                    &self.extensions.role_inputs.name_input,
                                                    false,
                                                )),
                                            ))
                                            .child(row_divider())
                                            .child(setting_row(
                                                "职责简介",
                                                None,
                                                div().w(px(360.)).max_w_full().child(form_input(
                                                    &self.extensions.role_inputs.desc_input,
                                                    false,
                                                )),
                                            ))
                                            .child(row_divider())
                                            .child(setting_row("角色定位", None, kind_switcher))
                                            .child(row_divider())
                                            .child(setting_row("标识颜色", None, color_picker))
                                            .child(row_divider())
                                            .child(setting_row(
                                                "自动切换智能体",
                                                hint("切换该角色时自动切换到对应 Agent（空闲会话生效）"),
                                                agent_row,
                                            ))
                                            .child(row_divider())
                                            .child(setting_row(
                                                "自动切换权限模式",
                                                hint("自动映射到目标 Agent 的对应权限挡位"),
                                                mode_switcher,
                                            ))
                                            .child(row_divider())
                                            .child(setting_row(
                                                "推荐模型 / 思考深度",
                                                hint("可选，留空保持会话当前配置"),
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap_2()
                                                    .child(div().w(px(200.)).child(form_input(
                                                        &self.extensions.role_inputs.model_input,
                                                        false,
                                                    )))
                                                    .child(div().w(px(130.)).child(form_input(
                                                        &self.extensions.role_inputs.thought_input,
                                                        false,
                                                    ))),
                                            )),
                                    )
                                    .child(
                                        surface_card()
                                            .flex_shrink_0()
                                            .px_4()
                                            .py_3()
                                            .gap_2()
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .justify_between()
                                                    .gap_2()
                                                    .child(
                                                        segmented_track()
                                                            .child(
                                                                segmented_item(
                                                                    "role-doc-soul",
                                                                    is_soul_tab,
                                                                )
                                                                .on_click(cx.listener(|this, _, _, cx| {
                                                                    if let Some(
                                                                        ActiveExtensionEditor::RoleForm(f),
                                                                    ) = this.extensions.editor.as_mut()
                                                                    {
                                                                        f.doc_tab = RoleDocTab::Soul;
                                                                        cx.notify();
                                                                    }
                                                                }))
                                                                .child("角色定义 (SOUL.md)"),
                                                            )
                                                            .child(
                                                                segmented_item(
                                                                    "role-doc-memory",
                                                                    !is_soul_tab,
                                                                )
                                                                .on_click(cx.listener(|this, _, _, cx| {
                                                                    if let Some(
                                                                        ActiveExtensionEditor::RoleForm(f),
                                                                    ) = this.extensions.editor.as_mut()
                                                                    {
                                                                        f.doc_tab = RoleDocTab::Memory;
                                                                        cx.notify();
                                                                    }
                                                                }))
                                                                .child("长期记忆 (MEMORY.md)"),
                                                            ),
                                                    )
                                                    .child(
                                                        segmented_track()
                                                            .child(
                                                                segmented_item(
                                                                    "role-doc-edit",
                                                                    !is_preview,
                                                                )
                                                                .on_click(cx.listener(|this, _, _, cx| {
                                                                    if let Some(
                                                                        ActiveExtensionEditor::RoleForm(f),
                                                                    ) = this.extensions.editor.as_mut()
                                                                    {
                                                                        f.preview_mode = false;
                                                                        cx.notify();
                                                                    }
                                                                }))
                                                                .child("编辑"),
                                                            )
                                                            .child(
                                                                segmented_item(
                                                                    "role-doc-preview",
                                                                    is_preview,
                                                                )
                                                                .on_click(cx.listener(|this, _, _, cx| {
                                                                    if let Some(
                                                                        ActiveExtensionEditor::RoleForm(f),
                                                                    ) = this.extensions.editor.as_mut()
                                                                    {
                                                                        f.preview_mode = true;
                                                                        cx.notify();
                                                                    }
                                                                }))
                                                                .child("预览"),
                                                            ),
                                                    ),
                                            )
                                            .child(if let Some(preview_el) = doc_preview {
                                                div()
                                                    .min_h(px(200.0))
                                                    .max_h(px(360.0))
                                                    .id("ext-role-doc-preview-scroll")
                                                    .overflow_y_scroll()
                                                    .rounded(px(RADIUS_MD))
                                                    .bg(c(BG_PANEL))
                                                    .border_1()
                                                    .border_color(c(BORDER_SUBTLE))
                                                    .px_4()
                                                    .py_3()
                                                    .typo_body()
                                                    .text_color(c(TEXT_PROSE))
                                                    .child(preview_el)
                                                    .into_any_element()
                                            } else {
                                                let textarea_state = if is_soul_tab {
                                                    &self.extensions.role_inputs.soul_input
                                                } else {
                                                    &self.extensions.role_inputs.memory_input
                                                };
                                                div()
                                                    .rounded(px(RADIUS_MD))
                                                    .bg(c(BG_INPUT))
                                                    .border_1()
                                                    .border_color(c(BORDER_SUBTLE))
                                                    .px_3()
                                                    .py_2()
                                                    .child(
                                                        Textarea::new(textarea_state)
                                                            .appearance(false)
                                                            .bordered(false)
                                                            .text_size(text_caption()),
                                                    )
                                                    .into_any_element()
                                            }),
                                    ),
                            ),
                    )
                    .vertical_scrollbar(&self.extensions.role_inputs.scroll_handle),
            )
            .child(self.render_extension_modal_footer(
                "ext-role-cancel",
                "ext-role-save",
                if is_edit { "保存角色" } else { "创建角色" },
                false,
                |this, _, _, cx| this.submit_role_form(cx),
                cx,
            ))
            .into_any_element()
    }
}
