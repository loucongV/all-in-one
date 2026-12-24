use std::collections::{HashMap, HashSet};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use aio_agent::{
    AgentKind, AgentProvider, AgentReport, QuotaSnapshot, SelectOption, SessionConfigState, Target,
};
use aio_platform::ExecutionEnv;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

use crate::{SessionStatus, WorkbenchEvent, WorkbenchService};

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct AgentConfig {
    pub enabled: bool,
    pub local_path: Option<String>,
    pub wsl_paths: HashMap<String, String>,
    pub mode: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
}

impl AgentConfig {
    pub fn path(&self, env: &ExecutionEnv) -> Option<&str> {
        match env {
            ExecutionEnv::Local => self.local_path.as_deref(),
            ExecutionEnv::Wsl { distro } => self.wsl_paths.get(distro).map(String::as_str),
        }
    }

    pub fn set_path(&mut self, env: &ExecutionEnv, path: Option<String>) {
        match env {
            ExecutionEnv::Local => self.local_path = path,
            ExecutionEnv::Wsl { distro } => match path {
                Some(path) => {
                    self.wsl_paths.insert(distro.clone(), path);
                }
                None => {
                    self.wsl_paths.remove(distro);
                }
            },
        }
    }

    fn validate(&self, options: SessionConfigState) -> Result<()> {
        if let Some(path) = &self.local_path {
            ensure!(
                std::path::Path::new(path).is_absolute() && !path.contains('\0'),
                "Local CLI 路径必须是绝对路径"
            );
        }
        for (distro, path) in &self.wsl_paths {
            ensure!(
                !distro.trim().is_empty() && path.starts_with('/') && !path.contains('\0'),
                "WSL CLI 路径必须是绝对路径"
            );
        }
        if let Some(model) = &self.model {
            ensure!(
                !model.trim().is_empty() && !model.contains(char::is_control),
                "模型 ID 无效"
            );
        }
        if let Some(mode) = &self.mode {
            ensure!(
                options.available_modes.iter().any(|o| &o.value == mode),
                "审批策略无效"
            );
        }
        if let Some(effort) = &self.effort {
            ensure!(
                options
                    .available_thought_levels
                    .iter()
                    .any(|o| &o.value == effort),
                "推理强度无效"
            );
        }
        Ok(())
    }
}

fn default_handoff_auto_turns() -> usize {
    crate::AUTO_SUMMARIZE_TURN_THRESHOLD_DEFAULT
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentSettings {
    pub default: AgentKind,
    pub agents: HashMap<AgentKind, AgentConfig>,
    #[serde(default)]
    pub handoff_mode: crate::HandoffMode,
    #[serde(default = "default_handoff_auto_turns")]
    pub handoff_auto_turns: usize,
}

impl Default for AgentSettings {
    fn default() -> Self {
        let default = AgentKind::Agy;
        Self {
            default,
            agents: AgentKind::ALL
                .into_iter()
                .map(|kind| {
                    (
                        kind,
                        AgentConfig {
                            enabled: kind == default,
                            ..Default::default()
                        },
                    )
                })
                .collect(),
            handoff_mode: crate::HandoffMode::default(),
            handoff_auto_turns: default_handoff_auto_turns(),
        }
    }
}

impl AgentSettings {
    pub fn is_enabled(&self, kind: AgentKind) -> bool {
        self.agents.get(&kind).is_some_and(|cfg| cfg.enabled)
    }

    /// Backfills any `AgentKind::ALL` variants absent from legacy persisted JSON with a
    /// disabled default config so upgrading to a release with new Agent backends never fails.
    pub fn backfill_missing_agents(&mut self) {
        for kind in AgentKind::ALL {
            self.agents.entry(kind).or_insert_with(|| AgentConfig {
                enabled: false,
                ..Default::default()
            });
        }
        if !self.is_enabled(self.default) {
            let first_enabled = self.enabled().next();
            if let Some(first) = first_enabled {
                self.default = first;
            }
        }
    }

    pub fn enabled(&self) -> impl Iterator<Item = AgentKind> + '_ {
        AgentKind::ALL
            .into_iter()
            .filter(|&kind| self.is_enabled(kind))
    }

    fn validate(&self, registry: &AgentRegistry) -> Result<()> {
        for kind in AgentKind::ALL {
            let config = self.agents.get(&kind).context("缺少 Agent 配置")?;
            config.validate(registry.get(kind).options())?;
        }
        ensure!(
            self.is_enabled(self.default),
            "请先将其他已启用的 Agent 设为默认"
        );
        ensure!(
            (crate::AUTO_SUMMARIZE_TURN_THRESHOLD_MIN..=crate::AUTO_SUMMARIZE_TURN_THRESHOLD_MAX)
                .contains(&self.handoff_auto_turns),
            "自动总结轮数阈值须在 {}–{} 轮之间",
            crate::AUTO_SUMMARIZE_TURN_THRESHOLD_MIN,
            crate::AUTO_SUMMARIZE_TURN_THRESHOLD_MAX
        );
        Ok(())
    }
}

pub struct AgentRegistry(HashMap<AgentKind, Arc<dyn AgentProvider>>);

impl AgentRegistry {
    pub fn new(providers: impl IntoIterator<Item = Arc<dyn AgentProvider>>) -> Result<Self> {
        let mut registry = HashMap::new();
        for provider in providers {
            ensure!(
                registry.insert(provider.kind(), provider).is_none(),
                "重复注册 Agent"
            );
        }
        ensure!(
            AgentKind::ALL
                .iter()
                .all(|kind| registry.contains_key(kind)),
            "Agent 注册不完整"
        );
        Ok(Self(registry))
    }

    pub fn get(&self, kind: AgentKind) -> &dyn AgentProvider {
        self.0[&kind].as_ref()
    }
}

type Scope = (AgentKind, Option<String>);
type EnvScope = (AgentKind, ExecutionEnv);

/// Automatic background quota polling cadence (seconds).
pub const QUOTA_POLL_INTERVAL_SECS: u64 = 180;
/// Minimum interval between non-forced quota refreshes for the same `(AgentKind, ExecutionEnv)`.
const QUOTA_SOFT_COOLDOWN: Duration = Duration::from_secs(30);
/// Minimum age before a completed Agent turn triggers a quiet post-turn quota refresh.
const QUOTA_POST_TURN_MIN_AGE: Duration = Duration::from_secs(60);

/// Public read snapshot of an account's unified quota state per `(AgentKind, ExecutionEnv)`.
#[derive(Debug, Clone, Default)]
pub struct QuotaState {
    pub snapshot: Option<QuotaSnapshot>,
    pub probing: bool,
    pub error: Option<String>,
    pub poll_interval_secs: u64,
}

#[derive(Debug, Clone, Default)]
struct QuotaSlot {
    snapshot: Option<QuotaSnapshot>,
    probing: bool,
    last_fetched_at: Option<Instant>,
    error: Option<String>,
}

pub(crate) struct Agents {
    pub registry: AgentRegistry,
    settings: RwLock<AgentSettings>,
    reports: RwLock<HashMap<Scope, AgentReport>>,
    env_reports: RwLock<HashMap<EnvScope, AgentReport>>,
    /// Single source of truth for account quota, keyed strictly by `(AgentKind, ExecutionEnv)`
    /// so all workspaces, Worktrees, Wiki, Bot, and the Usage modal share one live cache.
    quotas: RwLock<HashMap<EnvScope, QuotaSlot>>,
}

impl Agents {
    pub fn new(registry: AgentRegistry, settings: AgentSettings) -> Result<Self> {
        settings.validate(&registry)?;
        Ok(Self {
            registry,
            settings: RwLock::new(settings),
            reports: RwLock::default(),
            env_reports: RwLock::default(),
            quotas: RwLock::default(),
        })
    }
}

impl WorkbenchService {
    pub fn agent_settings(&self) -> AgentSettings {
        self.agents.settings.read().unwrap().clone()
    }

    pub fn provider(&self, kind: AgentKind) -> &dyn AgentProvider {
        self.agents.registry.get(kind)
    }

    pub fn resolve_env_for_project(&self, project_id: Option<&str>) -> ExecutionEnv {
        project_id
            .and_then(|id| self.get_project(id))
            .map(|p| p.env)
            .unwrap_or(ExecutionEnv::Local)
    }

    /// Reads the unified account quota state for `(kind, env)`.
    pub fn quota_state(&self, kind: AgentKind, env: &ExecutionEnv) -> QuotaState {
        let slot = self
            .agents
            .quotas
            .read()
            .unwrap()
            .get(&(kind, env.clone()))
            .cloned()
            .unwrap_or_default();
        QuotaState {
            snapshot: slot.snapshot,
            probing: slot.probing,
            error: slot.error,
            poll_interval_secs: QUOTA_POLL_INTERVAL_SECS,
        }
    }

    /// Reads the unified account quota state by resolving `project_id` to its `ExecutionEnv`.
    pub fn quota_state_for_scope(&self, kind: AgentKind, project_id: Option<&str>) -> QuotaState {
        let env = self.resolve_env_for_project(project_id);
        self.quota_state(kind, &env)
    }

    pub(crate) fn record_quota_snapshot(
        &self,
        kind: AgentKind,
        env: &ExecutionEnv,
        snapshot: QuotaSnapshot,
    ) {
        let mut quotas = self.agents.quotas.write().unwrap();
        let slot = quotas.entry((kind, env.clone())).or_default();
        slot.snapshot = Some(snapshot);
        slot.probing = false;
        slot.last_fetched_at = Some(Instant::now());
        slot.error = None;
    }

    pub fn agent_report(&self, kind: AgentKind, project_id: Option<&str>) -> AgentReport {
        let mut report = self
            .agents
            .reports
            .read()
            .unwrap()
            .get(&(kind, project_id.map(str::to_owned)))
            .cloned()
            .unwrap_or_default();
        let env = self.resolve_env_for_project(project_id);
        if let Some(slot) = self.agents.quotas.read().unwrap().get(&(kind, env))
            && slot.snapshot.is_some()
        {
            report.quota = slot.snapshot.clone();
        }
        report
    }

    /// Zero-clone check for whether `kind` is enabled in current agent settings.
    pub fn is_agent_enabled(&self, kind: AgentKind) -> bool {
        self.agents.settings.read().unwrap().is_enabled(kind)
    }

    fn cached_project_report_for_env(
        &self,
        kind: AgentKind,
        env: &ExecutionEnv,
    ) -> Option<AgentReport> {
        let matching_projects: HashSet<String> = {
            let projects = self.projects.read().unwrap();
            projects
                .iter()
                .filter(|p| &p.env == env)
                .map(|p| p.id.clone())
                .collect()
        };
        let reports = self.agents.reports.read().unwrap();
        let mut fallback_error: Option<AgentReport> = None;
        for ((k, pid), report) in reports.iter() {
            if *k != kind {
                continue;
            }
            let same_env = match pid {
                Some(id) => matching_projects.contains(id),
                None => matches!(env, ExecutionEnv::Local),
            };
            if !same_env {
                continue;
            }
            if report.health.version.is_some() {
                return Some(report.clone());
            }
            if fallback_error.is_none() && report.health.error.is_some() {
                fallback_error = Some(report.clone());
            }
        }
        fallback_error
    }

    pub fn agent_report_for_env(&self, kind: AgentKind, env: &ExecutionEnv) -> AgentReport {
        if let Some(mut report) = self
            .agents
            .env_reports
            .read()
            .unwrap()
            .get(&(kind, env.clone()))
            .cloned()
            && (report.probing || report.health.version.is_some() || report.health.error.is_some())
        {
            if (report.health.signed_in.is_none() || report.available_models.is_empty())
                && let Some(proj) = self.cached_project_report_for_env(kind, env)
            {
                if report.health.signed_in.is_none()
                    && proj.health.signed_in.is_some()
                    && (report.health.binary_path.is_none()
                        || proj.health.binary_path.is_none()
                        || report.health.binary_path == proj.health.binary_path)
                {
                    report.health.signed_in = proj.health.signed_in;
                    if report.health.tier_name.is_none() {
                        report.health.tier_name = proj.health.tier_name;
                    }
                }
                if report.available_models.is_empty() && !proj.available_models.is_empty() {
                    report.available_models = proj.available_models;
                }
            }
            if let Some(slot) = self
                .agents
                .quotas
                .read()
                .unwrap()
                .get(&(kind, env.clone()))
                && slot.snapshot.is_some()
            {
                report.quota = slot.snapshot.clone();
            }
            return report;
        }
        let mut out = self
            .cached_project_report_for_env(kind, env)
            .unwrap_or_default();
        if let Some(slot) = self
            .agents
            .quotas
            .read()
            .unwrap()
            .get(&(kind, env.clone()))
            && slot.snapshot.is_some()
        {
            out.quota = slot.snapshot.clone();
        }
        out
    }

    /// Collects known selectable models for `kind` in `env` from the cached environment report,
    /// active/cached sessions of the same agent (preferring matching `env`), and provider defaults.
    pub fn known_models_for_agent(&self, kind: AgentKind, env: &ExecutionEnv) -> Vec<SelectOption> {
        let mut out: Vec<SelectOption> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        let mut push_all = |items: &[SelectOption]| {
            for item in items {
                if !item.value.trim().is_empty() && seen.insert(item.value.clone()) {
                    out.push(item.clone());
                }
            }
        };

        let report = self.agent_report_for_env(kind, env);
        push_all(&report.available_models);

        let projects = self.projects.read().unwrap();
        let sessions = self.sessions.read().unwrap();
        let mut same_env = Vec::new();
        let mut other_env = Vec::new();
        for runtime in sessions.values() {
            if runtime.record.agent_kind != kind || runtime.config.available_models.is_empty() {
                continue;
            }
            let matches_env = projects
                .iter()
                .find(|p| p.id == runtime.record.project_id)
                .is_some_and(|p| &p.env == env);
            if matches_env {
                same_env.push(runtime.config.available_models.clone());
            } else {
                other_env.push(runtime.config.available_models.clone());
            }
        }
        drop(sessions);
        drop(projects);

        for list in same_env.into_iter().chain(other_env) {
            push_all(&list);
        }
        push_all(&self.provider(kind).options().available_models);
        out
    }

    /// Caches a verified environment-level installation and login result (e.g. from Onboarding)
    /// so reopening Settings or the onboarding wizard immediately reflects the known auth state.
    pub fn record_env_auth_status(
        &self,
        kind: AgentKind,
        env: &ExecutionEnv,
        binary_path: String,
        version: Option<String>,
        signed_in: Option<bool>,
    ) {
        let mut reports = self.agents.env_reports.write().unwrap();
        let slot = reports.entry((kind, env.clone())).or_default();
        slot.health.installed = true;
        slot.health.binary_path = Some(binary_path);
        if version.is_some() {
            slot.health.version = version;
        }
        if signed_in.is_some() {
            slot.health.signed_in = signed_in;
        }
        slot.health.error = None;
    }

    pub fn save_agent_settings(&self, settings: AgentSettings) -> Result<()> {
        settings.validate(&self.agents.registry)?;
        let mut current = self.agents.settings.write().unwrap();
        let projects: HashMap<_, _> = self
            .list_projects()
            .into_iter()
            .map(|p| (p.id, p.env))
            .collect();
        let affected = |kind: &AgentKind, project_id: Option<&str>| {
            let old = &current.agents[kind];
            let new = &settings.agents[kind];
            let env = project_id
                .and_then(|id| projects.get(id))
                .unwrap_or(&ExecutionEnv::Local);
            old.enabled != new.enabled || old.path(env) != new.path(env)
        };
        let mut disconnect = Vec::new();
        for session in self
            .sessions
            .read()
            .unwrap()
            .values()
            .filter(|s| affected(&s.record.agent_kind, Some(&s.record.project_id)))
        {
            ensure!(
                !matches!(
                    session.record.status,
                    SessionStatus::Running
                        | SessionStatus::Connecting
                        | SessionStatus::WaitingPermission
                ),
                "{} 有正在进行的会话，请结束后再更改接入",
                session.record.agent_kind.name()
            );
            if session.connected {
                disconnect.push(session.record.id.clone());
            }
        }
        self.repo.save_agent_settings(&settings)?;
        self.agents
            .reports
            .write()
            .unwrap()
            .retain(|(kind, project), _| !affected(kind, project.as_deref()));
        self.agents
            .env_reports
            .write()
            .unwrap()
            .retain(|(kind, env), _| {
                let old = &current.agents[kind];
                let new = &settings.agents[kind];
                !(old.enabled != new.enabled || old.path(env) != new.path(env))
            });
        self.agents
            .quotas
            .write()
            .unwrap()
            .retain(|(kind, env), _| {
                let old = &current.agents[kind];
                let new = &settings.agents[kind];
                !(old.enabled != new.enabled || old.path(env) != new.path(env))
            });
        *current = settings;
        for id in disconnect {
            self.disconnect_session(&id)?;
        }
        let _ = self.events_tx.send(WorkbenchEvent::CliHealthUpdated);
        Ok(())
    }

    pub(crate) fn require_enabled(&self, kind: AgentKind) -> Result<AgentConfig> {
        let config = self
            .agents
            .settings
            .read()
            .unwrap()
            .agents
            .get(&kind)
            .cloned()
            .with_context(|| format!("{} 配置缺失", kind.name()))?;
        ensure!(config.enabled, "{} 已停用，请在设置中启用", kind.name());
        Ok(config)
    }

    pub(crate) async fn binary(&self, kind: AgentKind, env: &ExecutionEnv) -> Result<String> {
        let config = self.require_enabled(kind)?;
        if let Some(path) = config.path(env) {
            return Ok(path.into());
        }
        env.resolve_binary(self.provider(kind).default_binary())
            .await
    }

    pub(crate) fn set_tier(&self, kind: AgentKind, project_id: &str, tier: String) {
        let mut reports = self.agents.reports.write().unwrap();
        let health = &mut reports
            .entry((kind, Some(project_id.into())))
            .or_default()
            .health;
        health.tier_name = Some(tier);
        health.signed_in = Some(true);
        health.installed = true;
        let _ = self.events_tx.send(WorkbenchEvent::CliHealthUpdated);
    }

    pub fn refresh_agent(
        self: &Arc<Self>,
        kind: AgentKind,
        project_id: Option<String>,
        force: bool,
    ) {
        let Ok(config) = self.require_enabled(kind) else {
            return;
        };
        let (env, cwd) = match project_id.as_deref() {
            Some(id) => match self.get_project(id) {
                Some(project) => (project.env, project.root_path),
                None => return,
            },
            None => (ExecutionEnv::Local, ".".into()),
        };
        let scope = (kind, project_id);
        {
            let mut reports = self.agents.reports.write().unwrap();
            let report = reports.entry(scope.clone()).or_default();
            if report.probing
                || (!force && (report.health.version.is_some() || report.health.error.is_some()))
            {
                return;
            }
            report.probing = true;
        }
        let this = self.clone();
        self.runtime.spawn(async move {
            let mut report = AgentReport::default();
            let probe = async {
                let binary = this.binary(kind, &env).await?;
                report.health.binary_path = Some(binary.clone());
                let version = env.exec(&binary, &["--version"], None).await?;
                ensure!(version.success(), "{} --version 失败", kind.name());
                report.health.installed = true;
                report.health.version = version.stdout.split_whitespace().last().map(str::to_owned);
                this.provider(kind)
                    .probe(
                        Target::new(&env, &binary, &cwd),
                        &mut report,
                    )
                    .await
            };
            match tokio::time::timeout(Duration::from_secs(30), probe).await {
                Ok(Ok(())) => (),
                Ok(Err(err)) => report.health.error = Some(err.to_string()),
                Err(_) => report.health.error = Some("探测超时，请重试".into()),
            }
            let settings = this.agents.settings.read().unwrap();
            let active = &settings.agents[&kind];
            if !active.enabled || active.path(&env) != config.path(&env) {
                return;
            }
            let mut reports = this.agents.reports.write().unwrap();
            let Some(previous) = reports.get_mut(&scope) else {
                return;
            };
            if report.health.signed_in == Some(true) && report.health.tier_name.is_none() {
                report.health.tier_name = previous.health.tier_name.take();
            }
            if let Some(quota) = report.quota.clone() {
                this.record_quota_snapshot(kind, &env, quota);
            }
            *previous = report.clone();
            drop(reports);
            {
                let mut env_reports = this.agents.env_reports.write().unwrap();
                let env_slot = env_reports.entry((kind, env.clone())).or_default();
                if !env_slot.probing {
                    *env_slot = report;
                }
            }
            let _ = this.events_tx.send(WorkbenchEvent::CliHealthUpdated);
        });
    }

    /// Lightweight quota-only refresh for `(kind, env)` that updates the unified quota store
    /// shared by Main Agent composer, Bot composer, Usage modal, and all projects in `env`.
    pub fn refresh_quota(
        self: &Arc<Self>,
        kind: AgentKind,
        env: ExecutionEnv,
        force: bool,
    ) {
        let Ok(config) = self.require_enabled(kind) else {
            return;
        };
        let scope = (kind, env.clone());
        {
            let mut quotas = self.agents.quotas.write().unwrap();
            let slot = quotas.entry(scope.clone()).or_default();
            if slot.probing {
                return;
            }
            if !force
                && let Some(ts) = slot.last_fetched_at
                && ts.elapsed() < QUOTA_SOFT_COOLDOWN
            {
                return;
            }
            slot.probing = true;
            slot.error = None;
        }
        let _ = self.events_tx.send(WorkbenchEvent::CliHealthUpdated);

        let this = self.clone();
        self.runtime.spawn(async move {
            let fetch = async {
                let binary = this.binary(kind, &env).await?;
                this.provider(kind)
                    .fetch_quota(Target::new(&env, &binary, "."))
                    .await
            };
            let result = tokio::time::timeout(Duration::from_secs(20), fetch).await;
            let settings = this.agents.settings.read().unwrap();
            let active = &settings.agents[&kind];
            if !active.enabled || active.path(&env) != config.path(&env) {
                if let Some(slot) = this.agents.quotas.write().unwrap().get_mut(&scope) {
                    slot.probing = false;
                }
                return;
            }
            drop(settings);

            let mut quotas = this.agents.quotas.write().unwrap();
            let slot = quotas.entry(scope).or_default();
            slot.probing = false;
            match result {
                Ok(Ok(Some(snapshot))) => {
                    slot.snapshot = Some(snapshot);
                    slot.last_fetched_at = Some(Instant::now());
                    slot.error = None;
                }
                Ok(Ok(None)) => {
                    slot.last_fetched_at = Some(Instant::now());
                    slot.error = None;
                }
                Ok(Err(err)) => {
                    slot.error = Some(err.to_string());
                }
                Err(_) => {
                    slot.error = Some("配额刷新超时".to_owned());
                }
            }
            drop(quotas);
            let _ = this.events_tx.send(WorkbenchEvent::CliHealthUpdated);
        });
    }

    pub fn refresh_quota_for_scope(
        self: &Arc<Self>,
        kind: AgentKind,
        project_id: Option<&str>,
        force: bool,
    ) {
        let env = self.resolve_env_for_project(project_id);
        self.refresh_quota(kind, env, force);
    }

    /// Refreshes quota across all enabled agents and unique active environments (Local / WSL)
    /// currently represented by registered projects or sessions.
    pub fn refresh_all_active_quotas(self: &Arc<Self>, force: bool) {
        let settings = self.agent_settings();
        let enabled_kinds: Vec<AgentKind> = AgentKind::ALL
            .into_iter()
            .filter(|k| settings.is_enabled(*k))
            .collect();
        if enabled_kinds.is_empty() {
            return;
        }

        let mut envs: HashSet<ExecutionEnv> = self
            .list_projects()
            .into_iter()
            .map(|p| p.env)
            .collect();
        if envs.is_empty() {
            envs.insert(ExecutionEnv::Local);
        }

        for kind in enabled_kinds {
            for env in &envs {
                self.refresh_quota(kind, env.clone(), force);
            }
        }
    }

    /// Quietly refreshes quota after an Agent turn finishes if the unified cache for that
    /// session's `(AgentKind, ExecutionEnv)` is older than `QUOTA_POST_TURN_MIN_AGE`.
    pub(crate) fn maybe_refresh_quota_after_turn(self: &Arc<Self>, session_id: &str) {
        let Some((kind, project_id)) = self.session_agent(session_id) else {
            return;
        };
        let env = self.resolve_env_for_project(Some(&project_id));
        let should_refresh = {
            let quotas = self.agents.quotas.read().unwrap();
            match quotas.get(&(kind, env.clone())) {
                Some(slot) if slot.probing => false,
                Some(slot) => slot
                    .last_fetched_at
                    .is_none_or(|ts| ts.elapsed() >= QUOTA_POST_TURN_MIN_AGE),
                None => true,
            }
        };
        if should_refresh {
            self.refresh_quota(kind, env, false);
        }
    }

    /// Starts the background periodic quota poller (every `QUOTA_POLL_INTERVAL_SECS` seconds).
    /// Holds only a `Weak<Self>` so the task terminates cleanly as soon as the service drops.
    pub(crate) fn start_quota_poller(self: &Arc<Self>) {
        let weak = Arc::downgrade(self);
        self.runtime.spawn(async move {
            // Short warmup so startup probes settle first; any missing `(kind, env)` gets populated.
            tokio::time::sleep(Duration::from_secs(4)).await;
            let Some(svc) = weak.upgrade() else {
                return;
            };
            svc.refresh_all_active_quotas(false);
            drop(svc);

            let mut ticker = tokio::time::interval(Duration::from_secs(QUOTA_POLL_INTERVAL_SECS));
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            // Consume immediate first tick.
            ticker.tick().await;
            loop {
                ticker.tick().await;
                let Some(svc) = weak.upgrade() else {
                    break;
                };
                svc.refresh_all_active_quotas(false);
            }
        });
    }

    /// Runs a lightweight CLI availability & version check for Settings inside an arbitrary
    /// `ExecutionEnv` (Local or WSL), reusing any cached workspace probe in the same environment
    /// and avoiding slow remote quota / `/tmp` MCP probing.
    pub fn refresh_agent_for_env(
        self: &Arc<Self>,
        kind: AgentKind,
        env: ExecutionEnv,
        force: bool,
    ) {
        let Ok(config) = self.require_enabled(kind) else {
            return;
        };
        let scope = (kind, env.clone());
        let cached_from_project = (!force)
            .then(|| self.cached_project_report_for_env(kind, &env))
            .flatten();
        {
            let mut reports = self.agents.env_reports.write().unwrap();
            let report = reports.entry(scope.clone()).or_default();
            if report.probing
                || (!force && (report.health.version.is_some() || report.health.error.is_some()))
            {
                return;
            }
            if let Some(cached) = cached_from_project {
                *report = cached;
                return;
            }
            report.probing = true;
        }
        let this = self.clone();
        self.runtime.spawn(async move {
            let mut report = AgentReport::default();
            let probe = async {
                let binary = this.binary(kind, &env).await?;
                report.health.binary_path = Some(binary.clone());
                let version = env.exec(&binary, &["--version"], None).await?;
                ensure!(version.success(), "{} --version 失败", kind.name());
                report.health.installed = true;
                report.health.version = version.stdout.split_whitespace().last().map(str::to_owned);
                Ok::<(), anyhow::Error>(())
            };
            match tokio::time::timeout(Duration::from_secs(10), probe).await {
                Ok(Ok(())) => (),
                Ok(Err(err)) => report.health.error = Some(err.to_string()),
                Err(_) => report.health.error = Some("检测超时，请重试".into()),
            }
            let settings = this.agents.settings.read().unwrap();
            let active = &settings.agents[&kind];
            if !active.enabled || active.path(&env) != config.path(&env) {
                return;
            }
            let mut reports = this.agents.env_reports.write().unwrap();
            let Some(previous) = reports.get_mut(&scope) else {
                return;
            };
            if report.health.installed && previous.health.binary_path == report.health.binary_path {
                report.health.signed_in = previous.health.signed_in;
                report.health.tier_name = previous.health.tier_name.take();
            }
            *previous = report;
            let _ = this.events_tx.send(WorkbenchEvent::CliHealthUpdated);
        });
    }

    #[cfg(test)]
    pub(crate) fn seed_report_for_test(
        &self,
        kind: AgentKind,
        project_id: Option<String>,
        report: AgentReport,
    ) {
        self.agents
            .reports
            .write()
            .unwrap()
            .insert((kind, project_id), report);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backfill_missing_agents_fills_legacy_partial_settings_safely() {
        let mut partial: AgentSettings = serde_json::from_str(
            r#"{"default":"agy","agents":{"agy":{"enabled":true}}}"#,
        )
        .expect("parse partial legacy settings");
        assert!(!partial.agents.contains_key(&AgentKind::Codex));

        partial.backfill_missing_agents();
        assert!(partial.is_enabled(AgentKind::Agy));
        assert!(partial.agents.contains_key(&AgentKind::Codex));
        assert!(!partial.is_enabled(AgentKind::Codex));
    }
}
