//! Settings → 角色与流程 (Dedicated Collaboration & Workflow Studio).
//!
//! Separated cleanly from low-level CLI plugins (`MCP 与 Skills`), this section pairs
//! **流程 (Workflows)** and **角色 (Roles)** side-by-side with shared Global / Project scope
//! selection, full-canvas visual stage pipeline editing, per-workflow Orchestrator role
//! selection, and one-click Project default workflow binding.

use std::path::PathBuf;

use aio_workbench::{
    BUILTIN_ROLE_COORDINATOR, BUILTIN_ROLE_IMPLEMENTER, ExtensionScope, GateMode, RoleDefinition,
    RoleScope, WorkflowDefinition, WorkflowMeta, WorkflowStageDef, is_builtin_workflow_id,
    sanitize_workflow_id,
};
use gpui::{
    AnyElement, AppContext as _, Context, Entity, FontWeight, InteractiveElement, IntoElement,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::{
    Sizable as _,
    button::{Button, ButtonVariants as _},
    input::InputState,
    menu::{DropdownMenu as _, PopupMenuItem},
};

use super::extensions::PendingDelete;
use super::roles::{role_badge_tone, role_color_token};
use super::{row_divider, setting_row};
use crate::app_view::{AioApp, DomainTab, SettingsSection};
use crate::theme::{
    ACCENT_AMBER, ACCENT_AMBER_BG, ACCENT_AMBER_BORDER, ACCENT_BLUE, ACCENT_RED, ACCENT_RED_BG,
    ACCENT_RED_BORDER, ACCENT_RED_TEXT, BG_CARD, BG_INPUT, BG_PANEL, BORDER_STRONG, BORDER_SUBTLE,
    IconName, RADIUS_MD, SUBBAR_HEIGHT, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, c,
    compact_button, compact_danger_button, compact_primary_button, icon, matched_dropdown_menu,
    text_caption, text_micro, text_title, text_ui, tip,
};
use crate::ui::{
    BadgeTone, badge, control_inset_shadow, icon_action_trigger, segmented_item, segmented_track,
    select_trigger_button, surface_card,
};
use crate::views::modals::form_input;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TeamSubTab {
    #[default]
    Workflows,
    Roles,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct WorkflowStageDraft {
    pub id: String,
    pub role_id: String,
    pub gate_mode: GateMode,
    pub max_reworks: u8,
    pub title_input: Entity<InputState>,
    pub artifact_input: Entity<InputState>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct WorkflowFormState {
    pub original_id: Option<String>,
    pub target_scope: RoleScope,
    pub file_path: Option<PathBuf>,
    pub orchestrator_role_id: String,
    pub stages: Vec<WorkflowStageDraft>,
}

pub(super) struct WorkflowEditorInputs {
    pub id_input: Entity<InputState>,
    pub name_input: Entity<InputState>,
    pub desc_input: Entity<InputState>,
}

impl WorkflowEditorInputs {
    pub fn new(window: &mut Window, cx: &mut Context<AioApp>) -> Self {
        Self {
            id_input: cx.new(|cx| InputState::new(window, cx).placeholder("例如 feature_delivery")),
            name_input: cx.new(|cx| InputState::new(window, cx).placeholder("例如 需求标准研发")),
            desc_input: cx.new(|cx| {
                InputState::new(window, cx).placeholder("简要描述该流程适用场景与阶段闭环")
            }),
        }
    }
}

fn new_stage_draft(
    spec: WorkflowStageDef,
    window: &mut Window,
    cx: &mut Context<AioApp>,
) -> WorkflowStageDraft {
    let title_input = cx.new(|cx| {
        let mut s = InputState::new(window, cx).placeholder("例如 工程开发");
        s.set_value(spec.title, window, cx);
        s
    });
    let artifact_input = cx.new(|cx| {
        let mut s = InputState::new(window, cx).placeholder("例如 01-spec.md");
        s.set_value(spec.default_artifact, window, cx);
        s
    });
    WorkflowStageDraft {
        id: spec.id,
        role_id: spec.role_id,
        gate_mode: spec.gate_mode,
        max_reworks: spec.max_reworks,
        title_input,
        artifact_input,
    }
}

impl AioApp {
    /// Opens Settings → 角色与流程 directly onto the `流程` tab (optionally pre-selecting a project scope).
    pub fn open_workflows_settings(
        &mut self,
        project_id: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.close_modal(cx);
        self.settings_section = SettingsSection::RolesAndWorkflows;
        self.transition_domain_to(DomainTab::Settings, cx);
        self.sync_team_settings_scope(cx);
        if let Some(pid) = project_id
            && let Some(proj) = self.service.get_project(&pid)
        {
            self.extensions.team_scope = ExtensionScope::Project {
                project_id: proj.id,
                project_name: proj.name,
                root_path: proj.root_path,
            };
        }
        self.extensions.team_tab = TeamSubTab::Workflows;
        self.extensions.workflow_studio = None;
        self.extensions.role_studio = None;
        cx.notify();
    }

    pub(super) fn sync_team_settings_scope(&mut self, cx: &mut Context<Self>) {
        if let ExtensionScope::Project { project_id, .. } = &self.extensions.team_scope
            && self.service.get_project(project_id).is_none()
        {
            self.extensions.team_scope = ExtensionScope::Global;
        }
        self.extensions.error = None;
        self.extensions.pending_delete = None;
        self.service.invalidate_roles_cache();
        self.service.invalidate_workflows_cache();
        cx.notify();
    }

    pub(super) fn visible_workflows_in_team_settings(&self) -> Vec<WorkflowDefinition> {
        let (pid, scope) = self.extensions_role_scope();
        match scope {
            RoleScope::Global => self.service.list_workflows_by_scope(None, RoleScope::Global),
            RoleScope::Project => self.service.list_workflows_for_project(pid.as_deref()),
        }
    }

    pub fn set_project_default_workflow_ui(
        &mut self,
        project_id: String,
        workflow_id: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let wf_label = workflow_id.as_deref().and_then(|wid| {
            self.service
                .resolve_workflow_for_project(Some(&project_id), wid)
                .map(|w| w.meta.name)
        });
        match self
            .service
            .set_project_default_workflow(&project_id, workflow_id.clone())
        {
            Ok(()) => {
                let msg = match wf_label {
                    Some(name) => format!("已将该项目的默认流程设为「{name}」"),
                    None => "已取消项目默认流程（新建会话默认轻量模式）".to_owned(),
                };
                self.show_toast(msg, cx);
                cx.notify();
            }
            Err(err) => {
                self.show_toast(format!("设置默认流程失败：{err}"), cx);
            }
        }
    }

    fn open_new_workflow_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (_, scope) = self.extensions_role_scope();
        self.extensions
            .workflow_inputs
            .id_input
            .update(cx, |s, cx| s.set_value("", window, cx));
        self.extensions
            .workflow_inputs
            .name_input
            .update(cx, |s, cx| s.set_value("", window, cx));
        self.extensions
            .workflow_inputs
            .desc_input
            .update(cx, |s, cx| s.set_value("", window, cx));
        let default_stages = vec![
            new_stage_draft(
                WorkflowStageDef {
                    id: "implement".into(),
                    title: "工程开发".into(),
                    role_id: BUILTIN_ROLE_IMPLEMENTER.into(),
                    gate_mode: GateMode::AutoAdvance,
                    max_reworks: 2,
                    default_artifact: "01-dev-summary.md".into(),
                },
                window,
                cx,
            ),
            new_stage_draft(
                WorkflowStageDef {
                    id: "review".into(),
                    title: "代码评审".into(),
                    role_id: aio_workbench::BUILTIN_ROLE_REVIEWER.into(),
                    gate_mode: GateMode::ManualGate,
                    max_reworks: 2,
                    default_artifact: "02-review.md".into(),
                },
                window,
                cx,
            ),
        ];
        self.extensions.error = None;
        self.extensions.workflow_studio = Some(WorkflowFormState {
            original_id: None,
            target_scope: scope,
            file_path: None,
            orchestrator_role_id: BUILTIN_ROLE_COORDINATOR.to_owned(),
            stages: default_stages,
        });
        self.extensions
            .workflow_inputs
            .id_input
            .update(cx, |s, cx| s.focus(window, cx));
        cx.notify();
    }

    fn open_edit_workflow_form(
        &mut self,
        wf: &WorkflowDefinition,
        target_scope: RoleScope,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.extensions
            .workflow_inputs
            .id_input
            .update(cx, |s, cx| s.set_value(wf.meta.id.clone(), window, cx));
        self.extensions
            .workflow_inputs
            .name_input
            .update(cx, |s, cx| s.set_value(wf.meta.name.clone(), window, cx));
        self.extensions
            .workflow_inputs
            .desc_input
            .update(cx, |s, cx| {
                s.set_value(wf.meta.description.clone(), window, cx)
            });
        let stages = wf
            .meta
            .stages
            .iter()
            .cloned()
            .map(|st| new_stage_draft(st, window, cx))
            .collect();
        self.extensions.error = None;
        self.extensions.workflow_studio = Some(WorkflowFormState {
            original_id: Some(wf.meta.id.clone()),
            target_scope,
            file_path: (wf.scope == target_scope).then(|| wf.file_path.clone()),
            orchestrator_role_id: wf.meta.orchestrator_role_id.clone(),
            stages,
        });
        cx.notify();
    }

    fn add_workflow_stage_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let next_idx = self
            .extensions
            .workflow_studio
            .as_ref()
            .map(|f| f.stages.len() + 1)
            .unwrap_or(1);
        let draft = new_stage_draft(
            WorkflowStageDef {
                id: format!("stage_{next_idx}"),
                title: format!("阶段 {next_idx}"),
                role_id: BUILTIN_ROLE_IMPLEMENTER.to_owned(),
                gate_mode: GateMode::AutoAdvance,
                max_reworks: 2,
                default_artifact: format!("{next_idx:02}-deliverable.md"),
            },
            window,
            cx,
        );
        if let Some(f) = self.extensions.workflow_studio.as_mut() {
            f.stages.push(draft);
        }
        cx.notify();
    }

    fn submit_workflow_form(&mut self, cx: &mut Context<Self>) {
        let Some(form) = self.extensions.workflow_studio.clone() else {
            return;
        };
        let raw_id = self
            .extensions
            .workflow_inputs
            .id_input
            .read(cx)
            .value()
            .trim()
            .to_owned();
        let name = self
            .extensions
            .workflow_inputs
            .name_input
            .read(cx)
            .value()
            .trim()
            .to_owned();
        let description = self
            .extensions
            .workflow_inputs
            .desc_input
            .read(cx)
            .value()
            .trim()
            .to_owned();
        let id = match sanitize_workflow_id(form.original_id.as_deref().unwrap_or(&raw_id)) {
            Ok(v) => v,
            Err(err) => {
                self.extensions.error = Some(err.to_string());
                cx.notify();
                return;
            }
        };
        let stages: Vec<WorkflowStageDef> = form
            .stages
            .iter()
            .map(|st| WorkflowStageDef {
                id: st.id.clone(),
                title: st.title_input.read(cx).value().trim().to_owned(),
                role_id: st.role_id.clone(),
                gate_mode: st.gate_mode,
                max_reworks: st.max_reworks,
                default_artifact: st.artifact_input.read(cx).value().trim().to_owned(),
            })
            .collect();
        let meta = WorkflowMeta {
            id: id.clone(),
            name,
            description,
            orchestrator_role_id: form.orchestrator_role_id.clone(),
            stages,
            builtin: is_builtin_workflow_id(&id),
        };
        let (pid, _) = self.extensions_role_scope();
        match self
            .service
            .save_workflow_definition(pid.as_deref(), form.target_scope, meta)
        {
            Ok(saved) => {
                if let Some(st) = self.extensions.workflow_studio.as_mut() {
                    st.original_id = Some(saved.meta.id.clone());
                    st.file_path = Some(saved.file_path.clone());
                }
                self.extensions.error = None;
                let scope_note = match saved.scope {
                    RoleScope::Global => "全局",
                    RoleScope::Project => "项目覆盖",
                };
                self.show_toast(
                    format!("已保存流程「{}」（{scope_note}）", saved.meta.name),
                    cx,
                );
                cx.notify();
            }
            Err(err) => {
                self.extensions.error = Some(format!("保存流程失败：{err}"));
                cx.notify();
            }
        }
    }

    fn confirm_delete_workflow(
        &mut self,
        workflow_id: String,
        scope: RoleScope,
        cx: &mut Context<Self>,
    ) {
        self.extensions.pending_delete = None;
        let (pid, _) = self.extensions_role_scope();
        match self
            .service
            .delete_workflow_definition(pid.as_deref(), scope, &workflow_id)
        {
            Ok(()) => {
                let msg = match scope {
                    RoleScope::Project => format!("已移除项目级流程覆盖 `{workflow_id}`"),
                    RoleScope::Global => format!("已删除流程 `{workflow_id}`"),
                };
                self.show_toast(msg, cx);
                cx.notify();
            }
            Err(err) => {
                self.extensions.error = Some(format!("删除流程失败：{err}"));
                cx.notify();
            }
        }
    }

    fn reset_builtin_workflow_ui(&mut self, workflow_id: String, cx: &mut Context<Self>) {
        match self.service.reset_builtin_workflow_definition(&workflow_id) {
            Ok(restored) => {
                self.show_toast(
                    format!("已恢复内置流程「{}」默认定义", restored.meta.name),
                    cx,
                );
                cx.notify();
            }
            Err(err) => {
                self.extensions.error = Some(format!("恢复内置流程失败：{err}"));
                cx.notify();
            }
        }
    }

    fn render_team_scope_dropdown(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let current_scope = self.extensions.team_scope.clone();
        let projects: Vec<(String, String, String)> = self
            .service
            .list_projects()
            .into_iter()
            .map(|p| (p.id, p.name, p.root_path))
            .collect();
        let label = current_scope.label();
        let weak = cx.entity().downgrade();

        Button::new("team-scope-picker")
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
                    .max_w(px(200.0))
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .text_size(text_caption())
                    .text_color(c(TEXT_PRIMARY))
                    .child(
                        icon(
                            if matches!(current_scope, ExtensionScope::Global) {
                                IconName::Globe
                            } else {
                                IconName::Folder
                            },
                            12.5,
                        )
                        .text_color(c(TEXT_SECONDARY)),
                    )
                    .child(div().truncate().child(label))
                    .child(icon(IconName::ChevronDown, 12.0).text_color(c(TEXT_MUTED))),
            )
            .dropdown_menu(move |mut menu, _window, _cx| {
                let w_global = weak.clone();
                let is_global = matches!(current_scope, ExtensionScope::Global);
                menu = menu.item(
                    PopupMenuItem::new("全局配置")
                        .checked(is_global)
                        .on_click(move |_, _, cx| {
                            if let Some(app) = w_global.upgrade() {
                                app.update(cx, |this, cx| {
                                    this.extensions.team_scope = ExtensionScope::Global;
                                    this.extensions.role_studio = None;
                                    this.extensions.workflow_studio = None;
                                    this.extensions.pending_delete = None;
                                    this.extensions.error = None;
                                    cx.notify();
                                });
                            }
                        }),
                );
                if !projects.is_empty() {
                    menu = menu.separator();
                    for (pid, pname, root_path) in &projects {
                        let checked = matches!(
                            &current_scope,
                            ExtensionScope::Project { project_id, .. } if project_id == pid
                        );
                        let scope_val = ExtensionScope::Project {
                            project_id: pid.clone(),
                            project_name: pname.clone(),
                            root_path: root_path.clone(),
                        };
                        let w_proj = weak.clone();
                        menu = menu.item(
                            PopupMenuItem::new(format!("项目 · {pname}"))
                                .checked(checked)
                                .on_click(move |_, _, cx| {
                                    if let Some(app) = w_proj.upgrade() {
                                        let s = scope_val.clone();
                                        app.update(cx, |this, cx| {
                                            this.extensions.team_scope = s;
                                            this.extensions.role_studio = None;
                                            this.extensions.workflow_studio = None;
                                            this.extensions.pending_delete = None;
                                            this.extensions.error = None;
                                            cx.notify();
                                        });
                                    }
                                }),
                        );
                    }
                }
                menu
            })
    }

    pub(super) fn render_roles_and_workflows_settings_page(
        &self,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.extensions.team_tab == TeamSubTab::Roles && self.extensions.role_studio.is_some() {
            return self.render_role_studio_page(cx);
        }
        if self.extensions.team_tab == TeamSubTab::Workflows
            && self.extensions.workflow_studio.is_some()
        {
            return self.render_workflow_studio_page(cx);
        }

        let tab = self.extensions.team_tab;
        let wf_count = self.visible_workflows_in_team_settings().len();
        let role_count = self.visible_roles_in_extensions().len();
        let error_msg = self.extensions.error.clone();

        let sub_tabs = segmented_track()
            .child(
                segmented_item("team-tab-workflows", tab == TeamSubTab::Workflows)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.extensions.team_tab = TeamSubTab::Workflows;
                        this.extensions.pending_delete = None;
                        this.extensions.error = None;
                        cx.notify();
                    }))
                    .child(format!("流程 ({wf_count})")),
            )
            .child(
                segmented_item("team-tab-roles", tab == TeamSubTab::Roles)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.extensions.team_tab = TeamSubTab::Roles;
                        this.extensions.pending_delete = None;
                        this.extensions.error = None;
                        cx.notify();
                    }))
                    .child(format!("角色 ({role_count})")),
            );

        div()
            .w_full()
            .max_w(px(820.0))
            .mx_auto()
            .px_6()
            .py_6()
            .flex()
            .flex_col()
            .gap_5()
            // Page Header
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_size(text_title())
                            .line_height(crate::theme::lh_title())
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(TEXT_PRIMARY))
                            .child("角色与流程"),
                    )
                    .child(
                        div()
                            .text_size(text_caption())
                            .text_color(c(TEXT_MUTED))
                            .child("定义可复用的角色与多阶段协作流程；项目引入默认流程后，新建会话自动绑定该流程及其编排者。"),
                    ),
            )
            // Toolbar: sub-tabs + scope picker + actions
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .flex_wrap()
                    .child(sub_tabs)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(self.render_team_scope_dropdown(cx))
                            .when(tab == TeamSubTab::Workflows, |bar| {
                                bar.child(
                                    compact_primary_button("team-wf-add")
                                        .px_3()
                                        .label("新建流程")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.open_new_workflow_form(window, cx);
                                        })),
                                )
                            })
                            .when(tab == TeamSubTab::Roles, |bar| {
                                bar.child(self.render_roles_toolbar_actions(cx))
                            }),
                    ),
            )
            .when_some(error_msg, |col, err| {
                col.child(
                    div()
                        .px_3p5()
                        .py_2()
                        .rounded(px(RADIUS_MD))
                        .bg(c(ACCENT_RED_BG))
                        .border_1()
                        .border_color(c(ACCENT_RED_BORDER))
                        .text_size(text_caption())
                        .text_color(c(ACCENT_RED_TEXT))
                        .child(err),
                )
            })
            .child(match tab {
                TeamSubTab::Workflows => self.render_workflows_list_card(cx).into_any_element(),
                TeamSubTab::Roles => self.render_roles_list_card(cx).into_any_element(),
            })
            .into_any_element()
    }

    fn render_workflows_list_card(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let workflows = self.visible_workflows_in_team_settings();
        let (pid_opt, view_scope) = self.extensions_role_scope();
        let roles_map: std::collections::HashMap<String, RoleDefinition> = self
            .service
            .list_roles_for_project(pid_opt.as_deref())
            .into_iter()
            .map(|r| (r.meta.id.clone(), r))
            .collect();
        let project_default_wf = pid_opt
            .as_deref()
            .and_then(|pid| self.service.get_project(pid))
            .and_then(|p| p.default_workflow_id);

        if workflows.is_empty() {
            return surface_card()
                .px_5()
                .py_8()
                .flex()
                .flex_col()
                .items_center()
                .gap_2p5()
                .child(icon(IconName::ListTree, 22.0).text_color(c(TEXT_MUTED)))
                .child(
                    div()
                        .text_size(text_ui())
                        .text_color(c(TEXT_SECONDARY))
                        .child("暂无可用流程"),
                )
                .child(
                    compact_primary_button("team-wf-empty-add")
                        .px_3()
                        .label("新建流程")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_new_workflow_form(window, cx);
                        })),
                );
        }

        let mut card = surface_card();
        for (idx, wf) in workflows.iter().enumerate() {
            if idx > 0 {
                card = card.child(row_divider());
            }
            let wf_id = wf.meta.id.clone();
            let is_builtin = is_builtin_workflow_id(&wf_id);
            let is_project_default = project_default_wf.as_deref() == Some(wf_id.as_str());
            let can_delete = match wf.scope {
                RoleScope::Project => true,
                RoleScope::Global => !is_builtin,
            };
            let is_confirming = matches!(
                &self.extensions.pending_delete,
                Some(PendingDelete::Workflow { workflow_id: tid, scope })
                    if tid == &wf_id && *scope == wf.scope
            );
            let orch_role = roles_map.get(&wf.meta.orchestrator_role_id);
            let orch_name = orch_role
                .map(|r| r.meta.name.clone())
                .unwrap_or_else(|| wf.meta.orchestrator_role_id.clone());
            let orch_tone = orch_role
                .map(|r| role_badge_tone(r.meta.color))
                .unwrap_or(BadgeTone::Purple);

            let wf_for_edit = wf.clone();
            let wf_for_clone = wf.clone();
            let id_for_reset = wf_id.clone();
            let id_for_del = wf_id.clone();
            let id_for_confirm = wf_id.clone();
            let del_scope = wf.scope;

            let mut stage_chain = div().flex().flex_wrap().items_center().gap_1();
            for (si, st) in wf.meta.stages.iter().enumerate() {
                if si > 0 {
                    stage_chain = stage_chain
                        .child(icon(IconName::ArrowRight, 11.0).text_color(c(TEXT_MUTED)));
                }
                let role_label = roles_map
                    .get(&st.role_id)
                    .map(|r| r.meta.name.as_str())
                    .unwrap_or(&st.role_id);
                let is_manual = st.gate_mode == GateMode::ManualGate;
                stage_chain = stage_chain.child(
                    div()
                        .px_2()
                        .py(px(2.0))
                        .rounded(px(RADIUS_MD))
                        .bg(c(if is_manual { ACCENT_AMBER_BG } else { BG_INPUT }))
                        .border_1()
                        .border_color(c(if is_manual {
                            ACCENT_AMBER_BORDER
                        } else {
                            BORDER_SUBTLE
                        }))
                        .flex()
                        .items_center()
                        .gap_1()
                        .text_size(text_micro())
                        .text_color(c(if is_manual {
                            ACCENT_AMBER
                        } else {
                            TEXT_SECONDARY
                        }))
                        .child(format!("{} · {role_label}", st.title))
                        .when(is_manual, |d| d.child("🔒")),
                );
            }

            card = card.child(
                div()
                    .px_4()
                    .py_3p5()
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
                                    .gap_1p5()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_1p5()
                                            .flex_wrap()
                                            .child(
                                                div()
                                                    .text_size(text_ui())
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(c(TEXT_PRIMARY))
                                                    .child(wf.meta.name.clone()),
                                            )
                                            .child(
                                                div()
                                                    .font_family("JetBrains Mono")
                                                    .text_size(text_micro())
                                                    .text_color(c(TEXT_MUTED))
                                                    .child(wf_id.clone()),
                                            )
                                            .child(badge(format!("编排者：{orch_name}"), orch_tone))
                                            .when(is_project_default, |r| {
                                                r.child(badge("当前项目默认", BadgeTone::Green))
                                            })
                                            .when(wf.overrides_global, |r| {
                                                r.child(badge("覆盖全局", BadgeTone::Amber))
                                            })
                                            .when(
                                                view_scope == RoleScope::Project
                                                    && wf.scope == RoleScope::Global,
                                                |r| r.child(badge("全局继承", BadgeTone::Neutral)),
                                            )
                                            .when(is_builtin && wf.scope == RoleScope::Global, |r| {
                                                r.child(badge("内置", BadgeTone::Neutral))
                                            }),
                                    )
                                    .when(!wf.meta.description.trim().is_empty(), |col| {
                                        col.child(
                                            div()
                                                .text_size(text_caption())
                                                .text_color(c(TEXT_SECONDARY))
                                                .child(wf.meta.description.clone()),
                                        )
                                    })
                                    .child(stage_chain),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .when_some(pid_opt.clone(), |row, pid| {
                                        let wf_bind = wf_id.clone();
                                        row.child(
                                            compact_button(SharedString::from(format!(
                                                "team-wf-default-{idx}"
                                            )))
                                            .px_2p5()
                                            .label(if is_project_default {
                                                "取消默认"
                                            } else {
                                                "设为项目默认"
                                            })
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                let next = if is_project_default {
                                                    None
                                                } else {
                                                    Some(wf_bind.clone())
                                                };
                                                this.set_project_default_workflow_ui(
                                                    pid.clone(),
                                                    next,
                                                    cx,
                                                );
                                            })),
                                        )
                                    })
                                    .when(
                                        view_scope == RoleScope::Project
                                            && wf.scope == RoleScope::Global,
                                        |row| {
                                            row.child(
                                                compact_button(SharedString::from(format!(
                                                    "team-wf-override-{idx}"
                                                )))
                                                .px_2()
                                                .label("覆写")
                                                .tooltip("复制到当前项目 .aio/workflows/ 定制")
                                                .on_click(cx.listener(
                                                    move |this, _, window, cx| {
                                                        this.open_edit_workflow_form(
                                                            &wf_for_clone,
                                                            RoleScope::Project,
                                                            window,
                                                            cx,
                                                        );
                                                    },
                                                )),
                                            )
                                        },
                                    )
                                    .child(
                                        icon_action_trigger(
                                            SharedString::from(format!("team-wf-edit-{idx}")),
                                            false,
                                        )
                                        .tooltip(tip("编辑流程与阶段"))
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.open_edit_workflow_form(
                                                &wf_for_edit,
                                                wf_for_edit.scope,
                                                window,
                                                cx,
                                            );
                                        }))
                                        .child(icon(IconName::Pencil, 13.0)),
                                    )
                                    .when(is_builtin && wf.scope == RoleScope::Global, |row| {
                                        row.child(
                                            icon_action_trigger(
                                                SharedString::from(format!("team-wf-reset-{idx}")),
                                                false,
                                            )
                                            .tooltip(tip("恢复内置默认流程"))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.reset_builtin_workflow_ui(
                                                    id_for_reset.clone(),
                                                    cx,
                                                );
                                            }))
                                            .child(icon(IconName::Undo2, 13.0)),
                                        )
                                    })
                                    .when(can_delete, |row| {
                                        row.child(
                                            icon_action_trigger(
                                                SharedString::from(format!("team-wf-del-{idx}")),
                                                is_confirming,
                                            )
                                            .tooltip(tip(if del_scope == RoleScope::Project {
                                                "移除项目覆盖（回退到全局）"
                                            } else {
                                                "删除流程"
                                            }))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.extensions.pending_delete =
                                                    Some(PendingDelete::Workflow {
                                                        workflow_id: id_for_del.clone(),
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
                                            format!("确认移除项目级流程覆盖 `{id_for_confirm}`？")
                                        } else {
                                            format!("确认删除流程 `{id_for_confirm}`？")
                                        }),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_1p5()
                                        .child(
                                            compact_button(SharedString::from(format!(
                                                "team-wf-del-no-{idx}"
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
                                                "team-wf-del-yes-{idx}"
                                            )))
                                            .px_2p5()
                                            .label("确认删除")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.confirm_delete_workflow(
                                                    id_for_confirm.clone(),
                                                    del_scope,
                                                    cx,
                                                );
                                            })),
                                        ),
                                ),
                        )
                    }),
            );
        }
        card
    }

    /// Full-canvas visual Workflow Studio: configure workflow metadata, pick its Orchestrator
    /// role, and visually compose/reorder stages with role bindings and gate modes.
    fn render_workflow_studio_page(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(form) = self.extensions.workflow_studio.as_ref() else {
            return div().into_any_element();
        };
        let is_edit = form.original_id.is_some();
        let (pid_opt, _) = self.extensions_role_scope();
        let roles = self.service.list_roles_for_project(pid_opt.as_deref());
        let name_val = self
            .extensions
            .workflow_inputs
            .name_input
            .read(cx)
            .value()
            .trim()
            .to_owned();
        let title_text = if !name_val.is_empty() {
            name_val
        } else if let Some(id) = &form.original_id {
            id.clone()
        } else {
            "新建流程".to_owned()
        };
        let scope_badge = match form.target_scope {
            RoleScope::Global => ("全局", BadgeTone::Neutral),
            RoleScope::Project => ("项目覆盖", BadgeTone::Amber),
        };
        let error_msg = self.extensions.error.clone();
        let file_path = form.file_path.clone();

        let hint = |text: &'static str| -> Option<AnyElement> {
            Some(
                div()
                    .text_size(text_micro())
                    .text_color(c(TEXT_MUTED))
                    .child(text)
                    .into_any_element(),
            )
        };

        // Orchestrator Role dropdown
        let orch_dropdown = {
            let cur_id = form.orchestrator_role_id.clone();
            let cur_role = roles.iter().find(|r| r.meta.id == cur_id);
            let trigger_label = cur_role
                .map(|r| format!("{} ({})", r.meta.name, r.meta.id))
                .unwrap_or_else(|| cur_id.clone());
            let trigger_dot = cur_role
                .map(|r| role_color_token(r.meta.color))
                .unwrap_or(ACCENT_BLUE);
            let role_items: Vec<(String, String)> = roles
                .iter()
                .map(|r| {
                    (
                        r.meta.id.clone(),
                        format!("{} · {} ({})", r.meta.name, r.meta.kind.label_zh(), r.meta.id),
                    )
                })
                .collect();
            let weak = cx.entity().downgrade();
            matched_dropdown_menu(
                select_trigger_button("wf-orch-role-picker").child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .child(
                                    div()
                                        .size(px(7.0))
                                        .rounded_full()
                                        .flex_shrink_0()
                                        .bg(c(trigger_dot)),
                                )
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(text_ui())
                                        .text_color(c(TEXT_PRIMARY))
                                        .child(trigger_label),
                                ),
                        )
                        .child(
                            icon(IconName::ChevronDown, 14.0)
                                .flex_shrink_0()
                                .text_color(c(TEXT_MUTED)),
                        ),
                ),
                true,
                300.0,
                move |mut menu, _, _| {
                    for (rid, lbl) in &role_items {
                        let rid_c = rid.clone();
                        let weak_c = weak.clone();
                        menu = menu.item(
                            PopupMenuItem::new(lbl.clone())
                                .checked(rid == &cur_id)
                                .on_click(move |_, _, cx| {
                                    let _ = weak_c.update(cx, |app, cx| {
                                        if let Some(f) = app.extensions.workflow_studio.as_mut() {
                                            f.orchestrator_role_id = rid_c.clone();
                                            cx.notify();
                                        }
                                    });
                                }),
                        );
                    }
                    menu.max_h(px(280.0)).scrollable(true)
                },
            )
        };

        let stage_count = form.stages.len();
        let stage_cards: Vec<AnyElement> = form
            .stages
            .iter()
            .enumerate()
            .map(|(idx, st)| {
                let can_up = idx > 0;
                let can_down = idx + 1 < stage_count;
                let can_remove = stage_count > 1;
                let is_manual = st.gate_mode == GateMode::ManualGate;
                let next_gate = st.gate_mode.toggle();

                let cur_role_id = st.role_id.clone();
                let cur_role = roles.iter().find(|r| r.meta.id == cur_role_id);
                let role_label = cur_role
                    .map(|r| r.meta.name.clone())
                    .unwrap_or_else(|| cur_role_id.clone());
                let role_dot = cur_role
                    .map(|r| role_color_token(r.meta.color))
                    .unwrap_or(ACCENT_BLUE);
                let role_items: Vec<(String, String)> = roles
                    .iter()
                    .map(|r| (r.meta.id.clone(), format!("{} ({})", r.meta.name, r.meta.id)))
                    .collect();
                let weak = cx.entity().downgrade();

                let stage_role_picker = matched_dropdown_menu(
                    select_trigger_button(SharedString::from(format!("wf-st-role-{idx}"))).child(
                        div()
                            .w_full()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_1p5()
                            .child(
                                div()
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .child(
                                        div()
                                            .size(px(6.5))
                                            .rounded_full()
                                            .flex_shrink_0()
                                            .bg(c(role_dot)),
                                    )
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(text_caption())
                                            .text_color(c(TEXT_PRIMARY))
                                            .child(role_label),
                                    ),
                            )
                            .child(
                                icon(IconName::ChevronDown, 12.5)
                                    .flex_shrink_0()
                                    .text_color(c(TEXT_MUTED)),
                            ),
                    ),
                    true,
                    240.0,
                    move |mut menu, _, _| {
                        for (rid, lbl) in &role_items {
                            let rid_c = rid.clone();
                            let weak_c = weak.clone();
                            menu = menu.item(
                                PopupMenuItem::new(lbl.clone())
                                    .checked(rid == &cur_role_id)
                                    .on_click(move |_, _, cx| {
                                        let _ = weak_c.update(cx, |app, cx| {
                                            if let Some(f) =
                                                app.extensions.workflow_studio.as_mut()
                                                && let Some(s) = f.stages.get_mut(idx)
                                            {
                                                s.role_id = rid_c.clone();
                                                cx.notify();
                                            }
                                        });
                                    }),
                            );
                        }
                        menu.max_h(px(260.0)).scrollable(true)
                    },
                );

                div()
                    .p_3p5()
                    .rounded_lg()
                    .bg(c(BG_CARD))
                    .border_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .flex_col()
                    .gap_2p5()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .size(px(20.0))
                                            .rounded_full()
                                            .bg(c(ACCENT_BLUE))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .text_size(text_micro())
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(c(BG_PANEL))
                                            .child(format!("{}", idx + 1)),
                                    )
                                    .child(
                                        div()
                                            .w(px(200.0))
                                            .child(form_input(&st.title_input, false)),
                                    )
                                    .child(div().w(px(176.0)).child(stage_role_picker)),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .when(can_up, |r| {
                                        r.child(
                                            icon_action_trigger(
                                                SharedString::from(format!("wf-st-up-{idx}")),
                                                false,
                                            )
                                            .tooltip(tip("上移阶段"))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                if let Some(f) =
                                                    this.extensions.workflow_studio.as_mut()
                                                    && idx > 0
                                                {
                                                    f.stages.swap(idx - 1, idx);
                                                    cx.notify();
                                                }
                                            }))
                                            .child(icon(IconName::ArrowUp, 12.5)),
                                        )
                                    })
                                    .when(can_down, |r| {
                                        r.child(
                                            icon_action_trigger(
                                                SharedString::from(format!("wf-st-down-{idx}")),
                                                false,
                                            )
                                            .tooltip(tip("下移阶段"))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                if let Some(f) =
                                                    this.extensions.workflow_studio.as_mut()
                                                    && idx + 1 < f.stages.len()
                                                {
                                                    f.stages.swap(idx, idx + 1);
                                                    cx.notify();
                                                }
                                            }))
                                            .child(icon(IconName::ArrowDown, 12.5)),
                                        )
                                    })
                                    .when(can_remove, |r| {
                                        r.child(
                                            icon_action_trigger(
                                                SharedString::from(format!("wf-st-del-{idx}")),
                                                false,
                                            )
                                            .tooltip(tip("删除该阶段"))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                if let Some(f) =
                                                    this.extensions.workflow_studio.as_mut()
                                                    && f.stages.len() > 1
                                                    && idx < f.stages.len()
                                                {
                                                    f.stages.remove(idx);
                                                    cx.notify();
                                                }
                                            }))
                                            .child(
                                                icon(IconName::Trash, 12.5)
                                                    .text_color(c(ACCENT_RED)),
                                            ),
                                        )
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .justify_between()
                            .gap_3()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .text_size(text_micro())
                                            .text_color(c(TEXT_MUTED))
                                            .child("阶段闸门"),
                                    )
                                    .child(
                                        div()
                                            .id(SharedString::from(format!("wf-st-gate-{idx}")))
                                            .h(px(24.0))
                                            .px_2p5()
                                            .rounded(px(RADIUS_MD))
                                            .cursor_pointer()
                                            .bg(c(if is_manual {
                                                ACCENT_AMBER_BG
                                            } else {
                                                BG_INPUT
                                            }))
                                            .border_1()
                                            .border_color(c(if is_manual {
                                                ACCENT_AMBER_BORDER
                                            } else {
                                                BORDER_SUBTLE
                                            }))
                                            .hover(|s| s.border_color(c(BORDER_STRONG)))
                                            .flex()
                                            .items_center()
                                            .text_size(text_micro())
                                            .text_color(c(if is_manual {
                                                ACCENT_AMBER
                                            } else {
                                                TEXT_SECONDARY
                                            }))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                if let Some(f) =
                                                    this.extensions.workflow_studio.as_mut()
                                                    && let Some(s) = f.stages.get_mut(idx)
                                                {
                                                    s.gate_mode = next_gate;
                                                    cx.notify();
                                                }
                                            }))
                                            .child(st.gate_mode.label_zh()),
                                    )
                                    .child(
                                        div()
                                            .ml_2()
                                            .text_size(text_micro())
                                            .text_color(c(TEXT_MUTED))
                                            .child("最大返工"),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .child(
                                                compact_button(SharedString::from(format!(
                                                    "wf-st-rw-dec-{idx}"
                                                )))
                                                .w(px(22.0))
                                                .px_0()
                                                .label("-")
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    if let Some(f) =
                                                        this.extensions.workflow_studio.as_mut()
                                                        && let Some(s) = f.stages.get_mut(idx)
                                                    {
                                                        s.max_reworks =
                                                            s.max_reworks.saturating_sub(1);
                                                        cx.notify();
                                                    }
                                                })),
                                            )
                                            .child(
                                                div()
                                                    .w(px(20.0))
                                                    .text_center()
                                                    .font_family("JetBrains Mono")
                                                    .text_size(text_caption())
                                                    .text_color(c(TEXT_PRIMARY))
                                                    .child(st.max_reworks.to_string()),
                                            )
                                            .child(
                                                compact_button(SharedString::from(format!(
                                                    "wf-st-rw-inc-{idx}"
                                                )))
                                                .w(px(22.0))
                                                .px_0()
                                                .label("+")
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    if let Some(f) =
                                                        this.extensions.workflow_studio.as_mut()
                                                        && let Some(s) = f.stages.get_mut(idx)
                                                    {
                                                        s.max_reworks =
                                                            (s.max_reworks + 1).min(5);
                                                        cx.notify();
                                                    }
                                                })),
                                            ),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .child(
                                        div()
                                            .text_size(text_micro())
                                            .text_color(c(TEXT_MUTED))
                                            .child("默认产物"),
                                    )
                                    .child(
                                        div()
                                            .w(px(168.0))
                                            .child(form_input(&st.artifact_input, false)),
                                    ),
                            ),
                    )
                    .into_any_element()
            })
            .collect();

        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .h_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            // Top Studio Bar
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
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                compact_button("wf-studio-back")
                                    .px_2()
                                    .icon(IconName::ArrowLeft)
                                    .label("流程列表")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.extensions.workflow_studio = None;
                                        this.extensions.error = None;
                                        cx.notify();
                                    })),
                            )
                            .child(div().w(px(1.0)).h(px(16.0)).bg(c(BORDER_SUBTLE)))
                            .child(icon(IconName::ListTree, 14.0).text_color(c(ACCENT_BLUE)))
                            .child(
                                div()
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
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .when_some(file_path, |row, p| {
                                row.child(
                                    icon_action_trigger("wf-studio-reveal", false)
                                        .tooltip(tip("在系统文件管理器中定位流程配置文件"))
                                        .on_click(cx.listener(move |_, _, _, cx| {
                                            cx.reveal_path(&p);
                                        }))
                                        .child(icon(IconName::FolderOpen, 13.5)),
                                )
                            })
                            .child(
                                compact_primary_button("wf-studio-save")
                                    .px_3()
                                    .icon(IconName::Save)
                                    .label(if is_edit { "保存流程" } else { "创建流程" })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.submit_workflow_form(cx);
                                    })),
                            ),
                    ),
            )
            .when_some(error_msg, |col, err| {
                col.child(
                    div()
                        .flex_shrink_0()
                        .px_4()
                        .py_2()
                        .bg(c(ACCENT_RED_BG))
                        .border_b_1()
                        .border_color(c(ACCENT_RED_BORDER))
                        .text_size(text_caption())
                        .text_color(c(ACCENT_RED_TEXT))
                        .child(err),
                )
            })
            // Smooth single-layer scrollable body
            .child(
                div()
                    .id("wf-studio-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(
                        div()
                            .w_full()
                            .max_w(px(860.0))
                            .mx_auto()
                            .px_6()
                            .py_6()
                            .flex()
                            .flex_col()
                            .gap_5()
                            .child(
                                surface_card()
                                    .flex_shrink_0()
                                    .when(!is_edit, |card| {
                                        card.child(setting_row(
                                            "流程 ID",
                                            hint("小写字母、数字、下划线或连字符"),
                                            div().w(px(280.0)).max_w_full().child(form_input(
                                                &self.extensions.workflow_inputs.id_input,
                                                false,
                                            )),
                                        ))
                                        .child(row_divider())
                                    })
                                    .child(setting_row(
                                        "流程名称",
                                        None,
                                        div().w(px(280.0)).max_w_full().child(form_input(
                                            &self.extensions.workflow_inputs.name_input,
                                            false,
                                        )),
                                    ))
                                    .child(row_divider())
                                    .child(setting_row(
                                        "流程简介",
                                        None,
                                        div().w(px(380.0)).max_w_full().child(form_input(
                                            &self.extensions.workflow_inputs.desc_input,
                                            false,
                                        )),
                                    ))
                                    .child(row_divider())
                                    .child(setting_row(
                                        "流程编排者角色",
                                        hint("新建绑定该流程的会话时，主会话自动以该角色启动并负责协调各阶段"),
                                        orch_dropdown,
                                    )),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .flex()
                                    .flex_col()
                                    .gap_2p5()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .child(
                                                div()
                                                    .text_size(text_ui())
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(c(TEXT_PRIMARY))
                                                    .child(format!("阶段流水线 ({stage_count})")),
                                            )
                                            .child(
                                                compact_button("wf-studio-add-stage")
                                                    .px_2p5()
                                                    .icon(IconName::Plus)
                                                    .label("添加阶段")
                                                    .on_click(cx.listener(
                                                        |this, _, window, cx| {
                                                            this.add_workflow_stage_draft(
                                                                window, cx,
                                                            );
                                                        },
                                                    )),
                                            ),
                                    )
                                    .children(stage_cards),
                            ),
                    ),
            )
            .into_any_element()
    }
}
