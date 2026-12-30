//! Role management, per-session role binding/injection, role memory operations,
//! and session-level iteration orchestration (`WorkbenchService` extension).

use std::path::PathBuf;
use std::sync::Arc;

use aio_agent::{AgentKind, ConfigKey};
use anyhow::{Context, Result, anyhow, bail};

use super::{PromptDelivery, PromptRequest, WorkbenchService};
use crate::iteration::{
    GateMode, IterationState, IterationStatus, StageAdvanceOutcome, StageVerdict,
    build_iteration_orchestrator_context, read_iteration_artifact, sanitize_artifact_name,
    write_iteration_artifact,
};
use crate::models::{SessionRecord, SessionStatus, TimelineItem, WorkbenchEvent};
use crate::remote::is_internal_project_id;
use crate::workflows::{
    WorkflowDefinition, WorkflowMeta, delete_workflow, ensure_builtin_workflows_seeded,
    list_workflows, list_workflows_in_scope, load_workflow, reset_builtin_workflow,
    sanitize_workflow_id, save_workflow,
};
use crate::roles::{
    BUILTIN_ROLE_COORDINATOR, RoleDefinition, RoleImportReport, RoleMeta, RoleScope,
    build_role_prompt_block, delete_role, delete_role_topic_memory, ensure_builtin_roles_seeded,
    forget_role_memory, import_claude_agents, import_orca_bots, list_roles, list_roles_in_scope,
    load_role, read_role_memory, reset_builtin_role, resolve_role_mode_for_agent,
    role_injection_fingerprint, sanitize_role_id, save_role, save_role_memory,
    write_role_topic_memory,
};

#[derive(Debug, Clone)]
pub struct SetSessionRoleOutcome {
    pub role_id: Option<String>,
    pub role_name: Option<String>,
    pub switched_agent: Option<AgentKind>,
    pub applied_model: Option<String>,
    pub applied_thought: Option<String>,
    pub applied_mode: Option<String>,
}

impl WorkbenchService {
    pub fn global_roles_dir(&self) -> PathBuf {
        self.app_data_root.join("roles")
    }

    pub fn global_workflows_dir(&self) -> PathBuf {
        self.app_data_root.join("workflows")
    }

    pub fn iterations_root_dir(&self) -> PathBuf {
        self.app_data_root.join("iterations")
    }

    pub fn project_roles_dir(&self, project_id: &str) -> Option<PathBuf> {
        if is_internal_project_id(project_id) {
            return None;
        }
        let proj = self.get_project(project_id)?;
        let host_root = proj.env.to_host_path(&proj.root_path);
        Some(host_root.join(".aio").join("roles"))
    }

    pub fn project_workflows_dir(&self, project_id: &str) -> Option<PathBuf> {
        if is_internal_project_id(project_id) {
            return None;
        }
        let proj = self.get_project(project_id)?;
        let host_root = proj.env.to_host_path(&proj.root_path);
        Some(host_root.join(".aio").join("workflows"))
    }

    pub fn invalidate_workflows_cache(&self) {
        if let Ok(mut cache) = self.workflows_cache.write() {
            cache.clear();
        }
    }

    pub fn list_workflows_for_project(&self, project_id: Option<&str>) -> Vec<WorkflowDefinition> {
        let key = project_id.map(str::to_owned);
        if let Ok(cache) = self.workflows_cache.read()
            && let Some(hit) = cache.get(&key)
        {
            return hit.clone();
        }
        let global = self.global_workflows_dir();
        let proj_dir = project_id.and_then(|pid| self.project_workflows_dir(pid));
        let loaded = list_workflows(&global, proj_dir.as_deref()).unwrap_or_default();
        if let Ok(mut cache) = self.workflows_cache.write() {
            cache.insert(key, loaded.clone());
        }
        loaded
    }

    pub fn list_workflows_by_scope(
        &self,
        project_id: Option<&str>,
        scope: RoleScope,
    ) -> Vec<WorkflowDefinition> {
        let global = self.global_workflows_dir();
        let proj_dir = project_id.and_then(|pid| self.project_workflows_dir(pid));
        list_workflows_in_scope(&global, proj_dir.as_deref(), scope).unwrap_or_default()
    }

    pub fn resolve_workflow_for_project(
        &self,
        project_id: Option<&str>,
        workflow_id: &str,
    ) -> Option<WorkflowDefinition> {
        let global = self.global_workflows_dir();
        let proj_dir = project_id.and_then(|pid| self.project_workflows_dir(pid));
        load_workflow(&global, proj_dir.as_deref(), workflow_id)
            .ok()
            .flatten()
    }

    pub fn save_workflow_definition(
        &self,
        project_id: Option<&str>,
        scope: RoleScope,
        meta: WorkflowMeta,
    ) -> Result<WorkflowDefinition> {
        let global = self.global_workflows_dir();
        let _ = ensure_builtin_workflows_seeded(&global);
        let target_dir = match scope {
            RoleScope::Global => global.clone(),
            RoleScope::Project => project_id
                .and_then(|pid| self.project_workflows_dir(pid))
                .ok_or_else(|| anyhow!("请先选择一个代码项目以保存项目级流程"))?,
        };
        let saved = save_workflow(&target_dir, scope, meta, &global)?;
        self.invalidate_workflows_cache();
        let _ = self.events_tx.send(WorkbenchEvent::ProjectsChanged);
        Ok(saved)
    }

    pub fn delete_workflow_definition(
        &self,
        project_id: Option<&str>,
        scope: RoleScope,
        workflow_id: &str,
    ) -> Result<()> {
        let global = self.global_workflows_dir();
        let target_dir = match scope {
            RoleScope::Global => global,
            RoleScope::Project => project_id
                .and_then(|pid| self.project_workflows_dir(pid))
                .ok_or_else(|| anyhow!("未找到当前项目流程目录"))?,
        };
        delete_workflow(&target_dir, scope, workflow_id)?;
        self.invalidate_workflows_cache();
        let _ = self.events_tx.send(WorkbenchEvent::ProjectsChanged);
        Ok(())
    }

    pub fn reset_builtin_workflow_definition(
        &self,
        workflow_id: &str,
    ) -> Result<WorkflowDefinition> {
        let global = self.global_workflows_dir();
        let restored = reset_builtin_workflow(&global, workflow_id)?;
        self.invalidate_workflows_cache();
        let _ = self.events_tx.send(WorkbenchEvent::ProjectsChanged);
        Ok(restored)
    }

    /// Binds or clears a project's default workflow template (`None` = lightweight session).
    pub fn set_project_default_workflow(
        &self,
        project_id: &str,
        workflow_id: Option<String>,
    ) -> Result<()> {
        let normalized = match workflow_id {
            Some(raw) if !raw.trim().is_empty() => {
                let id = sanitize_workflow_id(&raw)?;
                if self
                    .resolve_workflow_for_project(Some(project_id), &id)
                    .is_none()
                {
                    bail!("未找到流程 `{id}`");
                }
                Some(id)
            }
            _ => None,
        };
        self.repo
            .update_project_default_workflow(project_id, normalized.as_deref())?;
        {
            let mut projects = self.projects.write().unwrap();
            if let Some(p) = projects.iter_mut().find(|p| p.id == project_id) {
                p.default_workflow_id = normalized;
            }
        }
        let _ = self.events_tx.send(WorkbenchEvent::ProjectsChanged);
        Ok(())
    }

    pub fn invalidate_roles_cache(&self) {
        if let Ok(mut cache) = self.roles_cache.write() {
            cache.clear();
        }
    }

    pub fn list_roles_for_project(&self, project_id: Option<&str>) -> Vec<RoleDefinition> {
        let key = project_id.map(str::to_owned);
        if let Ok(cache) = self.roles_cache.read()
            && let Some(hit) = cache.get(&key)
        {
            return hit.clone();
        }
        let global = self.global_roles_dir();
        let proj_dir = project_id.and_then(|pid| self.project_roles_dir(pid));
        let loaded = list_roles(&global, proj_dir.as_deref()).unwrap_or_default();
        if let Ok(mut cache) = self.roles_cache.write() {
            cache.insert(key, loaded.clone());
        }
        loaded
    }

    pub fn list_roles_by_scope(
        &self,
        project_id: Option<&str>,
        scope: RoleScope,
    ) -> Vec<RoleDefinition> {
        let global = self.global_roles_dir();
        let proj_dir = project_id.and_then(|pid| self.project_roles_dir(pid));
        list_roles_in_scope(&global, proj_dir.as_deref(), scope).unwrap_or_default()
    }

    pub fn resolve_role_for_project(
        &self,
        project_id: Option<&str>,
        role_id: &str,
    ) -> Option<RoleDefinition> {
        let global = self.global_roles_dir();
        let proj_dir = project_id.and_then(|pid| self.project_roles_dir(pid));
        load_role(&global, proj_dir.as_deref(), role_id).ok().flatten()
    }

    pub fn save_role_definition(
        &self,
        project_id: Option<&str>,
        scope: RoleScope,
        meta: RoleMeta,
        soul: &str,
        memory: Option<&str>,
    ) -> Result<RoleDefinition> {
        let global = self.global_roles_dir();
        let _ = ensure_builtin_roles_seeded(&global);
        let target_dir = match scope {
            RoleScope::Global => global.clone(),
            RoleScope::Project => project_id
                .and_then(|pid| self.project_roles_dir(pid))
                .ok_or_else(|| anyhow!("请先选择一个代码项目以保存项目级角色"))?,
        };
        let saved = save_role(&target_dir, scope, meta, soul, memory, &global)?;
        self.invalidate_roles_cache();
        self.invalidate_role_injection_for_role(&saved.meta.id);
        let _ = self.events_tx.send(WorkbenchEvent::SessionsChanged);
        Ok(saved)
    }

    pub fn delete_role_definition(
        &self,
        project_id: Option<&str>,
        scope: RoleScope,
        role_id: &str,
    ) -> Result<()> {
        let global = self.global_roles_dir();
        let target_dir = match scope {
            RoleScope::Global => global,
            RoleScope::Project => project_id
                .and_then(|pid| self.project_roles_dir(pid))
                .ok_or_else(|| anyhow!("未找到当前项目角色目录"))?,
        };
        delete_role(&target_dir, scope, role_id)?;
        self.invalidate_roles_cache();
        self.invalidate_role_injection_for_role(role_id);
        let _ = self.events_tx.send(WorkbenchEvent::SessionsChanged);
        Ok(())
    }

    pub fn reset_builtin_role_definition(&self, role_id: &str) -> Result<RoleDefinition> {
        let global = self.global_roles_dir();
        let restored = reset_builtin_role(&global, role_id)?;
        self.invalidate_roles_cache();
        self.invalidate_role_injection_for_role(role_id);
        let _ = self.events_tx.send(WorkbenchEvent::SessionsChanged);
        Ok(restored)
    }

    fn role_dir_for_scope(
        &self,
        project_id: Option<&str>,
        scope: RoleScope,
        role_id: &str,
    ) -> Result<PathBuf> {
        let id = sanitize_role_id(role_id)?;
        let base = match scope {
            RoleScope::Global => self.global_roles_dir(),
            RoleScope::Project => project_id
                .and_then(|pid| self.project_roles_dir(pid))
                .ok_or_else(|| anyhow!("未找到当前项目角色目录"))?,
        };
        Ok(base.join(id))
    }

    pub fn read_role_topic_for_scope(
        &self,
        project_id: Option<&str>,
        scope: RoleScope,
        role_id: &str,
        topic: &str,
    ) -> Result<String> {
        let dir = self.role_dir_for_scope(project_id, scope, role_id)?;
        read_role_memory(&dir, Some(topic))
    }

    pub fn save_role_topic_for_scope(
        &self,
        project_id: Option<&str>,
        scope: RoleScope,
        role_id: &str,
        topic: &str,
        body: &str,
    ) -> Result<PathBuf> {
        let dir = self.role_dir_for_scope(project_id, scope, role_id)?;
        let path = write_role_topic_memory(&dir, topic, body)?;
        self.invalidate_roles_cache();
        self.invalidate_role_injection_for_role(role_id);
        Ok(path)
    }

    pub fn delete_role_topic_for_scope(
        &self,
        project_id: Option<&str>,
        scope: RoleScope,
        role_id: &str,
        topic: &str,
    ) -> Result<bool> {
        let dir = self.role_dir_for_scope(project_id, scope, role_id)?;
        let removed = delete_role_topic_memory(&dir, topic)?;
        self.invalidate_roles_cache();
        self.invalidate_role_injection_for_role(role_id);
        Ok(removed)
    }

    pub fn import_claude_agents_for_scope(
        &self,
        project_id: Option<&str>,
        scope: RoleScope,
    ) -> Result<RoleImportReport> {
        let global = self.global_roles_dir();
        let (src_dir, target_dir) = match scope {
            RoleScope::Global => {
                let home = dirs::home_dir().ok_or_else(|| anyhow!("无法定位用户主目录"))?;
                (home.join(".claude").join("agents"), global.clone())
            }
            RoleScope::Project => {
                let pid = project_id.ok_or_else(|| anyhow!("请先选择一个代码项目"))?;
                let proj = self
                    .get_project(pid)
                    .ok_or_else(|| anyhow!("项目不存在"))?;
                let host_root = proj.env.to_host_path(&proj.root_path);
                (
                    host_root.join(".claude").join("agents"),
                    host_root.join(".aio").join("roles"),
                )
            }
        };
        let report = import_claude_agents(&src_dir, &target_dir, &global, scope)?;
        self.invalidate_roles_cache();
        let _ = self.events_tx.send(WorkbenchEvent::SessionsChanged);
        Ok(report)
    }

    pub fn import_orca_bots_for_scope(
        &self,
        project_id: Option<&str>,
        scope: RoleScope,
    ) -> Result<RoleImportReport> {
        let home = dirs::home_dir().ok_or_else(|| anyhow!("无法定位用户主目录"))?;
        let orca_dir = home.join(".orca").join("bots");
        let global = self.global_roles_dir();
        let target_dir = match scope {
            RoleScope::Global => global.clone(),
            RoleScope::Project => project_id
                .and_then(|pid| self.project_roles_dir(pid))
                .ok_or_else(|| anyhow!("请先选择一个代码项目"))?,
        };
        let report = import_orca_bots(&orca_dir, &target_dir, &global, scope)?;
        self.invalidate_roles_cache();
        let _ = self.events_tx.send(WorkbenchEvent::SessionsChanged);
        Ok(report)
    }

    pub(crate) fn invalidate_role_injection_for_session(&self, session_id: &str) {
        if let Ok(mut map) = self.role_injected_sig.write() {
            map.remove(session_id);
        }
    }

    fn invalidate_role_injection_for_role(&self, role_id: &str) {
        let affected: Vec<String> = self
            .sessions
            .read()
            .unwrap()
            .values()
            .filter(|s| s.record.role_id.as_deref() == Some(role_id))
            .map(|s| s.record.id.clone())
            .collect();
        if let Ok(mut map) = self.role_injected_sig.write() {
            for sid in affected {
                map.remove(&sid);
            }
        }
    }

    /// Binds or clears a role on `session_id`, recording a `RoleSwitched` divider and
    /// automatically applying the role's configured Agent, model, thought level, and
    /// permission mode when specified.
    pub fn set_session_role(
        self: &Arc<Self>,
        session_id: &str,
        role_id: Option<String>,
    ) -> Result<SetSessionRoleOutcome> {
        let normalized_id = match role_id {
            Some(raw) if !raw.trim().is_empty() => Some(sanitize_role_id(&raw)?),
            _ => None,
        };
        let snap = self
            .session_snapshot(session_id)
            .ok_or_else(|| anyhow!("会话不存在: {session_id}"))?;
        let old_role_id = snap.record.role_id.clone();
        let old_role_name = old_role_id
            .as_deref()
            .and_then(|id| self.resolve_role_for_project(Some(&snap.record.project_id), id))
            .map(|r| r.meta.name);

        let new_role = match normalized_id.as_deref() {
            Some(id) => Some(
                self.resolve_role_for_project(Some(&snap.record.project_id), id)
                    .ok_or_else(|| anyhow!("未找到角色 `{id}`"))?,
            ),
            None => None,
        };
        let new_role_name = new_role.as_ref().map(|r| r.meta.name.clone());

        let role_changed = old_role_id != normalized_id;
        let has_history = !snap.timeline.is_empty();
        self.mutate_session(session_id, |s| {
            s.record.role_id = normalized_id.clone();
            if role_changed && has_history {
                s.push_timeline(TimelineItem::RoleSwitched {
                    from_role_id: old_role_id.clone(),
                    from_role_name: old_role_name.clone(),
                    to_role_id: normalized_id.clone(),
                    to_role_name: new_role_name.clone(),
                });
            }
        });
        self.invalidate_role_injection_for_session(session_id);
        self.persist_session_record(session_id);

        let mut outcome = SetSessionRoleOutcome {
            role_id: normalized_id,
            role_name: new_role_name,
            switched_agent: None,
            applied_model: None,
            applied_thought: None,
            applied_mode: None,
        };

        if let Some(role) = new_role {
            let mut effective_agent = snap.record.agent_kind;
            let is_busy = matches!(
                snap.record.status,
                SessionStatus::Running | SessionStatus::Connecting | SessionStatus::WaitingPermission
            );
            if let Some(target_agent) = role.meta.agent
                && target_agent != effective_agent
                && !is_busy
                && self.require_enabled(target_agent).is_ok()
                && self.switch_session_agent(session_id, target_agent).is_ok()
            {
                effective_agent = target_agent;
                outcome.switched_agent = Some(target_agent);
            }

            let available_modes = {
                let live_modes = self
                    .session_snapshot(session_id)
                    .map(|s| s.config.available_modes)
                    .unwrap_or_default();
                if live_modes.is_empty() {
                    self.provider(effective_agent).options().available_modes
                } else {
                    live_modes
                }
            };

            if let Some(model) = role.meta.model.clone() {
                self.mutate_session(session_id, |s| {
                    s.record.model_id = Some(model.clone());
                    s.config.model = Some(model.clone());
                });
                self.spawn_set_config_option(
                    session_id.to_owned(),
                    ConfigKey::Model,
                    model.clone(),
                );
                outcome.applied_model = Some(model);
            }
            if let Some(thought) = role.meta.thought_level.clone() {
                self.mutate_session(session_id, |s| {
                    s.record.thought_level = Some(thought.clone());
                    s.config.thought_level = Some(thought.clone());
                });
                self.spawn_set_config_option(
                    session_id.to_owned(),
                    ConfigKey::ThoughtLevel,
                    thought.clone(),
                );
                outcome.applied_thought = Some(thought);
            }
            if let Some(mode_hint) = role.meta.mode.as_deref()
                && let Some(resolved_mode) =
                    resolve_role_mode_for_agent(mode_hint, &available_modes)
            {
                self.mutate_session(session_id, |s| {
                    s.record.mode_id = Some(resolved_mode.clone());
                    s.config.mode = Some(resolved_mode.clone());
                });
                self.spawn_set_config_option(
                    session_id.to_owned(),
                    ConfigKey::Mode,
                    resolved_mode.clone(),
                );
                outcome.applied_mode = Some(resolved_mode);
            }
            self.persist_session_record(session_id);
        }

        let _ = self.events_tx.send(WorkbenchEvent::SessionsChanged);
        Ok(outcome)
    }

    /// Resolves the target role directory for MCP `aio_role_memory_*` calls from a session.
    fn resolve_session_role_memory_dir(
        &self,
        session_id: &str,
        requested_scope: Option<&str>,
    ) -> Result<(String, PathBuf)> {
        let snap = self
            .session_snapshot(session_id)
            .ok_or_else(|| anyhow!("会话不存在: {session_id}"))?;
        let role_id = snap
            .record
            .role_id
            .clone()
            .ok_or_else(|| anyhow!("当前会话未绑定角色，无法读写角色记忆（MEMORY.md）"))?;
        let global_dir = self.global_roles_dir().join(&role_id);
        let proj_dir = self
            .project_roles_dir(&snap.record.project_id)
            .map(|d| d.join(&role_id));

        let scope = requested_scope.unwrap_or("auto").trim().to_ascii_lowercase();
        let target = match scope.as_str() {
            "global" => global_dir,
            "project" => proj_dir.ok_or_else(|| anyhow!("当前会话无可用项目级角色目录"))?,
            "auto" | "" => {
                if let Some(pd) = proj_dir
                    && pd.is_dir()
                {
                    pd
                } else {
                    global_dir
                }
            }
            other => bail!("无效的 scope 参数 `{other}`，仅支持 auto / project / global"),
        };
        Ok((role_id, target))
    }

    pub fn read_role_memory_for_session(
        &self,
        session_id: &str,
        scope: Option<&str>,
        topic: Option<&str>,
    ) -> Result<(String, String)> {
        let (role_id, dir) = self.resolve_session_role_memory_dir(session_id, scope)?;
        let content = read_role_memory(&dir, topic)?;
        Ok((role_id, content))
    }

    pub fn save_role_memory_for_session(
        &self,
        session_id: &str,
        scope: Option<&str>,
        fact: &str,
        topic: Option<&str>,
        topic_body: Option<&str>,
    ) -> Result<(String, String)> {
        let effective_scope = scope.unwrap_or("project");
        let (role_id, dir) = match self.resolve_session_role_memory_dir(session_id, Some(effective_scope)) {
            Ok(pair) => pair,
            Err(_) if scope.is_none() => {
                self.resolve_session_role_memory_dir(session_id, Some("global"))?
            }
            Err(err) => return Err(err),
        };
        let bullet = save_role_memory(&dir, fact, topic, topic_body)?;
        self.invalidate_roles_cache();
        self.invalidate_role_injection_for_role(&role_id);
        Ok((role_id, bullet))
    }

    pub fn forget_role_memory_for_session(
        &self,
        session_id: &str,
        scope: Option<&str>,
        query: &str,
        topic: Option<&str>,
    ) -> Result<(String, usize, bool)> {
        let (role_id, dir) = self.resolve_session_role_memory_dir(session_id, scope)?;
        let (removed, removed_topic) = forget_role_memory(&dir, query, topic)?;
        self.invalidate_roles_cache();
        self.invalidate_role_injection_for_role(&role_id);
        Ok((role_id, removed, removed_topic))
    }

    /// Synthesizes hidden `<role_profile>` and `<iteration_orchestration>` wire prefix blocks
    /// for `send_prompt_internal`, re-injecting role profile only when unbound/changed/compacted.
    pub(crate) fn build_role_and_iteration_prefixes(&self, session_id: &str) -> Vec<String> {
        let mut blocks = Vec::new();
        let Some(snap) = self.session_snapshot(session_id) else {
            return blocks;
        };

        if let Some(role_id) = snap.record.role_id.as_deref()
            && let Some(role) =
                self.resolve_role_for_project(Some(&snap.record.project_id), role_id)
        {
            // If resolved role is Global, also check whether a project-local memory-only overlay exists.
            let extra_proj_mem = if role.scope == RoleScope::Global {
                self.project_roles_dir(&snap.record.project_id)
                    .and_then(|pd| read_role_memory(&pd.join(&role.meta.id), None).ok())
                    .filter(|m| !m.trim().is_empty())
            } else {
                None
            };
            let sig = role_injection_fingerprint(
                &role,
                snap.record.agent_kind,
                extra_proj_mem.as_deref(),
            );
            let already_injected = self
                .role_injected_sig
                .read()
                .ok()
                .and_then(|m| m.get(session_id).cloned())
                .as_deref()
                == Some(sig.as_str());
            if !already_injected {
                blocks.push(build_role_prompt_block(&role, extra_proj_mem.as_deref()));
                if let Ok(mut map) = self.role_injected_sig.write() {
                    map.insert(session_id.to_owned(), sig);
                }
            }
        }

        if let Some(iter) = self.get_iteration(session_id)
            && iter.status != IterationStatus::Completed
        {
            blocks.push(build_iteration_orchestrator_context(&iter));
        }

        blocks
    }

    // -------------------------------------------------------------------------
    // Session-level Iteration Orchestration (Milestone 2)
    // -------------------------------------------------------------------------

    pub fn get_iteration(&self, session_id: &str) -> Option<IterationState> {
        self.iterations.read().unwrap().get(session_id).cloned()
    }

    pub fn list_iteration_sub_sessions(&self, parent_session_id: &str) -> Vec<SessionRecord> {
        let mut out: Vec<SessionRecord> = self
            .sessions
            .read()
            .unwrap()
            .values()
            .filter(|s| {
                s.record.parent_iteration_session_id.as_deref() == Some(parent_session_id)
                    && !s.record.archived
            })
            .map(|s| s.record.clone())
            .collect();
        out.sort_by(|a, b| a.created_at.cmp(&b.created_at));
        out
    }

    /// Upgrades a regular lightweight session into an orchestrated iteration ("会话 = 迭代").
    /// Zero-intrusion: stores deliverables under `<app_data_dir>/iterations/<session_id>/`.
    pub fn enable_iteration(
        self: &Arc<Self>,
        session_id: &str,
        template_id: &str,
        goal: String,
    ) -> Result<IterationState> {
        let snap = self
            .session_snapshot(session_id)
            .ok_or_else(|| anyhow!("会话不存在: {session_id}"))?;
        if snap.record.parent_iteration_session_id.is_some() {
            bail!("子角色会话不能再嵌套开启迭代编排，请在主迭代会话操作");
        }
        let artifacts_dir = self.iterations_root_dir().join(session_id);
        std::fs::create_dir_all(&artifacts_dir)
            .with_context(|| format!("创建迭代产物目录失败: {}", artifacts_dir.display()))?;
        let effective_goal = if goal.trim().is_empty() {
            snap.record.title.clone()
        } else {
            goal
        };
        let resolved_wf =
            self.resolve_workflow_for_project(Some(&snap.record.project_id), template_id);
        let (iter, orchestrator_role_id) = match resolved_wf {
            Some(wf) => (
                IterationState::new_from_workflow(
                    session_id,
                    &wf.meta,
                    effective_goal,
                    &artifacts_dir,
                )?,
                wf.meta.orchestrator_role_id,
            ),
            None => (
                IterationState::new_from_template(
                    session_id,
                    template_id,
                    effective_goal,
                    &artifacts_dir,
                )?,
                BUILTIN_ROLE_COORDINATOR.to_owned(),
            ),
        };
        self.repo.upsert_iteration(&iter)?;
        self.iterations
            .write()
            .unwrap()
            .insert(session_id.to_owned(), iter.clone());

        if snap.record.role_id.is_none() {
            let _ = self.set_session_role(session_id, Some(orchestrator_role_id));
        }
        let _ = self.events_tx.send(WorkbenchEvent::SessionsChanged);
        Ok(iter)
    }

    /// Downgrades an orchestrated iteration back to a regular lightweight session
    /// without deleting historical sub-sessions or artifact files on disk.
    pub fn disable_iteration(&self, session_id: &str) -> Result<()> {
        self.repo.delete_iteration(session_id)?;
        self.iterations.write().unwrap().remove(session_id);
        let _ = self.events_tx.send(WorkbenchEvent::SessionsChanged);
        Ok(())
    }

    pub fn update_iteration_stage_gate(
        &self,
        session_id: &str,
        stage_index: usize,
        gate_mode: GateMode,
    ) -> Result<IterationState> {
        let mut iter = self
            .get_iteration(session_id)
            .ok_or_else(|| anyhow!("当前会话未开启迭代编排"))?;
        iter.set_stage_gate_mode(stage_index, gate_mode)?;
        self.save_iteration_state(&iter)?;
        Ok(iter)
    }

    /// Creates or reuses the resident role sub-session bound to `(parent_sid, stage.role_id)`.
    /// Resident sub-sessions share the parent's `cwd` / worktree so sequential stages operate on
    /// the exact same checkout and retain full context across rework cycles.
    pub fn ensure_iteration_stage_sub_session(
        self: &Arc<Self>,
        parent_sid: &str,
        stage_index: usize,
    ) -> Result<SessionRecord> {
        let parent = self
            .session_snapshot(parent_sid)
            .ok_or_else(|| anyhow!("主迭代会话不存在: {parent_sid}"))?;
        let iter = self
            .get_iteration(parent_sid)
            .ok_or_else(|| anyhow!("当前会话未开启迭代编排"))?;
        let stage = iter
            .stages
            .get(stage_index)
            .ok_or_else(|| anyhow!("阶段索引越界: {stage_index}"))?
            .clone();

        if let Some(existing_id) = stage.sub_session_id.as_deref()
            && let Some(existing) = self.session_record(existing_id)
            && !existing.archived
        {
            return Ok(existing);
        }
        if let Some(existing) = self
            .list_iteration_sub_sessions(parent_sid)
            .into_iter()
            .find(|r| r.role_id.as_deref() == Some(stage.role_id.as_str()))
        {
            return Ok(existing);
        }

        let role = self.resolve_role_for_project(Some(&parent.record.project_id), &stage.role_id);
        let target_agent = role
            .as_ref()
            .and_then(|r| r.meta.agent)
            .filter(|&a| self.require_enabled(a).is_ok())
            .unwrap_or(parent.record.agent_kind);
        let defaults = self.require_enabled(target_agent)?;
        let role_label = role
            .as_ref()
            .map(|r| r.meta.name.clone())
            .unwrap_or_else(|| stage.title.clone());
        let now = chrono::Utc::now().to_rfc3339();
        let record = SessionRecord {
            id: uuid::Uuid::new_v4().to_string(),
            project_id: parent.record.project_id.clone(),
            agent_kind: target_agent,
            native_session_id: None,
            title: format!("[{role_label}] {}", stage.title),
            cwd: parent.record.cwd.clone(),
            worktree_branch: parent.record.worktree_branch.clone(),
            status: SessionStatus::Idle,
            model_id: defaults.model,
            thought_level: defaults.effort,
            mode_id: defaults.mode,
            role_id: None,
            parent_iteration_session_id: Some(parent_sid.to_owned()),
            context_used: 0,
            context_size: 0,
            total_input_tokens: 0,
            total_output_tokens: 0,
            total_thought_tokens: 0,
            total_cached_tokens: 0,
            last_error: None,
            pinned: false,
            archived: false,
            title_locked: true,
            created_at: now.clone(),
            updated_at: now,
        };
        let created = self.register_new_session(record)?;
        let _ = self.set_session_role(&created.id, Some(stage.role_id.clone()));
        Ok(self.session_record(&created.id).unwrap_or(created))
    }

    /// Dispatches a concrete task to a stage's resident role sub-session and marks the stage Running.
    pub fn dispatch_iteration_stage(
        self: &Arc<Self>,
        parent_sid: &str,
        stage_ref: Option<&str>,
        task_prompt: String,
    ) -> Result<(IterationState, SessionRecord)> {
        let mut iter = self
            .get_iteration(parent_sid)
            .ok_or_else(|| anyhow!("当前会话未开启迭代编排"))?;
        let stage_idx = iter.resolve_stage_index(stage_ref)?;
        let sub = self.ensure_iteration_stage_sub_session(parent_sid, stage_idx)?;
        iter.mark_stage_dispatched(stage_idx, sub.id.clone())?;
        self.save_iteration_state(&iter)?;

        let stage = &iter.stages[stage_idx];
        let mut prior_artifacts = Vec::new();
        for prev in &iter.stages[..stage_idx] {
            for f in &prev.artifact_files {
                prior_artifacts.push(format!("`{}/{f}`", iter.artifacts_dir));
            }
        }
        let mut brief = format!(
            "[迭代阶段派发 · 第 {} 阶段：{}]\n迭代目标：{}\n产物目录：`{}`（建议输出交付物 `{}`）",
            stage_idx + 1,
            stage.title,
            iter.goal,
            iter.artifacts_dir,
            stage.default_artifact
        );
        if !prior_artifacts.is_empty() {
            brief.push_str(&format!("\n前置阶段产物：{}", prior_artifacts.join("、")));
        }
        if let Some(fb) = &stage.last_feedback {
            brief.push_str(&format!("\n返工/审阅反馈：{fb}"));
        }
        let trimmed_prompt = task_prompt.trim();
        let display = if trimmed_prompt.is_empty() {
            format!("执行阶段「{}」：{}", stage.title, iter.goal)
        } else {
            trimmed_prompt.to_owned()
        };
        let wire = format!("{brief}\n\n{display}");

        let _ = self.dispatch_prompt(
            PromptRequest::text(sub.id.clone(), display)
                .with_masked_wire(wire, Vec::new())
                .with_delivery(PromptDelivery::QueueIfBusy),
        );
        Ok((iter, sub))
    }

    pub fn advance_iteration_stage(
        &self,
        parent_sid: &str,
        stage_ref: Option<&str>,
        verdict: StageVerdict,
        summary: Option<String>,
        artifact_files: Vec<String>,
        feedback: Option<String>,
    ) -> Result<(IterationState, StageAdvanceOutcome)> {
        let mut iter = self
            .get_iteration(parent_sid)
            .ok_or_else(|| anyhow!("当前会话未开启迭代编排"))?;
        let stage_idx = iter.resolve_stage_index(stage_ref)?;
        let outcome =
            iter.apply_stage_verdict(stage_idx, verdict, summary, artifact_files, feedback)?;
        self.save_iteration_state(&iter)?;
        Ok((iter, outcome))
    }

    pub fn approve_iteration_gate(
        self: &Arc<Self>,
        parent_sid: &str,
        comment: Option<String>,
        notify_orchestrator: bool,
    ) -> Result<(IterationState, StageAdvanceOutcome)> {
        let mut iter = self
            .get_iteration(parent_sid)
            .ok_or_else(|| anyhow!("当前会话未开启迭代编排"))?;
        let outcome = iter.approve_gate(comment.clone())?;
        self.save_iteration_state(&iter)?;

        if notify_orchestrator
            && let StageAdvanceOutcome::AdvancedTo { next_stage_index } = outcome
            && let Some(next_stage) = iter.stages.get(next_stage_index)
        {
            let note = comment
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|c| format!("（补充说明：{c}）"))
                .unwrap_or_default();
            let msg = format!(
                "人工闸门已通过{note}，请继续推进第 {} 阶段「{}」（角色 `{}`），调用 `aio_iter_dispatch_stage` 派发任务。",
                next_stage_index + 1,
                next_stage.title,
                next_stage.role_id
            );
            let _ = self.dispatch_prompt(
                PromptRequest::text(parent_sid.to_owned(), msg)
                    .with_delivery(PromptDelivery::QueueIfBusy),
            );
        }
        Ok((iter, outcome))
    }

    pub fn reject_iteration_gate(
        self: &Arc<Self>,
        parent_sid: &str,
        feedback: String,
        target_stage: Option<usize>,
        auto_dispatch: bool,
    ) -> Result<(IterationState, usize)> {
        let mut iter = self
            .get_iteration(parent_sid)
            .ok_or_else(|| anyhow!("当前会话未开启迭代编排"))?;
        let target_idx = iter.reject_gate(feedback.clone(), target_stage)?;
        self.save_iteration_state(&iter)?;

        if auto_dispatch {
            let prompt = if feedback.trim().is_empty() {
                "人工闸门已打回，请复核并修正当前阶段问题后重新交付。".to_owned()
            } else {
                format!("人工闸门打回修改意见：\n{}", feedback.trim())
            };
            let (updated, _) =
                self.dispatch_iteration_stage(parent_sid, Some(&target_idx.to_string()), prompt)?;
            return Ok((updated, target_idx));
        }
        Ok((iter, target_idx))
    }

    pub fn skip_iteration_stage(
        &self,
        parent_sid: &str,
    ) -> Result<(IterationState, StageAdvanceOutcome)> {
        let mut iter = self
            .get_iteration(parent_sid)
            .ok_or_else(|| anyhow!("当前会话未开启迭代编排"))?;
        let outcome = iter.skip_active_stage()?;
        self.save_iteration_state(&iter)?;
        Ok((iter, outcome))
    }

    /// Starts Round `N + 1` of the business iteration Loop, archiving the completed round's
    /// summary/artifacts and optionally prompting the Orchestrator session to kick off the new round.
    pub fn start_next_iteration_round(
        self: &Arc<Self>,
        parent_sid: &str,
        next_goal: Option<String>,
        feedback: Option<String>,
        entry_stage_ref: Option<&str>,
        notify_orchestrator: bool,
    ) -> Result<(IterationState, usize)> {
        let mut iter = self
            .get_iteration(parent_sid)
            .ok_or_else(|| anyhow!("当前会话未开启迭代编排"))?;
        let entry_idx = iter.start_next_round(next_goal, feedback.clone(), entry_stage_ref)?;
        self.save_iteration_state(&iter)?;

        if notify_orchestrator && let Some(entry_stage) = iter.stages.get(entry_idx) {
            let fb_note = feedback
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|f| format!("\n本轮反馈/重点：{f}"))
                .unwrap_or_default();
            let msg = format!(
                "[开启第 {} 轮迭代闭环]\n新目标：{}\n入口阶段：第 {} 阶段「{}」（角色 `{}`）{fb_note}\n\n请基于上一轮成果与反馈规划并调用 `aio_iter_dispatch_stage` 启动本轮阶段。",
                iter.round,
                iter.goal,
                entry_idx + 1,
                entry_stage.title,
                entry_stage.role_id
            );
            let _ = self.dispatch_prompt(
                PromptRequest::text(parent_sid.to_owned(), msg)
                    .with_delivery(PromptDelivery::QueueIfBusy),
            );
        }
        Ok((iter, entry_idx))
    }

    pub fn read_iteration_artifact_for_session(
        &self,
        parent_sid: &str,
        name: &str,
    ) -> Result<String> {
        let iter = self
            .get_iteration(parent_sid)
            .ok_or_else(|| anyhow!("当前会话未开启迭代编排"))?;
        read_iteration_artifact(std::path::Path::new(&iter.artifacts_dir), name)
    }

    pub fn write_iteration_artifact_for_session(
        &self,
        parent_sid: &str,
        name: &str,
        content: &str,
        stage_ref: Option<&str>,
    ) -> Result<PathBuf> {
        let mut iter = self
            .get_iteration(parent_sid)
            .ok_or_else(|| anyhow!("当前会话未开启迭代编排"))?;
        let clean_name = sanitize_artifact_name(name)?;
        let path = write_iteration_artifact(
            std::path::Path::new(&iter.artifacts_dir),
            &clean_name,
            content,
        )?;
        if let Ok(stage_idx) = iter.resolve_stage_index(stage_ref) {
            iter.record_artifact(stage_idx, &clean_name);
            self.save_iteration_state(&iter)?;
        }
        Ok(path)
    }

    fn save_iteration_state(&self, iter: &IterationState) -> Result<()> {
        self.repo.upsert_iteration(iter)?;
        self.iterations
            .write()
            .unwrap()
            .insert(iter.session_id.clone(), iter.clone());
        let _ = self.events_tx.send(WorkbenchEvent::SessionsChanged);
        Ok(())
    }
}
