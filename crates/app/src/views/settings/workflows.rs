//! Settings → 角色与流程 (Dedicated Collaboration & Workflow Studio).
//!
//! Separated cleanly from low-level CLI plugins (`MCP 与 Skills`), this section pairs
//! **流程 (Workflows)** and **角色 (Roles)** side-by-side with shared Global / Project scope
//! selection, full-canvas visual stage pipeline editing, per-workflow Orchestrator role
//! selection, and one-click Project default workflow binding.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::rc::Rc;

use aio_workbench::{
    BUILTIN_ROLE_COORDINATOR, BUILTIN_ROLE_IMPLEMENTER, ExtensionScope, GateMode, RoleDefinition,
    RoleScope, WorkflowDefinition, WorkflowMeta, WorkflowStageDef, is_builtin_workflow_id,
    sanitize_workflow_id,
};
use gpui::{
    AnyElement, AppContext as _, Context, Entity, FocusHandle, FontWeight, InteractiveElement,
    IntoElement, MouseButton, ParentElement, SharedString, StatefulInteractiveElement, Styled,
    Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{
    Sizable as _,
    button::{Button, ButtonVariants as _},
    input::{InputEvent, InputState},
    menu::{DropdownMenu as _, PopupMenuItem},
};

use super::extensions::PendingDelete;
use super::roles::role_badge_tone;
use super::row_divider;
use crate::app_view::{AioApp, DomainTab, SettingsSection};
use crate::theme::{
    ACCENT_AMBER, ACCENT_AMBER_BG, ACCENT_AMBER_BORDER, ACCENT_RED, ACCENT_RED_BG,
    ACCENT_RED_BORDER, ACCENT_RED_TEXT, BG_HOVER, BG_INPUT, BORDER_SUBTLE, IconName, RADIUS_MD,
    TEXT_MUTED,
    TEXT_PRIMARY, TEXT_SECONDARY, c, compact_button, compact_danger_button, compact_primary_button,
    icon, text_caption, text_micro, text_title, text_ui, tip,
};
use crate::ui::{
    BadgeTone, badge, control_inset_shadow, icon_action_trigger, segmented_item, segmented_track,
    surface_card,
};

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
    pub rework_target_stage_id: Option<String>,
    pub title_input: Entity<InputState>,
    pub artifact_input: Entity<InputState>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum WorkflowLayoutDir {
    #[default]
    Horizontal,
    Vertical,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum WorkflowSelection {
    #[default]
    Orchestrator,
    Stage(usize),
    /// Sequential forward pipe (`0` = Orchestrator -> Stage 0, `N` = Stage N-1 -> End).
    ForwardEdge(usize),
    /// Explicit rework return Loop wire originating from `stage_idx`.
    ReworkEdge(usize),
    /// Outer multi-round business iteration Loop arch.
    OuterLoopEdge,
}

pub(super) const CANVAS_KEY_ORCHESTRATOR: &str = "__orchestrator__";
pub(super) const CANVAS_KEY_END: &str = "__end__";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum CanvasNodeId {
    Orchestrator,
    Stage(usize),
    End,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum WireDragOp {
    /// Dragging a fresh wire from `from`'s output or loop handle to connect to another node.
    ConnectFrom {
        from: CanvasNodeId,
        loop_handle: bool,
    },
    /// Dragging the arrowhead (target) of an existing rework Loop wire to another node (or empty space to disconnect).
    RetargetRework { from_idx: usize },
    /// Dragging the tail (source) of an existing rework Loop wire to another node (or empty space to disconnect).
    RebaseRework {
        old_from_idx: usize,
        fixed_target_idx: usize,
    },
    /// Dragging the arrowhead (target) of the outer multi-round Loop arch (or empty space to disable Loop).
    RetargetOuterLoop,
    /// Dragging the arrowhead (target) of forward link `link_idx` (`src -> new_dst`, or empty space to DELETE the link).
    RetargetForward { link_idx: usize },
    /// Dragging the tail (source) of forward link `link_idx` (`new_src -> dst`, or empty space to DELETE the link).
    RebaseForward { link_idx: usize },
}

#[derive(Debug, Clone, PartialEq)]
pub(super) enum CanvasInteraction {
    /// Panning the 2D canvas camera by dragging empty space.
    Panning {
        start_mouse: (f32, f32),
        start_pan: (f32, f32),
        moved: bool,
    },
    /// Moving a node card freely in 2D world space (click if movement stays below threshold).
    DraggingNode {
        node: CanvasNodeId,
        start_mouse: (f32, f32),
        start_world_pos: (f32, f32),
        moved: bool,
    },
    /// Dragging a live bezier wire (new connection OR reconnecting an existing edge endpoint).
    ConnectingWire {
        op: WireDragOp,
        anchor_world_pt: (f32, f32),
        cursor_world_pt: (f32, f32),
        hovered_target: Option<CanvasNodeId>,
    },
}

#[derive(Debug, Clone)]
pub(super) struct WorkflowFormState {
    pub original_id: Option<String>,
    pub target_scope: RoleScope,
    pub file_path: Option<PathBuf>,
    pub orchestrator_role_id: String,
    pub loop_enabled: bool,
    pub next_round_entry_stage_id: Option<String>,
    pub stages: Vec<WorkflowStageDraft>,
    pub selection: WorkflowSelection,
    pub layout_dir: WorkflowLayoutDir,
    /// Free 2D world-space top-left positions keyed by `__orchestrator__`, stage ID, and `__end__`.
    pub node_positions: BTreeMap<String, (f32, f32)>,
    /// Explicit directed forward links `(src_key, dst_key)` on the visual canvas.
    /// Every forward link is a real, selectable, reconnectable, and deletable edge.
    pub forward_links: Vec<(String, String)>,
    pub zoom: f32,
    pub pan_offset: (f32, f32),
    pub interaction: Option<CanvasInteraction>,
    /// Last measured viewport rectangle `(origin_x, origin_y, width, height)` in window pixels.
    pub viewport_bounds: Rc<Cell<(f32, f32, f32, f32)>>,
    /// Focus handle for the interactive canvas viewport so Delete/Backspace/Esc work without
    /// interfering with text editing inside the right-hand Property Inspector.
    pub canvas_focus: FocusHandle,
}

pub(super) struct WorkflowEditorInputs {
    pub id_input: Entity<InputState>,
    pub name_input: Entity<InputState>,
    pub desc_input: Entity<InputState>,
}

impl WorkflowEditorInputs {
    pub fn new(window: &mut Window, cx: &mut Context<AioApp>) -> Self {
        let name_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("例如 需求标准研发"));
        cx.subscribe(&name_input, |_this, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();
        Self {
            id_input: cx.new(|cx| InputState::new(window, cx).placeholder("例如 feature_delivery")),
            name_input,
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
    for input in [&title_input, &artifact_input] {
        cx.subscribe(input, |_this, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();
    }
    WorkflowStageDraft {
        id: spec.id,
        role_id: spec.role_id,
        gate_mode: spec.gate_mode,
        max_reworks: spec.max_reworks,
        rework_target_stage_id: spec.rework_target_stage_id,
        title_input,
        artifact_input,
    }
}

/// Builds the default sequential forward links `Orchestrator -> stages[0] -> ... -> End`.
pub(super) fn build_default_forward_links(stages: &[WorkflowStageDraft]) -> Vec<(String, String)> {
    if stages.is_empty() {
        return Vec::new();
    }
    let mut links = Vec::with_capacity(stages.len() + 1);
    links.push((CANVAS_KEY_ORCHESTRATOR.to_owned(), stages[0].id.clone()));
    for pair in stages.windows(2) {
        links.push((pair[0].id.clone(), pair[1].id.clone()));
    }
    if let Some(last) = stages.last() {
        links.push((last.id.clone(), CANVAS_KEY_END.to_owned()));
    }
    links
}

/// Traverses explicit `forward_links` starting from `CANVAS_KEY_ORCHESTRATOR`, returning
/// `(ordered_stage_indices, reached_end)` while safely guarding against cycles.
pub(super) fn traverse_linked_stage_indices(
    stages: &[WorkflowStageDraft],
    forward_links: &[(String, String)],
) -> (Vec<usize>, bool) {
    let mut ordered = Vec::new();
    let mut visited = std::collections::HashSet::new();
    let mut cur = CANVAS_KEY_ORCHESTRATOR;
    visited.insert(cur);
    let mut reached_end = false;

    while let Some((_, next)) = forward_links.iter().find(|(s, _)| s == cur) {
        if next == CANVAS_KEY_END {
            reached_end = true;
            break;
        }
        if !visited.insert(next.as_str()) {
            break;
        }
        let Some(idx) = stages.iter().position(|s| s.id == *next) else {
            break;
        };
        ordered.push(idx);
        cur = stages[idx].id.as_str();
    }
    (ordered, reached_end)
}

/// Adds/replaces a directed forward link `(src -> dst)`, keeping at most one outgoing forward
/// wire per source and one incoming forward wire per target.
pub(super) fn set_forward_link(
    forward_links: &mut Vec<(String, String)>,
    src: String,
    dst: String,
) {
    if src == dst {
        return;
    }
    forward_links.retain(|(a, b)| a != &src && b != &dst);
    forward_links.push((src, dst));
}

/// Drops any explicit rework target that would point forward after stages are reordered.
fn sanitize_stage_rework_order(stages: &mut [WorkflowStageDraft]) {
    let stage_ids: Vec<String> = stages.iter().map(|s| s.id.clone()).collect();
    for (i, st) in stages.iter_mut().enumerate() {
        if let Some(target) = st.rework_target_stage_id.as_deref()
            && let Some(pos) = stage_ids.iter().position(|id| id == target)
            && pos > i
        {
            st.rework_target_stage_id = None;
        }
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
                    rework_target_stage_id: None,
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
                    rework_target_stage_id: Some("implement".into()),
                },
                window,
                cx,
            ),
        ];
        let mut node_positions = BTreeMap::new();
        let forward_links = build_default_forward_links(&default_stages);
        super::workflow_canvas::compute_auto_layout_positions(
            &default_stages,
            &forward_links,
            WorkflowLayoutDir::Horizontal,
            &mut node_positions,
        );
        let canvas_focus = cx.focus_handle();
        self.extensions.error = None;
        self.extensions.workflow_studio = Some(WorkflowFormState {
            original_id: None,
            target_scope: scope,
            file_path: None,
            orchestrator_role_id: BUILTIN_ROLE_COORDINATOR.to_owned(),
            loop_enabled: true,
            next_round_entry_stage_id: None,
            stages: default_stages,
            selection: WorkflowSelection::Orchestrator,
            layout_dir: WorkflowLayoutDir::Horizontal,
            node_positions,
            forward_links,
            zoom: 1.0,
            pan_offset: (40.0, 40.0),
            interaction: None,
            viewport_bounds: Rc::new(Cell::new((0.0, 0.0, 960.0, 560.0))),
            canvas_focus,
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
        let stages: Vec<WorkflowStageDraft> = wf
            .meta
            .stages
            .iter()
            .cloned()
            .map(|st| new_stage_draft(st, window, cx))
            .collect();
        let mut node_positions = BTreeMap::new();
        let forward_links = build_default_forward_links(&stages);
        super::workflow_canvas::compute_auto_layout_positions(
            &stages,
            &forward_links,
            WorkflowLayoutDir::Horizontal,
            &mut node_positions,
        );
        for (k, [x, y]) in &wf.meta.canvas_positions {
            if node_positions.contains_key(k) {
                node_positions.insert(k.clone(), (*x as f32, *y as f32));
            }
        }
        let canvas_focus = cx.focus_handle();
        let initial_zoom = match stages.len() {
            0..=2 => 0.90,
            3 => 0.74,
            4 => 0.64,
            _ => 0.54,
        };
        self.extensions.error = None;
        self.extensions.workflow_studio = Some(WorkflowFormState {
            original_id: Some(wf.meta.id.clone()),
            target_scope,
            file_path: (wf.scope == target_scope).then(|| wf.file_path.clone()),
            orchestrator_role_id: wf.meta.orchestrator_role_id.clone(),
            loop_enabled: wf.meta.loop_enabled,
            next_round_entry_stage_id: wf.meta.next_round_entry_stage_id.clone(),
            stages,
            selection: WorkflowSelection::Orchestrator,
            layout_dir: WorkflowLayoutDir::Horizontal,
            node_positions,
            forward_links,
            zoom: initial_zoom,
            pan_offset: (28.0, 52.0),
            interaction: None,
            viewport_bounds: Rc::new(Cell::new((0.0, 0.0, 960.0, 560.0))),
            canvas_focus: canvas_focus.clone(),
        });
        window.focus(&canvas_focus, cx);
        cx.notify();
    }

    /// Inserts a new stage either by splitting an existing forward link (`split_link_idx`) or
    /// appending cleanly to the workflow canvas.
    pub(super) fn insert_workflow_stage_on_link(
        &mut self,
        split_link_idx: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let next_num = self
            .extensions
            .workflow_studio
            .as_ref()
            .map(|f| f.stages.len() + 1)
            .unwrap_or(1);
        let draft = new_stage_draft(
            WorkflowStageDef {
                id: format!("stage_{next_num}"),
                title: format!("阶段 {next_num}"),
                role_id: BUILTIN_ROLE_IMPLEMENTER.to_owned(),
                gate_mode: GateMode::AutoAdvance,
                max_reworks: 2,
                default_artifact: format!("{next_num:02}-deliverable.md"),
                rework_target_stage_id: None,
            },
            window,
            cx,
        );
        if let Some(f) = self.extensions.workflow_studio.as_mut() {
            let mut candidate_num = f.stages.len() + 1;
            let mut unique_id = format!("stage_{candidate_num}");
            while f.stages.iter().any(|s| s.id == unique_id) {
                candidate_num += 1;
                unique_id = format!("stage_{candidate_num}");
            }
            let mut draft = draft;
            draft.id = unique_id.clone();

            let (shift_x, shift_y) = match f.layout_dir {
                WorkflowLayoutDir::Horizontal => (304.0_f32, 0.0_f32),
                WorkflowLayoutDir::Vertical => (0.0_f32, 180.0_f32),
            };

            // Choose the link to split: explicit link (from clicking `+`), or the last link into End.
            let link_to_split = split_link_idx
                .filter(|&i| i < f.forward_links.len())
                .or_else(|| {
                    f.forward_links
                        .iter()
                        .position(|(_, dst)| dst == CANVAS_KEY_END)
                });

            if let Some(li) = link_to_split {
                let (src_key, dst_key) = f.forward_links.remove(li);
                let src_pos = f
                    .node_positions
                    .get(&src_key)
                    .copied()
                    .unwrap_or((24.0, 112.0));
                // Shift downstream nodes cleanly along the active axis so nothing overlaps
                let mut cursor = dst_key.as_str();
                let mut visited = std::collections::HashSet::new();
                while visited.insert(cursor.to_owned()) {
                    if let Some(p) = f.node_positions.get_mut(cursor) {
                        p.0 += shift_x;
                        p.1 += shift_y;
                    }
                    if let Some((_, next)) = f.forward_links.iter().find(|(s, _)| s == cursor) {
                        cursor = next.as_str();
                    } else {
                        break;
                    }
                }
                f.node_positions
                    .insert(unique_id.clone(), (src_pos.0 + shift_x, src_pos.1 + shift_y));
                f.forward_links.insert(li, (unique_id.clone(), dst_key));
                f.forward_links.insert(li, (src_key, unique_id));
            } else {
                let max_x = f
                    .node_positions
                    .values()
                    .map(|p| p.0)
                    .fold(24.0_f32, f32::max);
                let base_y = f
                    .node_positions
                    .get(CANVAS_KEY_ORCHESTRATOR)
                    .map(|p| p.1)
                    .unwrap_or(112.0);
                f.node_positions.insert(unique_id, (max_x + 280.0, base_y));
            }
            let new_idx = f.stages.len();
            f.stages.push(draft);
            f.selection = WorkflowSelection::Stage(new_idx);
        }
        cx.notify();
    }

    pub(super) fn move_workflow_stage(&mut self, from: usize, to: usize, cx: &mut Context<Self>) {
        if let Some(f) = self.extensions.workflow_studio.as_mut() {
            if from >= f.stages.len() || to >= f.stages.len() || from == to {
                return;
            }
            let from_id = f.stages[from].id.clone();
            let to_id = f.stages[to].id.clone();
            let from_pos = f.node_positions.get(&from_id).copied();
            let to_pos = f.node_positions.get(&to_id).copied();
            // Swap the two stage IDs inside forward_links as well so visual execution order follows
            for (a, b) in &mut f.forward_links {
                if *a == from_id {
                    *a = to_id.clone();
                } else if *a == to_id {
                    *a = from_id.clone();
                }
                if *b == from_id {
                    *b = to_id.clone();
                } else if *b == to_id {
                    *b = from_id.clone();
                }
            }
            let item = f.stages.remove(from);
            f.stages.insert(to, item);
            if let (Some(fp), Some(tp)) = (from_pos, to_pos) {
                f.node_positions.insert(from_id, tp);
                f.node_positions.insert(to_id, fp);
            }
            sanitize_stage_rework_order(&mut f.stages);
            f.selection = WorkflowSelection::Stage(to);
            cx.notify();
        }
    }

    /// Duplicates stage `idx` right next to it on the canvas (classic Dify / n8n / Figma action).
    pub(super) fn duplicate_workflow_stage(
        &mut self,
        idx: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((spec, src_pos, next_num)) = self.extensions.workflow_studio.as_ref().and_then(|f| {
            let st = f.stages.get(idx)?;
            let base_title = st.title_input.read(cx).value().trim().to_owned();
            let base_artifact = st.artifact_input.read(cx).value().trim().to_owned();
            let next_num = f.stages.len() + 1;
            let mut candidate = next_num;
            let mut unique_id = format!("stage_{candidate}");
            while f.stages.iter().any(|s| s.id == unique_id) {
                candidate += 1;
                unique_id = format!("stage_{candidate}");
            }
            let pos = f
                .node_positions
                .get(&st.id)
                .copied()
                .unwrap_or((320.0, 112.0));
            Some((
                WorkflowStageDef {
                    id: unique_id,
                    title: if base_title.is_empty() {
                        format!("阶段 {next_num}")
                    } else {
                        format!("{base_title} 副本")
                    },
                    role_id: st.role_id.clone(),
                    gate_mode: st.gate_mode,
                    max_reworks: st.max_reworks,
                    default_artifact: if base_artifact.is_empty() {
                        format!("{next_num:02}-deliverable.md")
                    } else {
                        format!("{next_num:02}-{base_artifact}")
                    },
                    rework_target_stage_id: st.rework_target_stage_id.clone(),
                },
                pos,
                next_num,
            ))
        }) else {
            return;
        };
        let _ = next_num;
        let new_id = spec.id.clone();
        let draft = new_stage_draft(spec, window, cx);
        if let Some(f) = self.extensions.workflow_studio.as_mut() {
            let insert_at = (idx + 1).min(f.stages.len());
            let (ox, oy) = match f.layout_dir {
                WorkflowLayoutDir::Horizontal => (36.0_f32, 132.0_f32),
                WorkflowLayoutDir::Vertical => (264.0_f32, 24.0_f32),
            };
            f.node_positions
                .insert(new_id, (src_pos.0 + ox, src_pos.1 + oy));
            f.stages.insert(insert_at, draft);
            f.selection = WorkflowSelection::Stage(insert_at);
        }
        cx.notify();
    }

    pub(super) fn remove_workflow_stage(&mut self, idx: usize, cx: &mut Context<Self>) {
        if let Some(f) = self.extensions.workflow_studio.as_mut()
            && f.stages.len() > 1
            && idx < f.stages.len()
        {
            let removed = f.stages.remove(idx);
            f.node_positions.remove(&removed.id);
            f.forward_links
                .retain(|(a, b)| a != &removed.id && b != &removed.id);
            for st in &mut f.stages {
                if st.rework_target_stage_id.as_deref() == Some(removed.id.as_str()) {
                    st.rework_target_stage_id = None;
                }
            }
            if f.next_round_entry_stage_id.as_deref() == Some(removed.id.as_str()) {
                f.next_round_entry_stage_id = None;
            }
            f.selection = WorkflowSelection::Stage(idx.min(f.stages.len() - 1));
            cx.notify();
        }
    }

    pub(super) fn submit_workflow_form(&mut self, cx: &mut Context<Self>) {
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
        // Validate explicit graph connectivity from Orchestrator -> Stages -> End
        let (ordered_indices, reached_end) =
            traverse_linked_stage_indices(&form.stages, &form.forward_links);
        if ordered_indices.is_empty() {
            self.extensions.error = Some("请将「编排者」的输出端口连向第 1 个阶段节点".to_owned());
            cx.notify();
            return;
        }
        if !reached_end {
            self.extensions.error =
                Some("流程主链路尚未连接到终点「本轮验收 / 交付完成」".to_owned());
            cx.notify();
            return;
        }
        if ordered_indices.len() < form.stages.len() {
            let unlinked_name = form
                .stages
                .iter()
                .enumerate()
                .find(|(i, _)| !ordered_indices.contains(i))
                .map(|(i, s)| {
                    let t = s.title_input.read(cx).value().trim().to_owned();
                    if t.is_empty() {
                        format!("阶段 {}", i + 1)
                    } else {
                        t
                    }
                })
                .unwrap_or_else(|| "未命名阶段".to_owned());
            self.extensions.error = Some(format!(
                "阶段「{unlinked_name}」尚未接入主链路，请连线接入或删除该节点后再保存"
            ));
            cx.notify();
            return;
        }
        let stages: Vec<WorkflowStageDef> = ordered_indices
            .iter()
            .map(|&i| {
                let st = &form.stages[i];
                WorkflowStageDef {
                    id: st.id.clone(),
                    title: st.title_input.read(cx).value().trim().to_owned(),
                    role_id: st.role_id.clone(),
                    gate_mode: st.gate_mode,
                    max_reworks: st.max_reworks,
                    default_artifact: st.artifact_input.read(cx).value().trim().to_owned(),
                    rework_target_stage_id: st.rework_target_stage_id.clone(),
                }
            })
            .collect();
        let canvas_positions: BTreeMap<String, [i32; 2]> = form
            .node_positions
            .iter()
            .map(|(k, &(x, y))| (k.clone(), [x.round() as i32, y.round() as i32]))
            .collect();
        let meta = WorkflowMeta {
            id: id.clone(),
            name,
            description,
            orchestrator_role_id: form.orchestrator_role_id.clone(),
            stages,
            loop_enabled: form.loop_enabled,
            next_round_entry_stage_id: form.next_round_entry_stage_id.clone(),
            canvas_positions,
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

            let wf_for_row = wf.clone();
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
                    .id(SharedString::from(format!("team-wf-row-{idx}")))
                    .px_4()
                    .py_3p5()
                    .cursor_pointer()
                    .hover(|s| s.bg(c(BG_HOVER)))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_edit_workflow_form(&wf_for_row, wf_for_row.scope, window, cx);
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
                                    .id(SharedString::from(format!("team-wf-actions-{idx}")))
                                    .flex_shrink_0()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation();
                                    })
                                    .on_click(|_, _, cx| cx.stop_propagation())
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
                                .id(SharedString::from(format!("team-wf-confirm-{idx}")))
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
                                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                    cx.stop_propagation();
                                })
                                .on_click(|_, _, cx| cx.stop_propagation())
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
}
