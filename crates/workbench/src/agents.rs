use std::collections::{HashMap, HashSet};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use aio_agent::{
    AgentKind, AgentProvider, AgentReport, QuotaSnapshot, SelectOption, SessionConfigState, Target,
};
use aio_platform::{EnvOverlay, ExecutionEnv};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

use crate::{SessionStatus, WorkbenchEvent, WorkbenchService};

const PROXY_ENV_KEYS: [&str; 6] = [
    "HTTP_PROXY",
    "http_proxy",
    "HTTPS_PROXY",
    "https_proxy",
    "ALL_PROXY",
    "all_proxy",
];

/// Global network proxy mode applied across all Agent operations (chat, probe, install, login).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProxyMode {
    /// Inherit the host/WSL environment variables without overriding them.
    #[default]
    System,
    /// Explicitly inject the configured proxy URL (plus mandatory loopback NO_PROXY entries).
    Custom,
    /// Force direct connection by clearing standard proxy variables.
    Direct,
}

impl ProxyMode {
    pub const ALL: [Self; 3] = [Self::System, Self::Custom, Self::Direct];

    pub fn label_zh(self) -> &'static str {
        match self {
            Self::System => "跟随系统",
            Self::Custom => "自定义代理",
            Self::Direct => "强制直连",
        }
    }
}

/// Global Agent proxy configuration persisted inside [`AgentSettings`].
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct AgentProxySettings {
    pub mode: ProxyMode,
    /// Unified proxy URL (e.g. `http://127.0.0.1:7897` or `socks5://127.0.0.1:7897`).
    pub url: String,
    /// Optional per-WSL-distro proxy override when WSL uses NAT networking instead of mirrored.
    pub wsl_urls: HashMap<String, String>,
    /// Extra comma-separated bypass hosts appended to `localhost,127.0.0.1,::1`.
    pub no_proxy: String,
}

impl AgentProxySettings {
    pub fn url_for_env(&self, env: &ExecutionEnv) -> &str {
        match env {
            ExecutionEnv::Local => self.url.trim(),
            ExecutionEnv::Wsl { distro } => self
                .wsl_urls
                .get(distro)
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| self.url.trim()),
        }
    }

    pub fn set_wsl_url(&mut self, distro: &str, url: Option<String>) {
        match url.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()) {
            Some(clean) => {
                self.wsl_urls.insert(distro.to_owned(), clean);
            }
            None => {
                self.wsl_urls.remove(distro);
            }
        }
    }

    fn validate(&self) -> Result<()> {
        if self.mode == ProxyMode::Custom {
            let trimmed = self.url.trim();
            ensure!(!trimmed.is_empty(), "请填写代理地址，例如 http://127.0.0.1:7897");
            validate_proxy_url(trimmed)?;
        } else if !self.url.trim().is_empty() {
            validate_proxy_url(self.url.trim())?;
        }
        for (distro, url) in &self.wsl_urls {
            ensure!(!distro.trim().is_empty(), "WSL 发行版名称无效");
            let trimmed = url.trim();
            if !trimmed.is_empty() {
                validate_proxy_url(trimmed)?;
            }
        }
        ensure!(
            !self.no_proxy.contains(char::is_control),
            "免代理地址 (NO_PROXY) 不能包含控制字符"
        );
        Ok(())
    }
}

/// Optional per-Agent proxy override policy.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentProxyPolicy {
    /// Follow global [`AgentProxySettings`].
    #[default]
    Inherit,
    /// Always bypass proxy for this Agent.
    Direct,
    /// Use a dedicated proxy URL for this Agent.
    Custom,
}

impl AgentProxyPolicy {
    pub const ALL: [Self; 3] = [Self::Inherit, Self::Direct, Self::Custom];

    pub fn label_zh(self) -> &'static str {
        match self {
            Self::Inherit => "继承全局",
            Self::Direct => "强制直连",
            Self::Custom => "独立代理",
        }
    }
}

/// Per-Agent proxy override stored inside [`AgentConfig`].
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct AgentProxyOverride {
    pub policy: AgentProxyPolicy,
    pub url: String,
}

impl AgentProxyOverride {
    fn validate(&self) -> Result<()> {
        if self.policy == AgentProxyPolicy::Custom {
            let trimmed = self.url.trim();
            ensure!(!trimmed.is_empty(), "请填写该智能体的独立代理地址");
            validate_proxy_url(trimmed)?;
        } else if !self.url.trim().is_empty() {
            validate_proxy_url(self.url.trim())?;
        }
        Ok(())
    }
}

/// Effective proxy behavior resolved for a specific `(AgentKind, ExecutionEnv)` pair.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ResolvedAgentProxy {
    #[default]
    System,
    Direct,
    Custom {
        url: String,
        no_proxy: String,
    },
}

impl ResolvedAgentProxy {
    /// Builds the process [`EnvOverlay`] injected into Agent child processes.
    /// In `Custom` mode, injects both uppercase and lowercase proxy vars and ALWAYS includes
    /// `localhost,127.0.0.1,::1` in `NO_PROXY`/`no_proxy` so local MCP servers are never proxied.
    pub fn to_env_overlay(&self) -> EnvOverlay {
        match self {
            Self::System => EnvOverlay::default(),
            Self::Direct => {
                let mut overlay = EnvOverlay::default();
                for key in PROXY_ENV_KEYS {
                    overlay.remove.push(key.to_owned());
                }
                overlay
            }
            Self::Custom { url, no_proxy } => {
                let mut overlay = EnvOverlay::default();
                for key in PROXY_ENV_KEYS {
                    overlay.set.push((key.to_owned(), url.clone()));
                }
                let merged_no_proxy = aio_platform::normalize_no_proxy_list(no_proxy);
                overlay
                    .set
                    .push(("NO_PROXY".to_owned(), merged_no_proxy.clone()));
                overlay.set.push(("no_proxy".to_owned(), merged_no_proxy));
                overlay
            }
        }
    }
}

pub fn validate_proxy_url(url: &str) -> Result<()> {
    let trimmed = url.trim();
    ensure!(
        !trimmed.is_empty()
            && !trimmed.contains(char::is_whitespace)
            && !trimmed.contains(char::is_control),
        "代理地址不能包含空格或控制字符"
    );
    let parsed = url::Url::parse(trimmed)
        .map_err(|_| anyhow::anyhow!("代理地址格式无效，例如 http://127.0.0.1:7897"))?;
    ensure!(
        matches!(
            parsed.scheme().to_ascii_lowercase().as_str(),
            "http" | "https" | "socks5" | "socks5h" | "socks4" | "socks4a"
        ),
        "代理地址须以 http://、https:// 或 socks5:// 开头"
    );
    ensure!(
        parsed.has_host(),
        "代理地址缺少主机名或端口，例如 http://127.0.0.1:7897"
    );
    Ok(())
}

/// Redacts embedded credentials (`user:password@`) from a proxy URL before displaying it
/// in UI toasts or diagnostic logs.
pub fn redact_proxy_url(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Ok(mut parsed) = url::Url::parse(trimmed) {
        if !parsed.username().is_empty() || parsed.password().is_some() {
            let _ = parsed.set_username("***");
            let _ = parsed.set_password(None);
            return parsed.to_string();
        }
        return trimmed.to_owned();
    }
    if let Some((scheme, rest)) = trimmed.split_once("://")
        && let Some((_, host_part)) = rest.rsplit_once('@')
    {
        return format!("{scheme}://***@{host_part}");
    }
    trimmed.to_owned()
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct AgentConfig {
    pub enabled: bool,
    pub local_path: Option<String>,
    pub wsl_paths: HashMap<String, String>,
    pub mode: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub proxy: AgentProxyOverride,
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
        self.proxy.validate()?;
        Ok(())
    }
}

fn default_handoff_auto_turns() -> usize {
    crate::AUTO_SUMMARIZE_TURN_THRESHOLD_DEFAULT
}

fn default_todo_mcp_enabled() -> bool {
    true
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
    /// Controls whether `aio_todo_*` tools are exposed on regular coding/wiki sessions' built-in
    /// `aio_workbench` MCP server (zero-plaintext credential broker tools and `aio_wiki_save_raw`
    /// remain active regardless of this toggle).
    #[serde(default = "default_todo_mcp_enabled")]
    pub todo_mcp_enabled: bool,
    /// Global network proxy configuration shared by all Agents (unless overridden per Agent).
    #[serde(default)]
    pub proxy: AgentProxySettings,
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
            todo_mcp_enabled: default_todo_mcp_enabled(),
            proxy: AgentProxySettings::default(),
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

    pub fn resolved_proxy(&self, kind: AgentKind, env: &ExecutionEnv) -> ResolvedAgentProxy {
        if let Some(cfg) = self.agents.get(&kind) {
            match cfg.proxy.policy {
                AgentProxyPolicy::Inherit => {}
                AgentProxyPolicy::Direct => return ResolvedAgentProxy::Direct,
                AgentProxyPolicy::Custom => {
                    let url = cfg.proxy.url.trim();
                    if !url.is_empty() {
                        return ResolvedAgentProxy::Custom {
                            url: url.to_owned(),
                            no_proxy: self.proxy.no_proxy.clone(),
                        };
                    }
                }
            }
        }
        match self.proxy.mode {
            ProxyMode::System => ResolvedAgentProxy::System,
            ProxyMode::Direct => ResolvedAgentProxy::Direct,
            ProxyMode::Custom => {
                let url = self.proxy.url_for_env(env);
                if url.is_empty() {
                    ResolvedAgentProxy::System
                } else {
                    ResolvedAgentProxy::Custom {
                        url: url.to_owned(),
                        no_proxy: self.proxy.no_proxy.clone(),
                    }
                }
            }
        }
    }

    pub fn proxy_env_overlay(&self, kind: AgentKind, env: &ExecutionEnv) -> EnvOverlay {
        self.resolved_proxy(kind, env).to_env_overlay()
    }

    fn validate(&self, registry: &AgentRegistry) -> Result<()> {
        self.proxy.validate()?;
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

        let project_envs: HashMap<String, ExecutionEnv> = self
            .projects
            .read()
            .unwrap()
            .iter()
            .map(|p| (p.id.clone(), p.env.clone()))
            .collect();
        let sessions = self.sessions.read().unwrap();
        let mut same_env = Vec::new();
        let mut other_env = Vec::new();
        for runtime in sessions.values() {
            if runtime.record.agent_kind != kind || runtime.config.available_models.is_empty() {
                continue;
            }
            let matches_env = project_envs
                .get(&runtime.record.project_id)
                .is_some_and(|p_env| p_env == env);
            if matches_env {
                same_env.push(runtime.config.available_models.clone());
            } else {
                other_env.push(runtime.config.available_models.clone());
            }
        }
        drop(sessions);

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
        // Include internal projects (Bot/Wiki) so WSL CLI path changes affect them too.
        let projects: HashMap<_, _> = self
            .projects
            .read()
            .unwrap()
            .iter()
            .map(|p| (p.id.clone(), p.env.clone()))
            .collect();
        let mut current = self.agents.settings.write().unwrap();
        let binary_affected = |kind: &AgentKind, project_id: Option<&str>| {
            let old = &current.agents[kind];
            let new = &settings.agents[kind];
            let env = project_id
                .and_then(|id| projects.get(id))
                .unwrap_or(&ExecutionEnv::Local);
            old.enabled != new.enabled || old.path(env) != new.path(env)
        };
        let proxy_affected = |kind: &AgentKind, project_id: Option<&str>| {
            let env = project_id
                .and_then(|id| projects.get(id))
                .unwrap_or(&ExecutionEnv::Local);
            current.resolved_proxy(*kind, env) != settings.resolved_proxy(*kind, env)
        };
        let mut disconnect = Vec::new();
        for session in self.sessions.read().unwrap().values() {
            let bin_chg =
                binary_affected(&session.record.agent_kind, Some(&session.record.project_id));
            let proxy_chg =
                proxy_affected(&session.record.agent_kind, Some(&session.record.project_id));
            if !bin_chg && !proxy_chg {
                continue;
            }
            let in_flight = matches!(
                session.record.status,
                SessionStatus::Running
                    | SessionStatus::Connecting
                    | SessionStatus::WaitingPermission
            );
            if bin_chg {
                ensure!(
                    !in_flight,
                    "{} 有正在进行的会话，请结束后再更改接入",
                    session.record.agent_kind.name()
                );
            }
            // Disconnect idle connected sessions so the next turn reconnects with updated
            // binary or proxy settings without blocking proxy recovery when another session is busy.
            if session.connected && !in_flight {
                disconnect.push(session.record.id.clone());
            }
        }
        self.repo.save_agent_settings(&settings)?;
        self.proxy_cache.invalidate();
        self.agents
            .reports
            .write()
            .unwrap()
            .retain(|(kind, project), _| {
                !binary_affected(kind, project.as_deref())
                    && !proxy_affected(kind, project.as_deref())
            });
        self.agents
            .env_reports
            .write()
            .unwrap()
            .retain(|(kind, env), _| {
                let old = &current.agents[kind];
                let new = &settings.agents[kind];
                !(old.enabled != new.enabled
                    || old.path(env) != new.path(env)
                    || current.resolved_proxy(*kind, env) != settings.resolved_proxy(*kind, env))
            });
        self.agents
            .quotas
            .write()
            .unwrap()
            .retain(|(kind, env), _| {
                let old = &current.agents[kind];
                let new = &settings.agents[kind];
                !(old.enabled != new.enabled
                    || old.path(env) != new.path(env)
                    || current.resolved_proxy(*kind, env) != settings.resolved_proxy(*kind, env))
            });
        *current = settings;
        // Release settings write lock before disconnecting sessions (which acquires live/session locks).
        drop(current);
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

    /// Resolves a CLI binary for maintenance/cleanup (e.g. deleting a native session) without
    /// requiring the agent to still be enabled in settings.
    pub(crate) async fn binary_for_cleanup(
        &self,
        kind: AgentKind,
        env: &ExecutionEnv,
    ) -> Result<String> {
        let configured = self
            .agents
            .settings
            .read()
            .unwrap()
            .agents
            .get(&kind)
            .and_then(|c| c.path(env).map(str::to_owned));
        if let Some(path) = configured {
            return Ok(path);
        }
        env.resolve_binary(self.provider(kind).default_binary())
            .await
    }

    /// Resolves the effective proxy configuration for `(kind, env)`.
    pub fn agent_resolved_proxy(&self, kind: AgentKind, env: &ExecutionEnv) -> ResolvedAgentProxy {
        self.agents
            .settings
            .read()
            .unwrap()
            .resolved_proxy(kind, env)
    }

    /// Builds the process [`EnvOverlay`] for `(kind, env)` according to saved proxy settings.
    pub fn agent_proxy_overlay(&self, kind: AgentKind, env: &ExecutionEnv) -> EnvOverlay {
        self.agent_resolved_proxy(kind, env).to_env_overlay()
    }

    /// Builds an Agent [`Target`] pre-populated with the resolved proxy [`EnvOverlay`].
    pub(crate) fn agent_target<'a>(
        &self,
        kind: AgentKind,
        env: &'a ExecutionEnv,
        binary: &'a str,
        cwd: &'a str,
    ) -> Target<'a> {
        Target::new(env, binary, cwd).with_env_overlay(self.agent_proxy_overlay(kind, env))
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
        let initial_proxy = self.agent_resolved_proxy(kind, &env);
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
                    .probe(this.agent_target(kind, &env, &binary, &cwd), &mut report)
                    .await
            };
            match tokio::time::timeout(Duration::from_secs(30), probe).await {
                Ok(Ok(())) => (),
                Ok(Err(err)) => report.health.error = Some(err.to_string()),
                Err(_) => report.health.error = Some("探测超时，请重试".into()),
            }
            let quota_to_record = {
                // Hold settings.read() across reports/env_reports commit (matching save_agent_settings
                // lock order: settings -> reports/env_reports) to prevent stale probes from
                // overwriting a newer probe started after a CLI path or proxy change.
                let settings = this.agents.settings.read().unwrap();
                let active = &settings.agents[&kind];
                if !active.enabled
                    || active.path(&env) != config.path(&env)
                    || settings.resolved_proxy(kind, &env) != initial_proxy
                {
                    if let Some(previous) = this.agents.reports.write().unwrap().get_mut(&scope) {
                        previous.probing = false;
                    }
                    return;
                }
                let mut reports = this.agents.reports.write().unwrap();
                let Some(previous) = reports.get_mut(&scope) else {
                    return;
                };
                if report.health.signed_in == Some(true) && report.health.tier_name.is_none() {
                    report.health.tier_name = previous.health.tier_name.take();
                }
                let quota = report.quota.clone();
                *previous = report.clone();
                drop(reports);
                {
                    let mut env_reports = this.agents.env_reports.write().unwrap();
                    let env_slot = env_reports.entry((kind, env.clone())).or_default();
                    if !env_slot.probing {
                        *env_slot = report;
                    }
                }
                quota
            };
            if let Some(quota) = quota_to_record {
                this.record_quota_snapshot(kind, &env, quota);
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

        let initial_proxy = self.agent_resolved_proxy(kind, &env);
        let cached_binary = self
            .agents
            .env_reports
            .read()
            .unwrap()
            .get(&scope)
            .and_then(|r| r.health.installed.then(|| r.health.binary_path.clone()))
            .flatten()
            .or_else(|| {
                self.cached_project_report_for_env(kind, &env)
                    .and_then(|r| r.health.installed.then_some(r.health.binary_path))
                    .flatten()
            });
        let this = self.clone();
        self.runtime.spawn(async move {
            let fetch = async {
                let binary = match this.binary(kind, &env).await {
                    Ok(bin) => bin,
                    Err(err) => match cached_binary {
                        Some(bin) => bin,
                        None => return Err(err),
                    },
                };
                this.provider(kind)
                    .fetch_quota(this.agent_target(kind, &env, &binary, "."))
                    .await
            };
            let result = tokio::time::timeout(Duration::from_secs(20), fetch).await;
            let settings = this.agents.settings.read().unwrap();
            let active = &settings.agents[&kind];
            if !active.enabled
                || active.path(&env) != config.path(&env)
                || settings.resolved_proxy(kind, &env) != initial_proxy
            {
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
            let still_matches = {
                let settings = this.agents.settings.read().unwrap();
                let active = &settings.agents[&kind];
                active.enabled && active.path(&env) == config.path(&env)
            };
            if !still_matches {
                return;
            }
            let mut reports = this.agents.env_reports.write().unwrap();
            let Some(previous) = reports.get_mut(&scope) else {
                return;
            };
            let installed = report.health.installed;
            if installed && previous.health.binary_path == report.health.binary_path {
                report.health.signed_in = previous.health.signed_in;
                report.health.tier_name = previous.health.tier_name.take();
            }
            *previous = report;
            drop(reports);
            // If Settings just verified this CLI is installed while the quota cache still holds
            // a stale error (e.g. from before installation/detection), clear and retry quota so
            // Settings and Usage modal never disagree.
            let should_retry_quota = if installed {
                let mut quotas = this.agents.quotas.write().unwrap();
                if let Some(slot) = quotas.get_mut(&scope)
                    && !slot.probing
                    && slot.snapshot.is_none()
                    && slot.error.is_some()
                {
                    slot.error = None;
                    true
                } else {
                    false
                }
            } else {
                false
            };
            if should_retry_quota {
                this.refresh_quota(kind, env, true);
            }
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

    #[test]
    fn proxy_resolution_respects_global_wsl_override_and_per_agent_policy() {
        let mut settings = AgentSettings::default();
        settings.proxy.mode = ProxyMode::Custom;
        settings.proxy.url = "http://127.0.0.1:7897".into();
        settings
            .proxy
            .set_wsl_url("Ubuntu-24.04", Some("http://172.24.0.1:7897".into()));
        settings.proxy.no_proxy = ".corp.local, 127.0.0.1".into();

        let wsl_ubuntu = ExecutionEnv::Wsl {
            distro: "Ubuntu-24.04".into(),
        };
        let wsl_other = ExecutionEnv::Wsl {
            distro: "Debian".into(),
        };

        assert_eq!(
            settings.resolved_proxy(AgentKind::Agy, &ExecutionEnv::Local),
            ResolvedAgentProxy::Custom {
                url: "http://127.0.0.1:7897".into(),
                no_proxy: ".corp.local, 127.0.0.1".into(),
            }
        );
        assert_eq!(
            settings.resolved_proxy(AgentKind::Agy, &wsl_ubuntu),
            ResolvedAgentProxy::Custom {
                url: "http://172.24.0.1:7897".into(),
                no_proxy: ".corp.local, 127.0.0.1".into(),
            }
        );
        assert_eq!(
            settings.resolved_proxy(AgentKind::Agy, &wsl_other),
            ResolvedAgentProxy::Custom {
                url: "http://127.0.0.1:7897".into(),
                no_proxy: ".corp.local, 127.0.0.1".into(),
            }
        );

        let overlay = settings.proxy_env_overlay(AgentKind::Agy, &ExecutionEnv::Local);
        assert!(
            overlay
                .set
                .iter()
                .any(|(k, v)| k == "HTTPS_PROXY" && v == "http://127.0.0.1:7897")
        );
        assert!(
            overlay
                .set
                .iter()
                .any(|(k, v)| k == "NO_PROXY" && v == "localhost,127.0.0.1,::1,.corp.local")
        );

        // Per-Agent override: Direct beats global Custom; Custom beats global Direct/WSL.
        settings.agents.get_mut(&AgentKind::Codex).unwrap().proxy = AgentProxyOverride {
            policy: AgentProxyPolicy::Direct,
            url: String::new(),
        };
        assert_eq!(
            settings.resolved_proxy(AgentKind::Codex, &ExecutionEnv::Local),
            ResolvedAgentProxy::Direct
        );
        let direct_overlay = settings.proxy_env_overlay(AgentKind::Codex, &ExecutionEnv::Local);
        assert!(direct_overlay.set.is_empty());
        assert!(direct_overlay.remove.contains(&"HTTPS_PROXY".to_owned()));

        settings.agents.get_mut(&AgentKind::Codex).unwrap().proxy = AgentProxyOverride {
            policy: AgentProxyPolicy::Custom,
            url: "socks5://127.0.0.1:10808".into(),
        };
        assert_eq!(
            settings.resolved_proxy(AgentKind::Codex, &wsl_ubuntu),
            ResolvedAgentProxy::Custom {
                url: "socks5://127.0.0.1:10808".into(),
                no_proxy: ".corp.local, 127.0.0.1".into(),
            }
        );
    }

    #[test]
    fn validate_proxy_url_rejects_bad_schemes_and_whitespace() {
        assert!(validate_proxy_url("http://127.0.0.1:7897").is_ok());
        assert!(validate_proxy_url("socks5://127.0.0.1:1080").is_ok());
        assert!(validate_proxy_url("127.0.0.1:7897").is_err());
        assert!(validate_proxy_url("http://127.0.0.1:7897 extra").is_err());
        assert!(validate_proxy_url("ftp://127.0.0.1:21").is_err());
        assert!(validate_proxy_url("http://:7897").is_err());
        assert!(validate_proxy_url("http://user@").is_err());
        assert!(validate_proxy_url("http://[::1").is_err());

        assert_eq!(
            redact_proxy_url("http://alice:s3cr3t@127.0.0.1:7897"),
            "http://***@127.0.0.1:7897/"
        );
        assert_eq!(
            redact_proxy_url("http://127.0.0.1:7897"),
            "http://127.0.0.1:7897"
        );
    }
}
