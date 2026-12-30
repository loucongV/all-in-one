//! File-based Workflow Definitions (`<workflows-dir>/<workflow-id>.json`),
//! pairing a designated Orchestrator Role (`orchestrator_role_id`) with an ordered list
//! of stage definitions across Global (`<app_data_dir>/workflows/`) and Project
//! (`<project>/.aio/workflows/`) scopes.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use crate::iteration::{
    GateMode, TEMPLATE_FOCUSED_REVIEW, TEMPLATE_QUICK_DEV_REVIEW, TEMPLATE_STANDARD_DEV,
    builtin_iteration_templates,
};
use crate::roles::{BUILTIN_ROLE_COORDINATOR, RoleScope, sanitize_role_id};

const MAX_WORKFLOW_ID_LEN: usize = 48;
const MAX_STAGES_PER_WORKFLOW: usize = 12;

pub const BUILTIN_WORKFLOW_IDS: [&str; 3] = [
    TEMPLATE_STANDARD_DEV,
    TEMPLATE_QUICK_DEV_REVIEW,
    TEMPLATE_FOCUSED_REVIEW,
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkflowStageDef {
    pub id: String,
    pub title: String,
    pub role_id: String,
    #[serde(default)]
    pub gate_mode: GateMode,
    #[serde(default = "default_stage_max_reworks")]
    pub max_reworks: u8,
    #[serde(default)]
    pub default_artifact: String,
    /// Optional explicit stage ID to route back to when this stage requests changes / is rejected.
    /// `None` uses the automatic default (nearest preceding implementer or previous stage).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rework_target_stage_id: Option<String>,
}

fn default_stage_max_reworks() -> u8 {
    2
}

fn default_loop_enabled() -> bool {
    true
}

/// Persistent JSON schema stored at `<workflows-dir>/<id>.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkflowMeta {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default = "default_orchestrator_role_id")]
    pub orchestrator_role_id: String,
    pub stages: Vec<WorkflowStageDef>,
    /// Whether this workflow models a continuous multi-round business iteration Loop.
    #[serde(default = "default_loop_enabled")]
    pub loop_enabled: bool,
    /// Optional stage ID where Round #2+ re-enters (`None` = re-enter at stage 0 / Orchestrator).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_round_entry_stage_id: Option<String>,
    /// Optional saved 2D world coordinates (`[x, y]`) for visual canvas nodes
    /// (`__orchestrator__`, stage IDs, `__end__`). Empty means auto-layout.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub canvas_positions: BTreeMap<String, [i32; 2]>,
    #[serde(default)]
    pub builtin: bool,
}

fn default_orchestrator_role_id() -> String {
    BUILTIN_ROLE_COORDINATOR.to_owned()
}

/// Fully resolved workflow definition including scope & override metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkflowDefinition {
    pub meta: WorkflowMeta,
    pub scope: RoleScope,
    pub overrides_global: bool,
    pub file_path: PathBuf,
}

pub fn is_builtin_workflow_id(id: &str) -> bool {
    BUILTIN_WORKFLOW_IDS.contains(&id)
}

/// Validates and normalizes a workflow ID (`[a-z0-9][a-z0-9_-]{0,47}`).
pub fn sanitize_workflow_id(raw: &str) -> Result<String> {
    let trimmed = raw.trim().to_ascii_lowercase();
    if trimmed.is_empty() {
        bail!("流程 ID 不能为空");
    }
    if trimmed.len() > MAX_WORKFLOW_ID_LEN {
        bail!("流程 ID 长度不能超过 {MAX_WORKFLOW_ID_LEN} 个字符");
    }
    let bytes = trimmed.as_bytes();
    if !bytes[0].is_ascii_alphanumeric() {
        bail!("流程 ID 必须以小写字母或数字开头");
    }
    if !bytes
        .iter()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-' || *b == b'_')
    {
        bail!("流程 ID 仅允许小写字母、数字、连字符(-)和下划线(_)");
    }
    Ok(trimmed)
}

pub fn builtin_workflow_seed(workflow_id: &str) -> Option<WorkflowMeta> {
    let tpl = builtin_iteration_templates()
        .into_iter()
        .find(|t| t.id == workflow_id)?;
    Some(WorkflowMeta {
        id: tpl.id.to_owned(),
        name: tpl.name.to_owned(),
        description: tpl.description.to_owned(),
        orchestrator_role_id: BUILTIN_ROLE_COORDINATOR.to_owned(),
        stages: tpl
            .stages
            .into_iter()
            .map(|s| WorkflowStageDef {
                id: s.id.to_owned(),
                title: s.title.to_owned(),
                role_id: s.role_id.to_owned(),
                gate_mode: s.gate_mode,
                max_reworks: s.max_reworks,
                default_artifact: s.default_artifact.to_owned(),
                rework_target_stage_id: s.rework_target_stage_id.map(str::to_owned),
            })
            .collect(),
        loop_enabled: true,
        next_round_entry_stage_id: None,
        canvas_positions: BTreeMap::new(),
        builtin: true,
    })
}

fn atomic_write_json(path: &Path, meta: &WorkflowMeta) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("创建流程目录失败: {}", parent.display()))?;
    }
    let content = serde_json::to_string_pretty(meta).context("序列化流程配置失败")?;
    let tmp = path.with_extension(format!("tmp-{}", uuid::Uuid::new_v4().simple()));
    fs::write(&tmp, content).with_context(|| format!("写入临时流程文件失败: {}", tmp.display()))?;
    if let Err(err) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(err).with_context(|| format!("保存流程文件失败: {}", path.display()));
    }
    Ok(())
}

/// Seeds the 3 built-in standard workflows into `<global_workflows_dir>` when missing,
/// never overwriting user edits.
pub fn ensure_builtin_workflows_seeded(global_workflows_dir: &Path) -> Result<()> {
    fs::create_dir_all(global_workflows_dir)
        .with_context(|| format!("创建全局流程目录失败: {}", global_workflows_dir.display()))?;
    for id in BUILTIN_WORKFLOW_IDS {
        let path = global_workflows_dir.join(format!("{id}.json"));
        if path.is_file() {
            continue;
        }
        if let Some(meta) = builtin_workflow_seed(id) {
            atomic_write_json(&path, &meta)?;
        }
    }
    Ok(())
}

fn read_workflow_file(
    path: &Path,
    scope: RoleScope,
    overrides_global: bool,
) -> Option<WorkflowDefinition> {
    let raw = fs::read_to_string(path).ok()?;
    let mut meta: WorkflowMeta = serde_json::from_str(&raw).ok()?;
    if meta.id.trim().is_empty() || meta.stages.is_empty() {
        return None;
    }
    meta.id = sanitize_workflow_id(&meta.id).ok()?;
    if meta.name.trim().is_empty() {
        meta.name = meta.id.clone();
    }
    if meta.orchestrator_role_id.trim().is_empty() {
        meta.orchestrator_role_id = BUILTIN_ROLE_COORDINATOR.to_owned();
    }
    Some(WorkflowDefinition {
        meta,
        scope,
        overrides_global,
        file_path: path.to_path_buf(),
    })
}

fn scan_workflows_dir(
    dir: &Path,
    scope: RoleScope,
    global_ids: &HashSet<String>,
) -> Vec<WorkflowDefinition> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() || path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        let overrides = scope == RoleScope::Project && global_ids.contains(&stem);
        if let Some(def) = read_workflow_file(&path, scope, overrides) {
            out.push(def);
        }
    }
    out
}

fn sort_workflows(list: &mut [WorkflowDefinition]) {
    list.sort_by(|a, b| {
        let rank = |id: &str| {
            BUILTIN_WORKFLOW_IDS
                .iter()
                .position(|b| *b == id)
                .unwrap_or(usize::MAX)
        };
        rank(&a.meta.id)
            .cmp(&rank(&b.meta.id))
            .then_with(|| a.meta.name.cmp(&b.meta.name))
    });
}

/// Lists all effective workflows (Project `.aio/workflows/` overrides Global by ID).
pub fn list_workflows(
    global_workflows_dir: &Path,
    project_workflows_dir: Option<&Path>,
) -> Result<Vec<WorkflowDefinition>> {
    let _ = ensure_builtin_workflows_seeded(global_workflows_dir);
    let mut merged: BTreeMap<String, WorkflowDefinition> = BTreeMap::new();
    let empty = HashSet::new();
    for wf in scan_workflows_dir(global_workflows_dir, RoleScope::Global, &empty) {
        merged.insert(wf.meta.id.clone(), wf);
    }
    if let Some(proj_dir) = project_workflows_dir {
        let global_ids: HashSet<String> = merged.keys().cloned().collect();
        for wf in scan_workflows_dir(proj_dir, RoleScope::Project, &global_ids) {
            merged.insert(wf.meta.id.clone(), wf);
        }
    }
    let mut out: Vec<WorkflowDefinition> = merged.into_values().collect();
    sort_workflows(&mut out);
    Ok(out)
}

/// Lists workflows strictly within a single scope (`Global` or `Project`).
pub fn list_workflows_in_scope(
    global_workflows_dir: &Path,
    project_workflows_dir: Option<&Path>,
    scope: RoleScope,
) -> Result<Vec<WorkflowDefinition>> {
    let _ = ensure_builtin_workflows_seeded(global_workflows_dir);
    let mut out = match scope {
        RoleScope::Global => {
            scan_workflows_dir(global_workflows_dir, RoleScope::Global, &HashSet::new())
        }
        RoleScope::Project => {
            let Some(proj_dir) = project_workflows_dir else {
                return Ok(Vec::new());
            };
            let global_ids: HashSet<String> =
                scan_workflows_dir(global_workflows_dir, RoleScope::Global, &HashSet::new())
                    .into_iter()
                    .map(|w| w.meta.id)
                    .collect();
            scan_workflows_dir(proj_dir, RoleScope::Project, &global_ids)
        }
    };
    sort_workflows(&mut out);
    Ok(out)
}

pub fn load_workflow(
    global_workflows_dir: &Path,
    project_workflows_dir: Option<&Path>,
    workflow_id: &str,
) -> Result<Option<WorkflowDefinition>> {
    let _ = ensure_builtin_workflows_seeded(global_workflows_dir);
    let id = sanitize_workflow_id(workflow_id)?;
    let global_path = global_workflows_dir.join(format!("{id}.json"));
    let has_global = global_path.is_file();
    if let Some(proj_dir) = project_workflows_dir {
        let proj_path = proj_dir.join(format!("{id}.json"));
        if proj_path.is_file()
            && let Some(def) = read_workflow_file(&proj_path, RoleScope::Project, has_global)
        {
            return Ok(Some(def));
        }
    }
    if has_global
        && let Some(def) = read_workflow_file(&global_path, RoleScope::Global, false)
    {
        return Ok(Some(def));
    }
    Ok(None)
}

/// Validates and persists a workflow definition to `<target_workflows_dir>/<id>.json`.
pub fn save_workflow(
    target_workflows_dir: &Path,
    scope: RoleScope,
    mut meta: WorkflowMeta,
    global_workflows_dir: &Path,
) -> Result<WorkflowDefinition> {
    meta.id = sanitize_workflow_id(&meta.id)?;
    meta.name = meta.name.trim().to_owned();
    if meta.name.is_empty() {
        bail!("流程名称不能为空");
    }
    meta.orchestrator_role_id = sanitize_role_id(&meta.orchestrator_role_id)
        .context("编排者角色 ID 无效")?;
    if meta.stages.is_empty() {
        bail!("流程至少需要包含 1 个阶段");
    }
    if meta.stages.len() > MAX_STAGES_PER_WORKFLOW {
        bail!("单个流程最多支持 {MAX_STAGES_PER_WORKFLOW} 个阶段");
    }
    let mut seen_stage_ids = HashSet::new();
    for (idx, st) in meta.stages.iter_mut().enumerate() {
        st.title = st.title.trim().to_owned();
        if st.title.is_empty() {
            bail!("第 {} 个阶段名称不能为空", idx + 1);
        }
        st.role_id = sanitize_role_id(&st.role_id)
            .with_context(|| format!("第 {} 个阶段的执行角色 ID 无效", idx + 1))?;
        let raw_id = if st.id.trim().is_empty() {
            format!("stage_{}", idx + 1)
        } else {
            st.id.clone()
        };
        let mut clean_id = sanitize_workflow_id(&raw_id)
            .unwrap_or_else(|_| format!("stage_{}", idx + 1));
        while !seen_stage_ids.insert(clean_id.clone()) {
            clean_id = format!("{clean_id}_{}", idx + 1);
        }
        st.id = clean_id;
        st.max_reworks = st.max_reworks.min(10);
        if st.default_artifact.trim().is_empty() {
            st.default_artifact = format!("{:02}-{}.md", idx + 1, st.id);
        }
    }
    let stage_ids: Vec<String> = meta.stages.iter().map(|s| s.id.clone()).collect();
    for (idx, st) in meta.stages.iter_mut().enumerate() {
        if let Some(target) = st.rework_target_stage_id.as_deref() {
            let trimmed = target.trim();
            if trimmed.is_empty() {
                st.rework_target_stage_id = None;
            } else {
                let Some(pos) = stage_ids.iter().position(|id| id == trimmed) else {
                    bail!("第 {} 个阶段的打回目标 `{trimmed}` 不存在", idx + 1);
                };
                if pos > idx {
                    bail!("第 {} 个阶段的打回目标不能指向后续阶段 `{trimmed}`", idx + 1);
                }
                st.rework_target_stage_id = Some(trimmed.to_owned());
            }
        }
    }
    if let Some(entry) = meta.next_round_entry_stage_id.as_deref() {
        let trimmed = entry.trim();
        if trimmed.is_empty() || !stage_ids.iter().any(|id| id == trimmed) {
            meta.next_round_entry_stage_id = None;
        } else {
            meta.next_round_entry_stage_id = Some(trimmed.to_owned());
        }
    }
    meta.canvas_positions.retain(|key, _| {
        key == "__orchestrator__" || key == "__end__" || stage_ids.iter().any(|id| id == key)
    });
    meta.builtin = is_builtin_workflow_id(&meta.id);

    let file_path = target_workflows_dir.join(format!("{}.json", meta.id));
    atomic_write_json(&file_path, &meta)?;
    let overrides_global = scope == RoleScope::Project
        && global_workflows_dir
            .join(format!("{}.json", meta.id))
            .is_file();
    Ok(WorkflowDefinition {
        meta,
        scope,
        overrides_global,
        file_path,
    })
}

pub fn delete_workflow(
    target_workflows_dir: &Path,
    scope: RoleScope,
    workflow_id: &str,
) -> Result<()> {
    let id = sanitize_workflow_id(workflow_id)?;
    if scope == RoleScope::Global && is_builtin_workflow_id(&id) {
        bail!("内置流程 `{id}` 不可删除（可编辑定制或恢复默认）");
    }
    let path = target_workflows_dir.join(format!("{id}.json"));
    if path.is_file() {
        fs::remove_file(&path)
            .with_context(|| format!("删除流程文件失败: {}", path.display()))?;
    }
    Ok(())
}

pub fn reset_builtin_workflow(
    global_workflows_dir: &Path,
    workflow_id: &str,
) -> Result<WorkflowDefinition> {
    let id = sanitize_workflow_id(workflow_id)?;
    let meta = builtin_workflow_seed(&id)
        .ok_or_else(|| anyhow::anyhow!("`{id}` 不是内置标准流程"))?;
    let path = global_workflows_dir.join(format!("{id}.json"));
    atomic_write_json(&path, &meta)?;
    Ok(WorkflowDefinition {
        meta,
        scope: RoleScope::Global,
        overrides_global: false,
        file_path: path,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(prefix: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("{prefix}-{}", uuid::Uuid::new_v4().simple()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn seeds_builtins_supports_project_override_and_custom_orchestrator() {
        let global = temp_dir("aio-wf-global");
        let project = temp_dir("aio-wf-proj");

        let list = list_workflows(&global, Some(&project)).unwrap();
        assert_eq!(list.len(), 3);
        assert_eq!(list[0].meta.id, TEMPLATE_STANDARD_DEV);

        // Save a project override with a custom orchestrator role.
        let mut custom = list[1].meta.clone();
        custom.name = "项目快速迭代".into();
        custom.orchestrator_role_id = "analyst".into();
        let saved = save_workflow(&project, RoleScope::Project, custom, &global).unwrap();
        assert!(saved.overrides_global);

        let loaded = load_workflow(&global, Some(&project), TEMPLATE_QUICK_DEV_REVIEW)
            .unwrap()
            .unwrap();
        assert_eq!(loaded.meta.name, "项目快速迭代");
        assert_eq!(loaded.meta.orchestrator_role_id, "analyst");
        assert_eq!(loaded.scope, RoleScope::Project);

        // Built-in global cannot be deleted; project override can.
        assert!(delete_workflow(&global, RoleScope::Global, TEMPLATE_STANDARD_DEV).is_err());
        delete_workflow(&project, RoleScope::Project, TEMPLATE_QUICK_DEV_REVIEW).unwrap();
        let fallback = load_workflow(&global, Some(&project), TEMPLATE_QUICK_DEV_REVIEW)
            .unwrap()
            .unwrap();
        assert_eq!(fallback.scope, RoleScope::Global);

        let _ = fs::remove_dir_all(&global);
        let _ = fs::remove_dir_all(&project);
    }
}
