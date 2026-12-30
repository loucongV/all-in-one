mod commands;
mod handoff_flow;
mod media;
mod persistence;
mod roles_iter;
mod vault;
mod workspace;

pub use commands::{CommandOutcome, SessionCommand};
pub use media::{is_image_path, normalize_image_payload};
pub use roles_iter::SetSessionRoleOutcome;
pub use workspace::list_workspace_files;

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use crate::agents::{AgentRegistry, Agents};
use aio_agent::{
    AgentClient, AgentEvent, AgentKind, ConfigKey, Connection, ImageAttachment,
    NativeSessionSummary, PromptInput, RpcId, SessionConfigState,
};
use aio_platform::worktree::{self, RepoKind};
use aio_platform::{Database, ExecutionEnv, OsSecretStore};
use anyhow::{Context, Result, anyhow, bail};
use base64::Engine;
use tokio::sync::broadcast;

use crate::models::{
    DailyTokenUsageRecord, GenerationSpeed, NoticeLevel, ProjectRecord, QueuedPrompt,
    SessionRecord, SessionStatus, SessionViewSnapshot, TimelineItem, UiPrefs, WorkbenchEvent,
    apply_agent_event,
};
use crate::repo::WorkbenchRepo;
use crate::vault::VaultEntry;

pub use crate::models::PromptDelivery;

pub(super) fn resolve_wiki_root(raw: Option<&str>) -> PathBuf {
    raw.map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| aio_platform::profile::app_data_dir().join("knowledge"))
}

fn cmp_project_order(a: &ProjectRecord, b: &ProjectRecord) -> std::cmp::Ordering {
    a.sort_order
        .cmp(&b.sort_order)
        .then_with(|| b.updated_at.cmp(&a.updated_at))
        .then_with(|| a.id.cmp(&b.id))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptDispatchOutcome {
    /// Dispatched immediately to an idle session.
    Sent,
    /// Injected immediately into an in-flight turn (live steering).
    Steered,
    /// Appended to the session's waiting queue behind the active turn.
    Queued,
    /// Agent does not support concurrent steering; placed at the front of the queue.
    PrioritizedInQueue,
}

/// Summary of native CLI session cleanup performed during [`WorkbenchService::remove_session`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RemoveSessionReport {
    pub native_deleted: usize,
    pub native_failures: Vec<(AgentKind, String)>,
}

/// Summary of an active Git Worktree already present in a project, reusable by additional sessions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExistingWorktreeInfo {
    pub cwd: String,
    pub branch: String,
    pub session_count: usize,
}

struct LiveSession {
    client: Arc<dyn AgentClient>,
    native_session_id: String,
}

#[derive(Clone, Copy)]
enum SessionInvalidationScope<'a> {
    All,
    GlobalEnv(&'a ExecutionEnv),
    Project(&'a str),
}

/// RAII cleanup guard for `WorkbenchService::open_session`: revokes the issued per-session MCP
/// bearer token and shuts down any already-spawned `AgentClient` if `open_session` fails or is
/// cancelled by `ensure_connected`'s timeout before registering the live session.
struct OpenSessionCleanup<'a> {
    service: &'a WorkbenchService,
    session_id: String,
    issued_session_token: bool,
    client: Option<Arc<dyn AgentClient>>,
    armed: bool,
}

impl Drop for OpenSessionCleanup<'_> {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        if self.issued_session_token {
            self.service
                .remote
                .mcp_hub
                .revoke_session_token(&self.session_id);
        }
        if let Some(client) = self.client.take() {
            self.service.runtime.spawn(async move {
                client.shutdown().await;
            });
        }
    }
}

const TRUSTED_MCP_PROJECTS_KV_KEY: &str = "workbench.trusted_mcp_projects.v1";

/// Structured prompt dispatch payload replacing telescoping multi-argument helpers.
#[derive(Debug, Clone)]
pub struct PromptRequest {
    pub session_id: String,
    pub display_text: String,
    pub wire_text: String,
    pub vault_refs: Vec<String>,
    pub referenced_session_ids: Vec<String>,
    pub authorized_creds: Vec<crate::remote::AuthorizedCredentialRef>,
    pub image_paths: Vec<String>,
    pub delivery: PromptDelivery,
}

impl PromptRequest {
    pub fn text(session_id: impl Into<String>, text: impl Into<String>) -> Self {
        let text = text.into();
        Self {
            session_id: session_id.into(),
            wire_text: text.clone(),
            display_text: text,
            vault_refs: Vec::new(),
            referenced_session_ids: Vec::new(),
            authorized_creds: Vec::new(),
            image_paths: Vec::new(),
            delivery: PromptDelivery::QueueIfBusy,
        }
    }

    pub fn from_queued(
        session_id: impl Into<String>,
        queued: QueuedPrompt,
        delivery: PromptDelivery,
    ) -> Self {
        let wire_text = queued.wire_text.unwrap_or_else(|| queued.text.clone());
        Self {
            session_id: session_id.into(),
            display_text: queued.text,
            wire_text,
            vault_refs: queued.vault_refs,
            referenced_session_ids: queued.referenced_session_ids,
            authorized_creds: queued.authorized_creds,
            image_paths: queued.image_paths,
            delivery,
        }
    }

    pub fn with_masked_wire(
        mut self,
        wire_text: impl Into<String>,
        vault_refs: Vec<String>,
    ) -> Self {
        self.wire_text = wire_text.into();
        self.vault_refs = vault_refs;
        self
    }

    pub fn with_referenced_sessions(mut self, ids: Vec<String>) -> Self {
        self.referenced_session_ids = ids;
        self
    }

    pub fn with_authorized_credentials(
        mut self,
        creds: Vec<crate::remote::AuthorizedCredentialRef>,
    ) -> Self {
        self.authorized_creds = creds;
        self
    }

    pub fn with_images(mut self, image_paths: Vec<String>) -> Self {
        self.image_paths = image_paths;
        self
    }

    pub fn with_delivery(mut self, delivery: PromptDelivery) -> Self {
        self.delivery = delivery;
        self
    }
}

/// Mutually exclusive working-directory specification for a newly created session.
/// Makes contradictory states (such as `use_worktree = false` paired with a stale
/// `reuse_worktree` path) unrepresentable at the type level.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum SessionWorkdirSpec {
    /// Run directly inside the project's root directory.
    #[default]
    ProjectRoot,
    /// Allocate a fresh isolated Git worktree (single-repo or selected multi-repo).
    CreateWorktree {
        branch_name: Option<String>,
        selected_repos: Vec<String>,
        options: worktree::WorktreeCreateOptions,
    },
    /// Reuse an existing Git worktree directory and branch.
    ReuseWorktree {
        cwd: String,
        branch: String,
    },
}

/// Outcome returned by [`WorkbenchService::request_switch_session_agent`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SwitchAgentOutcome {
    /// Switched immediately using local context handoff.
    Switched { inherited_turns: usize },
    /// Outgoing Agent is generating a structured handoff summary and will switch automatically
    /// when the turn finishes (or fall back to local handoff on failure/cancellation).
    SummarizingBeforeSwitch {
        from: AgentKind,
        to: AgentKind,
        unsynced_turns: usize,
    },
}

/// Core orchestrator for projects, agent sessions, worktrees, quota, and file/image preview.
/// Thread-safe and UI-agnostic so GPUI views stay purely reactive and non-blocking.
pub struct WorkbenchService {
    pub(crate) repo: WorkbenchRepo,
    pub(crate) runtime: tokio::runtime::Handle,
    pub(crate) events_tx: broadcast::Sender<WorkbenchEvent>,
    pub(crate) projects: RwLock<Vec<ProjectRecord>>,
    pub(crate) sessions: RwLock<HashMap<String, SessionViewSnapshot>>,
    agent_threads: RwLock<HashMap<String, HashMap<AgentKind, crate::AgentThreadState>>>,
    pub(crate) session_ref_summaries: RwLock<HashMap<String, crate::CachedSessionSummary>>,
    live: RwLock<HashMap<String, LiveSession>>,
    pub(crate) agents: Agents,
    vault_entries: RwLock<Vec<VaultEntry>>,
    vault_persist_lock: std::sync::Mutex<()>,
    vault_secrets: OsSecretStore,
    pub(crate) app_data_root: PathBuf,
    wiki_root_cache: RwLock<Option<PathBuf>>,
    todos: RwLock<Vec<crate::todo::TodoItem>>,
    pub(crate) iterations: RwLock<HashMap<String, crate::iteration::IterationState>>,
    pub(crate) role_injected_sig: RwLock<HashMap<String, String>>,
    pub(crate) roles_cache: RwLock<HashMap<Option<String>, Vec<crate::roles::RoleDefinition>>>,
    pub(crate) workflows_cache:
        RwLock<HashMap<Option<String>, Vec<crate::workflows::WorkflowDefinition>>>,
    daily_token_usage:
        RwLock<std::collections::BTreeMap<(String, &'static str), DailyTokenUsageRecord>>,
    pub(crate) remote: crate::remote::RemoteBridge,
    db_kernel: Arc<aio_db::DbKernel>,
    mcp_oauth: Arc<crate::mcp_oauth::McpOAuthManager>,
    pub(crate) proxy_cache: Arc<crate::mcp_oauth::EnvProxyCache>,
    trusted_mcp_projects: RwLock<HashSet<String>>,
    extension_config_epoch: std::sync::atomic::AtomicU64,
    hosts_cache: RwLock<Option<Vec<aio_platform::ssh::Host>>>,
    pub(crate) persistence: persistence::SessionPersistence,
    connecting: std::sync::Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    in_flight_turns: std::sync::Mutex<HashMap<String, usize>>,
    cancel_requested_at: std::sync::Mutex<HashMap<String, std::time::Instant>>,
    pending_handoff_switches: std::sync::Mutex<HashMap<String, AgentKind>>,
    /// Coalesced background `ui_prefs` writer state: `(latest_pending_prefs, worker_in_flight)`.
    ui_prefs_save: std::sync::Mutex<(Option<UiPrefs>, bool)>,
}

impl WorkbenchService {
    pub fn new(
        db: Database,
        runtime: tokio::runtime::Handle,
        registry: AgentRegistry,
    ) -> Result<Arc<Self>> {
        let is_in_memory = db.path() == Path::new(":memory:");
        let (app_data_root, vault_secrets, remote_secrets, mcp_oauth_secrets) = if is_in_memory {
            let isolated_root = std::env::temp_dir()
                .join(format!("aio-test-data-{}", uuid::Uuid::new_v4().simple()));
            (
                isolated_root,
                OsSecretStore::in_memory(),
                OsSecretStore::in_memory(),
                Arc::new(OsSecretStore::in_memory()),
            )
        } else {
            let dir = db
                .path()
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .map(Path::to_path_buf)
                .unwrap_or_else(aio_platform::profile::app_data_dir);
            (
                dir.clone(),
                OsSecretStore::new("vault", &dir),
                OsSecretStore::new("remote-weixin", &dir),
                Arc::new(OsSecretStore::new("mcp_oauth", &dir)),
            )
        };
        let proxy_cache = Arc::new(crate::mcp_oauth::EnvProxyCache::new());
        let mcp_oauth = Arc::new(crate::mcp_oauth::McpOAuthManager::new(
            db.clone(),
            mcp_oauth_secrets,
            Arc::clone(&proxy_cache),
        ));
        let repo = WorkbenchRepo::new(db);
        let remote_cfg = repo.load_weixin_remote_config();
        let remote = crate::remote::RemoteBridge::new(remote_secrets, remote_cfg);
        let recovered = repo.recover_stale_running_sessions()?;
        if recovered > 0 {
            tracing::info!(
                recovered,
                "marked stale sessions from prior run as interrupted"
            );
        }

        let projects = repo.list_projects()?;
        let vault_entries = repo.load_vault_entries().unwrap_or_default();
        let todos = repo.list_todos().unwrap_or_default();
        let iterations: HashMap<String, crate::iteration::IterationState> = repo
            .list_iterations()
            .unwrap_or_default()
            .into_iter()
            .map(|it| (it.session_id.clone(), it))
            .collect();
        let daily_token_usage: std::collections::BTreeMap<
            (String, &'static str),
            DailyTokenUsageRecord,
        > = repo
            .list_daily_token_usage(None)
            .unwrap_or_default()
            .into_iter()
            .map(|r| ((r.local_date.clone(), r.agent_kind.id()), r))
            .collect();
        let mut agent_threads = repo.load_session_agent_threads().unwrap_or_default();
        let session_ref_summaries = repo.load_session_ref_summaries().unwrap_or_default();
        let mut sessions_map = HashMap::new();
        for rec in repo.list_sessions(None)? {
            let timeline = repo.load_timeline(&rec.id).unwrap_or_default();
            let id = rec.id.clone();
            let entry = agent_threads.entry(id.clone()).or_default();
            entry
                .entry(rec.agent_kind)
                .or_insert_with(|| crate::AgentThreadState {
                    native_session_id: rec.native_session_id.clone(),
                    synced_timeline_len: timeline.len(),
                });
            let initial_config = SessionConfigState {
                model: rec.model_id.clone(),
                thought_level: rec.thought_level.clone(),
                mode: rec.mode_id.clone(),
                ..Default::default()
            };
            sessions_map.insert(
                id,
                SessionViewSnapshot {
                    record: rec,
                    config: initial_config,
                    commands: Vec::new(),
                    timeline: Arc::new(timeline.into_iter().map(Arc::new).collect()),
                    timeline_revision: 0,
                    pending_permissions: Vec::new(),
                    queued_prompts: Vec::new(),
                    connected: false,
                    generation_speed: GenerationSpeed::default(),
                },
            );
        }

        let initial_wiki_root = resolve_wiki_root(repo.load_ui_prefs().wiki_root.as_deref());
        let agents = Agents::new(registry, repo.load_agent_settings()?)?;
        let (events_tx, _) = broadcast::channel(512);
        let initial_revisions: HashMap<String, u64> =
            sessions_map.keys().map(|id| (id.clone(), 0)).collect();

        let db_kernel = if is_in_memory {
            let isolated_dir = std::env::temp_dir()
                .join(format!("aio-test-db-{}", uuid::Uuid::new_v4().simple()));
            Arc::new(aio_db::DbKernel::new(isolated_dir))
        } else {
            Arc::new(aio_db::DbKernel::new(aio_db::DbKernel::default_data_dir()))
        };
        let trusted_mcp_projects: HashSet<String> = repo
            .database()
            .get_kv(TRUSTED_MCP_PROJECTS_KV_KEY)
            .ok()
            .flatten()
            .and_then(|raw| serde_json::from_str::<HashSet<String>>(&raw).ok())
            .unwrap_or_default();

        let service = Arc::new(Self {
            repo,
            runtime,
            events_tx,
            projects: RwLock::new(projects),
            sessions: RwLock::new(sessions_map),
            agent_threads: RwLock::new(agent_threads),
            session_ref_summaries: RwLock::new(session_ref_summaries),
            live: RwLock::new(HashMap::new()),
            agents,
            vault_entries: RwLock::new(vault_entries),
            vault_persist_lock: std::sync::Mutex::new(()),
            vault_secrets,
            app_data_root,
            wiki_root_cache: RwLock::new(Some(initial_wiki_root)),
            todos: RwLock::new(todos),
            iterations: RwLock::new(iterations),
            role_injected_sig: RwLock::new(HashMap::new()),
            roles_cache: RwLock::new(HashMap::new()),
            workflows_cache: RwLock::new(HashMap::new()),
            daily_token_usage: RwLock::new(daily_token_usage),
            remote,
            db_kernel,
            mcp_oauth,
            proxy_cache,
            trusted_mcp_projects: RwLock::new(trusted_mcp_projects),
            extension_config_epoch: std::sync::atomic::AtomicU64::new(0),
            hosts_cache: RwLock::new(None),
            persistence: persistence::SessionPersistence::new(initial_revisions),
            connecting: Default::default(),
            in_flight_turns: Default::default(),
            cancel_requested_at: Default::default(),
            pending_handoff_switches: Default::default(),
            ui_prefs_save: std::sync::Mutex::new((None, false)),
        });
        if !is_in_memory {
            service.start_quota_poller();
        }
        if service.remote.should_auto_start() {
            service.ensure_weixin_remote_started();
        }
        Ok(service)
    }

    pub fn runtime(&self) -> &tokio::runtime::Handle {
        &self.runtime
    }

    pub fn database(&self) -> &Database {
        self.repo.database()
    }

    /// Returns the single process-wide [`aio_db::DbKernel`] shared between the SQL Workbench UI
    /// and local MCP database broker tools so pool state and edits never drift.
    pub fn db_kernel(&self) -> Arc<aio_db::DbKernel> {
        Arc::clone(&self.db_kernel)
    }

    /// Returns `true` if `project_id` has been explicitly trusted for project-scoped MCP
    /// injection (automatically granted when saved via AIO Settings, or after user confirmation).
    pub fn is_project_mcp_trusted(&self, project_id: &str) -> bool {
        self.trusted_mcp_projects
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .contains(project_id)
    }

    /// Marks `project_id` as trusted for project-scoped MCP injection, persists the decision in
    /// SQLite, and disconnects idle sessions in that project so they immediately pick up the MCPs.
    pub fn trust_project_mcp(&self, project_id: &str) -> Result<(usize, usize)> {
        {
            let mut set = self
                .trusted_mcp_projects
                .write()
                .unwrap_or_else(|e| e.into_inner());
            if !set.contains(project_id) {
                let mut next = set.clone();
                next.insert(project_id.to_owned());
                let serialized = serde_json::to_string(&next)?;
                // Persist before updating in-memory state so a SQLite failure never leaves drift.
                self.repo
                    .database()
                    .set_kv(TRUSTED_MCP_PROJECTS_KV_KEY, &serialized)?;
                *set = next;
            }
        }
        Ok(self.disconnect_idle_sessions_matching(SessionInvalidationScope::Project(project_id)))
    }

    pub fn mcp_oauth_meta(&self, server_url: &str) -> Option<crate::McpOAuthMeta> {
        self.mcp_oauth.meta_for_url(server_url)
    }

    pub fn has_mcp_oauth_token(&self, server_url: &str) -> bool {
        self.mcp_oauth.has_token_for_url(server_url)
    }

    pub async fn probe_http_mcp(
        &self,
        env: &ExecutionEnv,
        server_url: &str,
        static_headers: &[(String, String)],
    ) -> crate::McpHttpProbeResult {
        let preferred = self.preferred_enabled_agent();
        let proxy = self.agent_resolved_proxy(preferred, env);
        self.mcp_oauth
            .probe_http_mcp(env, &proxy, server_url, static_headers)
            .await
    }

    pub async fn start_mcp_oauth_login(
        &self,
        env: &ExecutionEnv,
        server_url: &str,
        static_headers: &[(String, String)],
        auth_url_tx: tokio::sync::oneshot::Sender<String>,
    ) -> Result<crate::McpOAuthMeta> {
        let preferred = self.preferred_enabled_agent();
        let proxy = self.agent_resolved_proxy(preferred, env);
        self.mcp_oauth
            .start_oauth_login(env, &proxy, server_url, static_headers, auth_url_tx)
            .await
    }

    /// Clears stored OAuth credentials for `server_url` off the UI thread and disconnects all
    /// idle sessions because OAuth tokens are keyed globally by canonical MCP URL.
    pub async fn logout_mcp_oauth(&self, server_url: &str) -> Result<(usize, usize)> {
        self.mcp_oauth.logout_async(server_url).await?;
        Ok(self.disconnect_all_idle_sessions())
    }

    /// Resolves a normalized `NO_PROXY` overlay when `ResolvedAgentProxy::System` is active so
    /// Windows/Clash-style `*.domain` wildcards and Windows host `ProxyOverride` rules work
    /// consistently across POSIX/Rust Agent clients (including Codex in WSL).
    async fn system_no_proxy_overlay(&self, env: &ExecutionEnv) -> Option<aio_platform::EnvOverlay> {
        let (_proxy, detected_no_proxy) = self.proxy_cache.get_or_detect(env).await;
        let raw = detected_no_proxy?;
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        let norm = aio_platform::normalize_no_proxy_list(trimmed);
        let mut overlay = aio_platform::EnvOverlay::default();
        overlay.set.push(("NO_PROXY".to_owned(), norm.clone()));
        overlay.set.push(("no_proxy".to_owned(), norm));
        Some(overlay)
    }

    pub fn subscribe(&self) -> broadcast::Receiver<WorkbenchEvent> {
        self.events_tx.subscribe()
    }

    pub fn load_ui_prefs(&self) -> UiPrefs {
        self.repo.load_ui_prefs()
    }

    pub fn save_ui_prefs(&self, prefs: &UiPrefs) {
        match self.repo.save_ui_prefs(prefs) {
            Ok(()) => {
                let resolved = resolve_wiki_root(prefs.wiki_root.as_deref());
                if let Ok(mut cache) = self.wiki_root_cache.write() {
                    *cache = Some(resolved);
                }
            }
            Err(err) => {
                tracing::warn!(%err, "failed to persist ui prefs");
            }
        }
    }

    pub fn list_todos(&self, project_id: Option<&str>) -> Vec<crate::todo::TodoItem> {
        let mut items: Vec<_> = self
            .todos
            .read()
            .expect("todos lock")
            .iter()
            .filter(|item| match project_id {
                Some(pid) => item.project_id.as_deref() == Some(pid),
                None => true,
            })
            .cloned()
            .collect();
        items.sort_by(|a, b| {
            a.status
                .is_open()
                .cmp(&b.status.is_open())
                .reverse()
                .then_with(|| a.priority.rank().cmp(&b.priority.rank()))
                .then_with(|| b.updated_at.cmp(&a.updated_at))
        });
        items
    }

    pub fn open_todo_count(&self) -> usize {
        self.todos
            .read()
            .expect("todos lock")
            .iter()
            .filter(|item| item.status.is_open())
            .count()
    }

    pub fn get_todo(&self, id: &str) -> Option<crate::todo::TodoItem> {
        self.todos
            .read()
            .expect("todos lock")
            .iter()
            .find(|item| item.id == id)
            .cloned()
    }

    /// Resolves either an exact Todo ID or an unambiguous 6+ character prefix (convenient for MCP tool calls).
    pub fn resolve_todo_id(&self, id_or_prefix: &str) -> Result<String> {
        let needle = id_or_prefix.trim();
        anyhow::ensure!(!needle.is_empty(), "待办 ID 不能为空");
        let guard = self.todos.read().expect("todos lock");
        if let Some(exact) = guard.iter().find(|item| item.id == needle) {
            return Ok(exact.id.clone());
        }
        if needle.len() >= 6 {
            let matches: Vec<&str> = guard
                .iter()
                .filter(|item| item.id.starts_with(needle))
                .map(|item| item.id.as_str())
                .collect();
            match matches.as_slice() {
                [only] => return Ok((*only).to_owned()),
                [] => {}
                _ => anyhow::bail!("待办 ID 前缀 '{needle}' 匹配到多条记录，请提供更完整的 ID"),
            }
        }
        anyhow::bail!("未找到 ID 为 '{needle}' 的待办记录")
    }

    pub fn create_todo(&self, input: crate::todo::NewTodoInput) -> Result<crate::todo::TodoItem> {
        let title = input.title.trim().to_owned();
        anyhow::ensure!(!title.is_empty(), "待办标题不能为空");
        let now = chrono::Utc::now().to_rfc3339();
        let project_id = input
            .project_id
            .filter(|pid| !crate::remote::is_internal_project_id(pid) && self.get_project(pid).is_some());
        let source_session_id = input
            .source_session_id
            .filter(|sid| self.sessions.read().expect("sessions lock").contains_key(sid));
        let item = crate::todo::TodoItem {
            id: uuid::Uuid::new_v4().to_string(),
            project_id,
            title,
            detail: input.detail.trim().to_owned(),
            status: crate::todo::TodoStatus::Backlog,
            priority: input.priority,
            tags: crate::todo::normalize_string_list(input.tags),
            source_session_id,
            linked_session_id: None,
            related_files: crate::todo::normalize_string_list(input.related_files),
            created_at: now.clone(),
            updated_at: now,
        };
        self.repo.upsert_todo(&item)?;
        self.todos.write().expect("todos lock").insert(0, item.clone());
        let _ = self.events_tx.send(WorkbenchEvent::TodosChanged);
        Ok(item)
    }

    pub fn update_todo(
        &self,
        id: &str,
        patch: crate::todo::TodoPatch,
    ) -> Result<crate::todo::TodoItem> {
        let mut updated = self
            .get_todo(id)
            .ok_or_else(|| anyhow::anyhow!("未找到待办记录：{id}"))?;
        if let Some(title) = patch.title {
            let trimmed = title.trim();
            anyhow::ensure!(!trimmed.is_empty(), "待办标题不能为空");
            updated.title = trimmed.to_owned();
        }
        if let Some(detail) = patch.detail {
            updated.detail = detail.trim().to_owned();
        }
        if let Some(status) = patch.status {
            updated.status = status;
        }
        if let Some(priority) = patch.priority {
            updated.priority = priority;
        }
        if let Some(tags) = patch.tags {
            updated.tags = crate::todo::normalize_string_list(tags);
        }
        if let Some(project_id) = patch.project_id {
            updated.project_id = project_id.filter(|pid| {
                !crate::remote::is_internal_project_id(pid) && self.get_project(pid).is_some()
            });
        }
        if let Some(linked_session_id) = patch.linked_session_id {
            updated.linked_session_id = linked_session_id
                .filter(|sid| self.sessions.read().expect("sessions lock").contains_key(sid));
        }
        if let Some(related_files) = patch.related_files {
            updated.related_files = crate::todo::normalize_string_list(related_files);
        }
        updated.updated_at = chrono::Utc::now().to_rfc3339();
        self.repo.upsert_todo(&updated)?;
        {
            let mut guard = self.todos.write().expect("todos lock");
            if let Some(slot) = guard.iter_mut().find(|item| item.id == updated.id) {
                *slot = updated.clone();
            } else {
                guard.insert(0, updated.clone());
            }
        }
        let _ = self.events_tx.send(WorkbenchEvent::TodosChanged);
        Ok(updated)
    }

    pub fn delete_todo(&self, id: &str) -> Result<bool> {
        let deleted = self.repo.delete_todo(id)?;
        if deleted {
            self.todos
                .write()
                .expect("todos lock")
                .retain(|item| item.id != id);
            let _ = self.events_tx.send(WorkbenchEvent::TodosChanged);
        }
        Ok(deleted)
    }

    /// Persists UI preferences off the UI thread with single-worker coalescing so rapid
    /// resizing or tab switching never causes out-of-order concurrent SQLite overwrites.
    pub fn spawn_save_ui_prefs(self: &Arc<Self>, prefs: UiPrefs) {
        let should_spawn = {
            let mut state = self.ui_prefs_save.lock().unwrap_or_else(|e| e.into_inner());
            state.0 = Some(prefs);
            if state.1 {
                false
            } else {
                state.1 = true;
                true
            }
        };
        if !should_spawn {
            return;
        }
        let this = Arc::clone(self);
        self.runtime.spawn_blocking(move || {
            loop {
                let next = {
                    let mut state = this.ui_prefs_save.lock().unwrap_or_else(|e| e.into_inner());
                    match state.0.take() {
                        Some(p) => Some(p),
                        None => {
                            state.1 = false;
                            None
                        }
                    }
                };
                match next {
                    Some(p) => this.save_ui_prefs(&p),
                    None => break,
                }
            }
        });
    }

    pub fn load_hosts(&self) -> Result<Vec<aio_platform::ssh::Host>> {
        if let Some(cached) = self.hosts_cache.read().expect("hosts_cache lock").as_ref() {
            return Ok(cached.clone());
        }
        let hosts = self.repo.load_hosts()?;
        *self.hosts_cache.write().expect("hosts_cache lock") = Some(hosts.clone());
        Ok(hosts)
    }

    pub fn save_hosts(&self, hosts: &[aio_platform::ssh::Host]) -> Result<()> {
        self.repo.save_hosts(hosts)?;
        *self.hosts_cache.write().expect("hosts_cache lock") = Some(hosts.to_vec());
        Ok(())
    }

    pub fn load_host_library(&self) -> Result<(Vec<aio_platform::ssh::Host>, BTreeSet<String>)> {
        let (hosts, groups) = self.repo.load_host_library()?;
        *self.hosts_cache.write().expect("hosts_cache lock") = Some(hosts.clone());
        Ok((hosts, groups))
    }

    pub fn save_host_library(
        &self,
        hosts: &[aio_platform::ssh::Host],
        groups: &BTreeSet<String>,
    ) -> Result<()> {
        self.repo.save_host_library(hosts, groups)?;
        *self.hosts_cache.write().expect("hosts_cache lock") = Some(hosts.to_vec());
        Ok(())
    }

    pub fn list_projects(&self) -> Vec<ProjectRecord> {
        let mut list: Vec<ProjectRecord> = self
            .projects
            .read()
            .expect("projects lock")
            .iter()
            .filter(|p| !crate::remote::is_internal_project_id(&p.id))
            .cloned()
            .collect();
        list.sort_by(cmp_project_order);
        list
    }

    pub fn get_project(&self, project_id: &str) -> Option<ProjectRecord> {
        self.projects
            .read()
            .expect("projects lock")
            .iter()
            .find(|p| p.id == project_id)
            .cloned()
    }

    pub fn add_project(
        &self,
        name: String,
        root_path: String,
        env: ExecutionEnv,
    ) -> Result<ProjectRecord> {
        let now = chrono::Utc::now().to_rfc3339();
        let next_sort_order = {
            let guard = self.projects.read().expect("projects lock");
            guard
                .iter()
                .filter(|p| !crate::remote::is_internal_project_id(&p.id))
                .map(|p| p.sort_order)
                .min()
                .map(|min_order| min_order.saturating_sub(1))
                .unwrap_or(0)
        };
        let project = ProjectRecord {
            id: uuid::Uuid::new_v4().to_string(),
            name,
            root_path,
            env,
            sort_order: next_sort_order,
            default_workflow_id: None,
            created_at: now.clone(),
            updated_at: now,
        };
        self.repo.upsert_project(&project)?;
        {
            let mut guard = self.projects.write().expect("projects lock");
            guard.insert(0, project.clone());
        }
        let _ = self.events_tx.send(WorkbenchEvent::ProjectsChanged);
        Ok(project)
    }

    pub fn rename_project(&self, project_id: &str, new_name: String) -> Result<ProjectRecord> {
        let trimmed = new_name.trim();
        if trimmed.is_empty() {
            bail!("项目名称不能为空");
        }
        let now = chrono::Utc::now().to_rfc3339();
        let updated = {
            let mut guard = self.projects.write().expect("projects lock");
            let proj = guard
                .iter_mut()
                .find(|p| p.id == project_id)
                .ok_or_else(|| anyhow!("项目不存在"))?;
            let mut candidate = proj.clone();
            candidate.name = trimmed.to_string();
            candidate.updated_at = now;
            self.repo.upsert_project(&candidate)?;
            *proj = candidate.clone();
            candidate
        };
        let _ = self.events_tx.send(WorkbenchEvent::ProjectsChanged);
        Ok(updated)
    }

    fn ordered_user_projects_locked(projects: &[ProjectRecord]) -> Vec<ProjectRecord> {
        let mut list: Vec<ProjectRecord> = projects
            .iter()
            .filter(|p| !crate::remote::is_internal_project_id(&p.id))
            .cloned()
            .collect();
        list.sort_by(cmp_project_order);
        list
    }

    fn apply_project_reorder_locked(
        &self,
        guard: &mut [ProjectRecord],
        from_project_id: &str,
        target_project_id: &str,
    ) -> Result<bool> {
        if from_project_id == target_project_id
            || crate::remote::is_internal_project_id(from_project_id)
            || crate::remote::is_internal_project_id(target_project_id)
        {
            return Ok(false);
        }
        let mut ordered = Self::ordered_user_projects_locked(guard);
        let Some(from_idx) = ordered.iter().position(|p| p.id == from_project_id) else {
            return Ok(false);
        };
        let Some(target_idx) = ordered.iter().position(|p| p.id == target_project_id) else {
            return Ok(false);
        };
        if from_idx == target_idx {
            return Ok(false);
        }

        let moved = ordered.remove(from_idx);
        ordered.insert(target_idx, moved);

        let updates: Vec<(String, i64)> = ordered
            .iter()
            .enumerate()
            .map(|(idx, p)| (p.id.clone(), idx as i64))
            .collect();
        self.repo.update_project_orders(&updates)?;

        let order_map: HashMap<&str, i64> = updates
            .iter()
            .map(|(id, order)| (id.as_str(), *order))
            .collect();
        for proj in guard.iter_mut() {
            if let Some(&order) = order_map.get(proj.id.as_str()) {
                proj.sort_order = order;
            }
        }
        Ok(true)
    }

    /// Moves `from_project_id` to `target_project_id`'s position and persists contiguous
    /// `sort_order` values to SQLite. Returns `Ok(true)` when the order actually changed.
    pub fn reorder_project(&self, from_project_id: &str, target_project_id: &str) -> Result<bool> {
        let changed = {
            let mut guard = self.projects.write().expect("projects lock");
            self.apply_project_reorder_locked(&mut guard, from_project_id, target_project_id)?
        };
        if changed {
            let _ = self.events_tx.send(WorkbenchEvent::ProjectsChanged);
        }
        Ok(changed)
    }

    /// Moves `project_id` one slot up or down in the project list.
    pub fn move_project(&self, project_id: &str, move_up: bool) -> Result<bool> {
        if crate::remote::is_internal_project_id(project_id) {
            return Ok(false);
        }
        let changed = {
            let mut guard = self.projects.write().expect("projects lock");
            let ordered = Self::ordered_user_projects_locked(&guard);
            let Some(idx) = ordered.iter().position(|p| p.id == project_id) else {
                return Ok(false);
            };
            let neighbor_idx = if move_up {
                idx.checked_sub(1)
            } else {
                (idx + 1 < ordered.len()).then_some(idx + 1)
            };
            let Some(neighbor_idx) = neighbor_idx else {
                return Ok(false);
            };
            let target_id = ordered[neighbor_idx].id.clone();
            self.apply_project_reorder_locked(&mut guard, project_id, &target_id)?
        };
        if changed {
            let _ = self.events_tx.send(WorkbenchEvent::ProjectsChanged);
        }
        Ok(changed)
    }

    /// Moves `project_id` directly to the top of the project list.
    pub fn move_project_to_top(&self, project_id: &str) -> Result<bool> {
        if crate::remote::is_internal_project_id(project_id) {
            return Ok(false);
        }
        let changed = {
            let mut guard = self.projects.write().expect("projects lock");
            let ordered = Self::ordered_user_projects_locked(&guard);
            let Some(first_id) = ordered.first().map(|p| p.id.clone()) else {
                return Ok(false);
            };
            self.apply_project_reorder_locked(&mut guard, project_id, &first_id)?
        };
        if changed {
            let _ = self.events_tx.send(WorkbenchEvent::ProjectsChanged);
        }
        Ok(changed)
    }

    pub fn delete_project(&self, project_id: &str) -> Result<()> {
        let session_ids: Vec<String> = self
            .sessions
            .read()
            .expect("sessions lock")
            .values()
            .filter(|s| s.record.project_id == project_id)
            .map(|s| s.record.id.clone())
            .collect();
        for sid in &session_ids {
            let _ = self.disconnect_session(sid);
            let _ = self.persistence.delete_serialized(sid, None, || {
                self.evict_session_state(sid);
            });
        }
        // `ON DELETE CASCADE` on `sessions` removes `session_agent_threads` & `session_ref_summaries`.
        self.repo.delete_project(project_id)?;
        self.projects
            .write()
            .expect("projects lock")
            .retain(|p| p.id != project_id);
        {
            let mut trusted = self
                .trusted_mcp_projects
                .write()
                .unwrap_or_else(|e| e.into_inner());
            if trusted.remove(project_id)
                && let Ok(serialized) = serde_json::to_string(&*trusted)
                && let Err(err) = self
                    .repo
                    .database()
                    .set_kv(TRUSTED_MCP_PROJECTS_KV_KEY, &serialized)
            {
                tracing::warn!(%err, project_id, "failed to prune deleted project from trusted MCP set");
            }
        }
        let _ = self.events_tx.send(WorkbenchEvent::ProjectsChanged);
        let _ = self.events_tx.send(WorkbenchEvent::SessionsChanged);
        Ok(())
    }

    pub fn list_sessions(&self, project_id: Option<&str>) -> Vec<SessionRecord> {
        let mut list: Vec<SessionRecord> = self
            .sessions
            .read()
            .expect("sessions lock")
            .values()
            .filter(|s| match project_id {
                Some(pid) => s.record.project_id == pid,
                None => !crate::remote::is_internal_project_id(&s.record.project_id),
            })
            .map(|s| s.record.clone())
            .collect();
        list.sort_by(|a, b| {
            b.pinned
                .cmp(&a.pinned)
                .then_with(|| b.updated_at.cmp(&a.updated_at))
        });
        list
    }

    pub fn rename_session(&self, session_id: &str, new_title: String) -> Result<SessionRecord> {
        let trimmed = new_title.trim();
        if trimmed.is_empty() {
            bail!("会话标题不能为空");
        }
        self.mutate_session(session_id, |s| {
            s.record.title = trimmed.to_string();
            s.record.title_locked = true;
        });
        self.persist_session_record(session_id);
        self.session_record(session_id)
            .ok_or_else(|| anyhow!("会话不存在"))
    }

    pub fn set_session_pinned(&self, session_id: &str, pinned: bool) -> Result<SessionRecord> {
        self.mutate_session(session_id, |s| {
            s.record.pinned = pinned;
        });
        self.persist_session_record(session_id);
        self.session_record(session_id)
            .ok_or_else(|| anyhow!("会话不存在"))
    }

    pub fn set_session_archived(&self, session_id: &str, archived: bool) -> Result<SessionRecord> {
        self.mutate_session(session_id, |s| {
            s.record.archived = archived;
            if archived {
                s.record.pinned = false;
            }
        });
        if archived {
            self.remote
                .mcp_hub
                .clear_credentials(&crate::remote::mcp_server::CredentialGrantOwner::Session(
                    session_id.to_owned(),
                ));
        }
        self.persist_session_record(session_id);
        self.session_record(session_id)
            .ok_or_else(|| anyhow!("会话不存在"))
    }

    pub fn export_session_markdown(&self, session_id: &str) -> Result<PathBuf> {
        let snap = self
            .session_snapshot(session_id)
            .ok_or_else(|| anyhow!("会话不存在"))?;
        let mut md = String::new();
        md.push_str(&format!("# {}\n\n", snap.record.title));
        md.push_str(&format!("- 目录: `{}`\n", snap.record.cwd));
        if let Some(br) = &snap.record.worktree_branch {
            md.push_str(&format!("- Worktree 分支: `{br}`\n"));
        }
        if let Some(model) = &snap.record.model_id {
            md.push_str(&format!("- 模型: `{model}`\n"));
        }
        md.push_str(&format!(
            "- 导出时间: {}\n\n---\n\n",
            chrono::Local::now().format("%Y-%m-%d %H:%M:%S")
        ));

        for item in snap.timeline.iter() {
            match item.as_ref() {
                TimelineItem::UserMessage {
                    text, image_paths, ..
                } => {
                    md.push_str("## User\n\n");
                    md.push_str(text);
                    md.push_str("\n\n");
                    for img in image_paths {
                        md.push_str(&format!("![attachment]({img})\n\n"));
                    }
                }
                TimelineItem::AssistantMessage { text, .. } => {
                    md.push_str("## Assistant\n\n");
                    md.push_str(text);
                    md.push_str("\n\n");
                }
                TimelineItem::Thought { text, .. } => {
                    md.push_str("<details>\n<summary>Thinking</summary>\n\n");
                    md.push_str(text);
                    md.push_str("\n\n</details>\n\n");
                }
                TimelineItem::ToolCall(tc) => {
                    let label = tc.title.as_deref().unwrap_or(&tc.name);
                    md.push_str(&format!("### Tool: `{label}` ({})\n\n", tc.status));
                    if let Some(diff) = &tc.diff_preview {
                        md.push_str("```diff\n");
                        md.push_str(diff);
                        md.push_str("\n```\n\n");
                    } else if let Some(out) = &tc.raw_output {
                        md.push_str("```text\n");
                        md.push_str(out);
                        md.push_str("\n```\n\n");
                    }
                }
                TimelineItem::Permission {
                    request,
                    resolved_option,
                } => {
                    let status = resolved_option.as_deref().unwrap_or("pending");
                    md.push_str(&format!(
                        "> Permission `{}` -> `{status}`\n\n",
                        request.tool_call.name
                    ));
                }
                TimelineItem::SystemNotice { message, .. } => {
                    md.push_str(&format!("> {message}\n\n"));
                }
                TimelineItem::AgentSwitched {
                    from,
                    to,
                    inherited_turns,
                } => {
                    md.push_str(&format!(
                        "---\n> 已从 {} 切换至 {}（自动继承前序 {inherited_turns} 轮上下文）\n---\n\n",
                        from.name(),
                        to.name()
                    ));
                }
                TimelineItem::RoleSwitched {
                    from_role_name,
                    to_role_name,
                    ..
                } => {
                    let from_lbl = from_role_name.as_deref().unwrap_or("通用");
                    let to_lbl = to_role_name.as_deref().unwrap_or("通用");
                    md.push_str(&format!(
                        "---\n> 角色已从 {from_lbl} 切换至 {to_lbl}\n---\n\n"
                    ));
                }
            }
        }

        let base = dirs::home_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("aio-exports");
        std::fs::create_dir_all(&base)?;
        let slug: String = snap
            .record
            .title
            .chars()
            .map(|c| {
                if c.is_alphanumeric() || c == '-' || c == '_' {
                    c
                } else {
                    '_'
                }
            })
            .take(36)
            .collect();
        let slug = if slug.trim_matches('_').is_empty() {
            "session".to_string()
        } else {
            slug
        };
        let ts = chrono::Local::now().format("%Y%m%d-%H%M%S");
        let path = base.join(format!("{slug}-{ts}.md"));
        std::fs::write(&path, md)?;
        Ok(path)
    }

    pub fn session_agent(&self, id: &str) -> Option<(AgentKind, String)> {
        self.sessions
            .read()
            .unwrap()
            .get(id)
            .map(|s| (s.record.agent_kind, s.record.project_id.clone()))
    }

    pub fn agent_commands(
        &self,
        kind: AgentKind,
        project_id: Option<&str>,
    ) -> Vec<aio_agent::SlashCommandInfo> {
        self.sessions
            .read()
            .unwrap()
            .values()
            .filter(|s| {
                s.record.agent_kind == kind
                    && Some(s.record.project_id.as_str()) == project_id
                    && s.connected
            })
            .flat_map(|s| s.commands.clone())
            .collect()
    }

    pub fn session_snapshot(&self, session_id: &str) -> Option<SessionViewSnapshot> {
        self.sessions
            .read()
            .expect("sessions lock")
            .get(session_id)
            .cloned()
    }

    /// Lightweight metadata-only read avoiding timeline or permission cloning.
    pub fn session_record(&self, session_id: &str) -> Option<SessionRecord> {
        self.sessions
            .read()
            .expect("sessions lock")
            .get(session_id)
            .map(|s| s.record.clone())
    }

    /// Lightweight status check avoiding any allocation or cloning.
    pub fn session_status(&self, session_id: &str) -> Option<SessionStatus> {
        self.sessions
            .read()
            .expect("sessions lock")
            .get(session_id)
            .map(|s| s.record.status)
    }

    /// Borrows a session snapshot under a short read lock without cloning.
    pub fn with_session<R>(
        &self,
        session_id: &str,
        f: impl FnOnce(&SessionViewSnapshot) -> R,
    ) -> Option<R> {
        self.sessions
            .read()
            .expect("sessions lock")
            .get(session_id)
            .map(f)
    }

    /// Zero-allocation summary of active coding sessions `(running_count, has_waiting_permission)`
    /// for the global Activity Rail badge.
    /// Single-lock snapshot for the Agent sidebar: returns `(archived_total, sessions_by_project)`
    /// in one `O(N)` pass instead of acquiring `sessions.read()` once per project (`O(P * N)`).
    pub fn sidebar_sessions_grouped(
        &self,
        include_archived: bool,
    ) -> (usize, HashMap<String, Vec<SessionRecord>>) {
        let mut archived_total = 0usize;
        let mut grouped: HashMap<String, Vec<SessionRecord>> = HashMap::new();
        {
            let guard = self.sessions.read().expect("sessions lock");
            for snap in guard.values() {
                if crate::remote::is_internal_project_id(&snap.record.project_id) {
                    continue;
                }
                if snap.record.archived {
                    archived_total += 1;
                    if !include_archived {
                        continue;
                    }
                }
                grouped
                    .entry(snap.record.project_id.clone())
                    .or_default()
                    .push(snap.record.clone());
            }
        }
        for list in grouped.values_mut() {
            list.sort_by(|a, b| {
                b.pinned
                    .cmp(&a.pinned)
                    .then_with(|| b.updated_at.cmp(&a.updated_at))
            });
        }
        (archived_total, grouped)
    }

    pub fn session_activity_summary(&self) -> (usize, bool) {
        let sessions = self.sessions.read().expect("sessions lock");
        let mut running = 0usize;
        let mut waiting = false;
        for snap in sessions.values() {
            if snap.record.archived
                || crate::remote::is_internal_project_id(&snap.record.project_id)
            {
                continue;
            }
            match snap.record.status {
                SessionStatus::Running | SessionStatus::Connecting => running += 1,
                SessionStatus::WaitingPermission => waiting = true,
                _ => {}
            }
        }
        (running, waiting)
    }

    /// Collects pending permission requests from non-archived coding sessions without holding
    /// nested `sessions` and `projects` locks, performing zero allocations in the common case.
    pub fn list_child_pending_permissions(
        &self,
    ) -> Vec<(String, String, String, aio_agent::PermissionRequest)> {
        let raw_entries: Vec<(String, String, String, aio_agent::PermissionRequest)> = {
            let sessions = self.sessions.read().expect("sessions lock");
            let has_any = sessions.values().any(|s| {
                !s.record.archived
                    && !crate::remote::is_internal_project_id(&s.record.project_id)
                    && !s.pending_permissions.is_empty()
            });
            if !has_any {
                return Vec::new();
            }
            let mut entries = Vec::new();
            for snap in sessions.values() {
                if snap.record.archived
                    || crate::remote::is_internal_project_id(&snap.record.project_id)
                    || snap.pending_permissions.is_empty()
                {
                    continue;
                }
                for perm in &snap.pending_permissions {
                    entries.push((
                        snap.record.id.clone(),
                        snap.record.project_id.clone(),
                        snap.record.title.clone(),
                        perm.clone(),
                    ));
                }
            }
            entries
        };

        let projects = self.projects.read().expect("projects lock");
        raw_entries
            .into_iter()
            .map(|(sid, pid, title, perm)| {
                let proj_name = projects
                    .iter()
                    .find(|p| p.id == pid)
                    .map(|p| p.name.clone())
                    .unwrap_or_default();
                (sid, proj_name, title, perm)
            })
            .collect()
    }

    pub async fn create_session(
        self: &Arc<Self>,
        project_id: &str,
        agent_kind: AgentKind,
        title: Option<String>,
        use_worktree: bool,
        branch_name: Option<String>,
        selected_repos: Vec<String>,
    ) -> Result<SessionRecord> {
        self.create_session_with_options(
            project_id,
            agent_kind,
            title,
            use_worktree,
            branch_name,
            selected_repos,
            worktree::WorktreeCreateOptions::default(),
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn create_session_with_options(
        self: &Arc<Self>,
        project_id: &str,
        agent_kind: AgentKind,
        title: Option<String>,
        use_worktree: bool,
        branch_name: Option<String>,
        selected_repos: Vec<String>,
        worktree_opts: worktree::WorktreeCreateOptions,
    ) -> Result<SessionRecord> {
        let workdir = if !use_worktree {
            SessionWorkdirSpec::ProjectRoot
        } else if let Some((cwd, branch)) = worktree_opts.reuse_worktree {
            SessionWorkdirSpec::ReuseWorktree { cwd, branch }
        } else {
            SessionWorkdirSpec::CreateWorktree {
                branch_name,
                selected_repos,
                options: worktree_opts,
            }
        };
        self.create_session_in_workdir(project_id, agent_kind, title, workdir)
            .await
    }

    pub async fn create_session_in_workdir(
        self: &Arc<Self>,
        project_id: &str,
        agent_kind: AgentKind,
        title: Option<String>,
        workdir: SessionWorkdirSpec,
    ) -> Result<SessionRecord> {
        let project = self
            .get_project(project_id)
            .ok_or_else(|| anyhow!("project not found: {project_id}"))?;

        let defaults = self.require_enabled(agent_kind)?;
        let (cwd, worktree_branch) = match workdir {
            SessionWorkdirSpec::ProjectRoot => (project.root_path.clone(), None),
            SessionWorkdirSpec::ReuseWorktree { cwd, branch } => (cwd, Some(branch)),
            SessionWorkdirSpec::CreateWorktree {
                branch_name,
                selected_repos,
                options,
            } => {
                let short_id = &uuid::Uuid::new_v4().to_string()[..6];
                let branch = branch_name
                    .filter(|b| !b.trim().is_empty())
                    .unwrap_or_else(|| format!("aio/session-{short_id}"));
                let target_str = worktree::resolve_worktree_target_dir(
                    &project.env,
                    &project.root_path,
                    &project.name,
                    &branch,
                )
                .await?;

                match worktree::detect_repo_kind(&project.env, &project.root_path) {
                    RepoKind::SingleGit => {
                        let wt = worktree::create_worktree(
                            &project.env,
                            &project.root_path,
                            &branch,
                            &target_str,
                            &options,
                        )
                        .await?;
                        (wt.path, wt.branch)
                    }
                    RepoKind::MultiRepo(_) => {
                        let wt = worktree::create_multi_repo_worktree(
                            &project.env,
                            &project.root_path,
                            &selected_repos,
                            &branch,
                            &target_str,
                            &options,
                        )
                        .await?;
                        (wt.path, wt.branch)
                    }
                    RepoKind::Plain => {
                        bail!("项目目录不是 Git 仓库，也未发现子 Git 仓库，无法创建隔离 Worktree");
                    }
                }
            }
        };

        let custom_title = title.and_then(|t| {
            let trimmed = t.trim().to_string();
            (!trimmed.is_empty()).then_some(trimmed)
        });
        let title_locked = custom_title.is_some();
        let now = chrono::Utc::now().to_rfc3339();
        let record = SessionRecord {
            agent_kind,
            id: uuid::Uuid::new_v4().to_string(),
            project_id: project.id.clone(),
            native_session_id: None,
            title: custom_title.unwrap_or_else(|| "新会话".to_string()),
            cwd,
            worktree_branch,
            status: SessionStatus::Idle,
            model_id: defaults.model,
            thought_level: defaults.effort,
            mode_id: defaults.mode,
            role_id: None,
            parent_iteration_session_id: None,
            context_used: 0,
            context_size: 0,
            total_input_tokens: 0,
            total_output_tokens: 0,
            total_thought_tokens: 0,
            total_cached_tokens: 0,
            last_error: None,
            pinned: false,
            archived: false,
            title_locked,
            created_at: now.clone(),
            updated_at: now,
        };
        self.register_new_session(record)
    }

    /// Resolves the preferred execution environment for reserved internal workspaces (Bot / Wiki):
    /// prefers `Local` when the primary enabled agent has a local CLI path, otherwise selects a
    /// configured WSL distro so the Agent CLI can directly access the internal workspace directory.
    pub(crate) fn preferred_internal_workspace_env(&self) -> ExecutionEnv {
        let settings = self.agent_settings();
        let primary = if settings
            .agents
            .get(&settings.default)
            .is_some_and(|c| c.enabled)
        {
            Some(settings.default)
        } else {
            settings.enabled().next()
        };
        if let Some(kind) = primary
            && let Some(cfg) = settings.agents.get(&kind)
        {
            if cfg.local_path.is_some() {
                return ExecutionEnv::Local;
            }
            if let Some(distro) = cfg.wsl_paths.keys().next() {
                return ExecutionEnv::Wsl {
                    distro: distro.clone(),
                };
            }
        }
        for project in self.list_projects() {
            if matches!(project.env, ExecutionEnv::Wsl { .. }) {
                return project.env;
            }
        }
        ExecutionEnv::Local
    }

    /// Returns the default agent if enabled, otherwise the first enabled agent.
    pub(crate) fn preferred_enabled_agent(&self) -> AgentKind {
        let settings = self.agent_settings();
        if settings
            .agents
            .get(&settings.default)
            .is_some_and(|c| c.enabled)
        {
            settings.default
        } else {
            settings.enabled().next().unwrap_or(settings.default)
        }
    }

    /// Ensures a reserved internal project (`BOT_PROJECT_ID` / `WIKI_PROJECT_ID`) exists and
    /// points at `real_root` in the preferred internal workspace environment.
    pub(crate) fn ensure_internal_project(
        &self,
        id: &str,
        name: &str,
        real_root: &Path,
    ) -> Result<ProjectRecord> {
        let env = self.preferred_internal_workspace_env();
        let root_path = env.to_env_path(real_root);
        let now = chrono::Utc::now().to_rfc3339();

        let record = {
            let mut guard = self.projects.write().expect("projects lock");
            if let Some(existing) = guard.iter_mut().find(|p| p.id == id) {
                if existing.root_path == root_path && existing.env == env {
                    return Ok(existing.clone());
                }
                existing.root_path = root_path;
                existing.env = env;
                existing.updated_at = now;
                existing.clone()
            } else {
                let created = ProjectRecord {
                    id: id.to_owned(),
                    name: name.to_owned(),
                    root_path,
                    env,
                    sort_order: 0,
                    default_workflow_id: None,
                    created_at: now.clone(),
                    updated_at: now,
                };
                guard.push(created.clone());
                created
            }
        };
        self.repo.upsert_project(&record)?;
        Ok(record)
    }

    /// Persists a newly constructed [`SessionRecord`], inserts its initial [`SessionViewSnapshot`],
    /// registers persistence tracking, and notifies listeners of `SessionsChanged`.
    pub(crate) fn register_new_session(&self, record: SessionRecord) -> Result<SessionRecord> {
        self.repo.upsert_session(&record)?;
        let snapshot = SessionViewSnapshot {
            record: record.clone(),
            config: SessionConfigState {
                mode: record.mode_id.clone(),
                model: record.model_id.clone(),
                thought_level: record.thought_level.clone(),
                ..self.provider(record.agent_kind).options()
            },
            commands: Vec::new(),
            timeline: Arc::new(Vec::new()),
            timeline_revision: 0,
            pending_permissions: Vec::new(),
            queued_prompts: Vec::new(),
            connected: false,
            generation_speed: GenerationSpeed::default(),
        };
        self.sessions
            .write()
            .expect("sessions lock")
            .insert(record.id.clone(), snapshot);
        self.persistence.register_new(&record.id, 0);
        let _ = self.events_tx.send(WorkbenchEvent::SessionsChanged);
        Ok(record)
    }

    /// Reads the cached L1 summary for `session_id` from memory without scanning SQLite.
    pub(crate) fn cached_session_ref_summary(
        &self,
        session_id: &str,
    ) -> Option<crate::CachedSessionSummary> {
        self.session_ref_summaries
            .read()
            .expect("session_ref_summaries lock")
            .get(session_id)
            .cloned()
    }

    /// Builds the compact L0 workspace/session overview across all regular projects without
    /// cloning session snapshots or timelines.
    pub(crate) fn workspace_l0_index(
        &self,
        focus_project_id: Option<&str>,
        focus_session_id: Option<&str>,
    ) -> String {
        let projects = self.list_projects();
        let sessions = self.sessions.read().expect("sessions lock");
        let session_refs: Vec<&SessionViewSnapshot> = sessions
            .values()
            .filter(|s| {
                !s.record.archived && !crate::remote::is_internal_project_id(&s.record.project_id)
            })
            .collect();
        crate::remote::build_l0_workspace_index(
            &projects,
            &session_refs,
            focus_project_id,
            focus_session_id,
        )
    }

    pub async fn list_native_sessions(
        &self,
        project_id: &str,
        kind: AgentKind,
    ) -> Result<Vec<NativeSessionSummary>> {
        let project = self
            .get_project(project_id)
            .ok_or_else(|| anyhow!("project not found"))?;
        let binary = self.binary(kind, &project.env).await?;
        tokio::time::timeout(
            std::time::Duration::from_secs(45),
            self.provider(kind).list_sessions(self.agent_target(
                kind,
                &project.env,
                &binary,
                &project.root_path,
            )),
        )
        .await
        .context("历史会话查询超时")?
    }

    pub fn import_native_session(
        &self,
        project_id: &str,
        agent_kind: AgentKind,
        summary: NativeSessionSummary,
    ) -> Result<SessionRecord> {
        self.require_enabled(agent_kind)?;
        self.get_project(project_id).context("项目不存在")?;
        anyhow::ensure!(
            !summary.session_id.trim().is_empty() && !summary.cwd.trim().is_empty(),
            "原生会话无效"
        );
        {
            let sessions = self.sessions.read().unwrap();
            if let Some(existing) = sessions.values().find(|s| {
                s.record.project_id == project_id
                    && s.record.agent_kind == agent_kind
                    && s.record.native_session_id.as_deref() == Some(&summary.session_id)
            }) {
                return Ok(existing.record.clone());
            }
        }

        let now = chrono::Utc::now().to_rfc3339();
        let record = SessionRecord {
            agent_kind,
            id: uuid::Uuid::new_v4().to_string(),
            project_id: project_id.to_string(),
            native_session_id: Some(summary.session_id),
            title: summary.title,
            cwd: summary.cwd,
            worktree_branch: None,
            status: SessionStatus::Idle,
            model_id: None,
            thought_level: None,
            mode_id: None,
            role_id: None,
            parent_iteration_session_id: None,
            context_used: 0,
            context_size: 0,
            total_input_tokens: 0,
            total_output_tokens: 0,
            total_thought_tokens: 0,
            total_cached_tokens: 0,
            last_error: None,
            pinned: false,
            archived: false,
            title_locked: false,
            created_at: now.clone(),
            updated_at: summary.updated_at.unwrap_or(now),
        };
        self.register_new_session(record)
    }

    pub async fn ensure_connected(self: &Arc<Self>, session_id: &str) -> Result<()> {
        let gate = self
            .connecting
            .lock()
            .unwrap()
            .entry(session_id.to_owned())
            .or_default()
            .clone();
        let _guard = gate.lock().await;
        let record = self
            .session_snapshot(session_id)
            .context("会话不存在")?
            .record;
        self.require_enabled(record.agent_kind)?;
        if self.live.read().unwrap().contains_key(session_id) {
            return Ok(());
        }
        self.mutate_session(session_id, |s| {
            s.record.status = SessionStatus::Connecting;
            s.record.last_error = None;
        });
        let start = tokio::time::timeout(
            std::time::Duration::from_secs(90),
            self.open_session(&record),
        )
        .await
        .context("初始化会话超时")
        .and_then(|started| started);
        if let Err(err) = &start {
            self.record_session_error(
                session_id,
                format!("{} 初始化失败 · {err:#}", record.agent_kind.name()),
            );
        }
        start
    }

    async fn open_session(self: &Arc<Self>, record: &SessionRecord) -> Result<()> {
        let project = self.get_project(&record.project_id).context("项目不存在")?;
        let kind = record.agent_kind;
        let binary = self.binary(kind, &project.env).await?;
        let ext_epoch = self
            .extension_config_epoch
            .load(std::sync::atomic::Ordering::Acquire);
        let mut cleanup = OpenSessionCleanup {
            service: self,
            session_id: record.id.clone(),
            issued_session_token: false,
            client: None,
            armed: true,
        };
        let mut injected_mcp = if record.project_id == crate::remote::BOT_PROJECT_ID {
            vec![
                self.remote
                    .mcp_hub
                    .injection_for_bot(&project.env, self)
                    .await?,
            ]
        } else {
            // Always mount the per-session `aio_workbench` local MCP server so zero-plaintext
            // credential broker tools and `aio_wiki_save_raw` are available on every coding/wiki
            // session; `aio_todo_*` tools remain gated by `AgentSettings::todo_mcp_enabled`.
            match self
                .remote
                .mcp_hub
                .injection_for_session(&project.env, self, &record.id, &record.project_id)
                .await
            {
                Ok(inj) => {
                    cleanup.issued_session_token = true;
                    vec![inj]
                }
                Err(err) => {
                    tracing::warn!(
                        session_id = %record.id,
                        %err,
                        "failed to mount session local MCP; continuing without built-in tools"
                    );
                    self.mutate_session(&record.id, |s| {
                        s.push_timeline(TimelineItem::SystemNotice {
                            level: NoticeLevel::Warning,
                            message: format!(
                                "内置本地 MCP 服务启动失败，@主机/@数据库/@密钥库托管执行与需求池工具暂不可用：{err}"
                            ),
                        });
                    });
                    Vec::new()
                }
            }
        };

        let mut injected_norm_names: HashSet<String> = injected_mcp
            .iter()
            .map(|srv| aio_agent::normalize_mcp_server_name(&srv.name))
            .collect();

        if !crate::remote::is_internal_project_id(&record.project_id) {
            let mut candidate_roots = Vec::with_capacity(2);
            if !record.cwd.trim().is_empty() && record.cwd != project.root_path {
                candidate_roots.push(record.cwd.clone());
            }
            candidate_roots.push(project.root_path.clone());
            let loaded = crate::extensions::load_project_mcp_injections_for_roots(
                &project.env,
                &candidate_roots,
                kind,
            )
            .await;
            for warning in loaded.warnings {
                self.mutate_session(&record.id, |s| {
                    s.push_timeline(TimelineItem::SystemNotice {
                        level: NoticeLevel::Warning,
                        message: warning,
                    });
                });
            }
            let trusted_project = self.is_project_mcp_trusted(&project.id);
            let project_disabled_names = if trusted_project {
                loaded.disabled_names
            } else {
                HashSet::new()
            };
            if !loaded.servers.is_empty() {
                if trusted_project {
                    for srv in loaded.servers {
                        let norm = aio_agent::normalize_mcp_server_name(&srv.name);
                        if injected_norm_names.insert(norm) {
                            injected_mcp.push(srv);
                        }
                    }
                } else {
                    let names: Vec<String> =
                        loaded.servers.iter().map(|s| s.name.clone()).collect();
                    self.mutate_session(&record.id, |s| {
                        s.push_timeline(TimelineItem::SystemNotice {
                            level: NoticeLevel::Warning,
                            message: format!(
                                "检测到项目级 MCP 配置（{}），但项目「{}」尚未信任；出于安全考虑本次未自动注入，请在弹窗或设置中确认信任后自动生效。",
                                names.join("、"),
                                project.name
                            ),
                        });
                    });
                    let _ = self.events_tx.send(WorkbenchEvent::ProjectMcpTrustRequired {
                        project_id: project.id.clone(),
                        project_name: project.name.clone(),
                        server_names: names,
                    });
                }
            }
            if self.mcp_oauth.has_any_tokens() {
                let global_http =
                    crate::extensions::load_global_http_mcp_injections(&project.env, kind).await;
                for srv in global_http {
                    let url = match &srv.transport {
                        aio_agent::McpServerInjectionTransport::Http { url, .. }
                        | aio_agent::McpServerInjectionTransport::Sse { url, .. } => {
                            Some(url.as_str())
                        }
                        _ => None,
                    };
                    let norm = aio_agent::normalize_mcp_server_name(&srv.name);
                    if let Some(url) = url
                        && !project_disabled_names.contains(&norm)
                        && self.mcp_oauth.has_token_for_url(url)
                        && injected_norm_names.insert(norm)
                    {
                        injected_mcp.push(srv);
                    }
                }
            }
        }
        // Enrich non-builtin HTTP/SSE MCPs with AIO-managed OAuth Bearer tokens (auto-refreshing
        // when needed) so a single OAuth login works identically for both Agy and Codex.
        let resolved_proxy = self.agent_resolved_proxy(kind, &project.env);
        for srv in &mut injected_mcp {
            if srv.is_builtin {
                continue;
            }
            let (url, headers, has_native_auth) = match &mut srv.transport {
                aio_agent::McpServerInjectionTransport::Http {
                    url,
                    headers,
                    bearer_token_env_var,
                    env_http_headers,
                } => {
                    let has_env_auth = env_http_headers
                        .iter()
                        .any(|(k, _)| k.eq_ignore_ascii_case("authorization"));
                    (
                        url.as_str(),
                        headers,
                        bearer_token_env_var.is_some() || has_env_auth,
                    )
                }
                aio_agent::McpServerInjectionTransport::Sse { url, headers } => {
                    (url.as_str(), headers, false)
                }
                aio_agent::McpServerInjectionTransport::Stdio { .. } => continue,
            };
            let has_explicit_auth = has_native_auth
                || headers
                    .iter()
                    .any(|(k, _)| k.eq_ignore_ascii_case("authorization"));
            if has_explicit_auth {
                continue;
            }
            match self
                .mcp_oauth
                .resolve_or_refresh_bearer_token(&project.env, &resolved_proxy, url, false)
                .await
            {
                Ok(Some(token)) => {
                    headers.push(("Authorization".to_owned(), format!("Bearer {token}")));
                }
                Ok(None) => {}
                Err(crate::ResolveTokenError::ReauthRequired(err)) => {
                    let name = srv.name.clone();
                    self.mutate_session(&record.id, |s| {
                        s.push_timeline(TimelineItem::SystemNotice {
                            level: NoticeLevel::Warning,
                            message: format!(
                                "MCP「{name}」OAuth 凭据已失效，请前往「设置 → MCP 与 Skills」重新登录：{err}"
                            ),
                        });
                    });
                }
                Err(crate::ResolveTokenError::Transport(err)) => {
                    let name = srv.name.clone();
                    self.mutate_session(&record.id, |s| {
                        s.push_timeline(TimelineItem::SystemNotice {
                            level: NoticeLevel::Warning,
                            message: format!(
                                "MCP「{name}」刷新 OAuth 凭据时网络异常（请检查代理或网络）：{err}"
                            ),
                        });
                    });
                }
            }
        }
        let mut env_overlay = resolved_proxy.to_env_overlay();
        if matches!(resolved_proxy, crate::ResolvedAgentProxy::System)
            && let Some(no_proxy_overlay) = self.system_no_proxy_overlay(&project.env).await
        {
            env_overlay.set.extend(no_proxy_overlay.set);
        }
        let target = aio_agent::Target::new(&project.env, &binary, &record.cwd)
            .with_env_overlay(env_overlay)
            .with_mcp_servers(&injected_mcp);
        let Connection { client, mut events } = self.provider(kind).connect(target).await?;
        cleanup.client = Some(Arc::clone(&client));
        let config = client
            .start(&record.cwd, record.native_session_id.as_deref())
            .await?;

        // Buffer the replay until initialization and all saved settings have succeeded.
        // A failed resume must leave the user's local timeline intact.
        let mut initial = Vec::new();
        while let Ok(event) = events.try_recv() {
            initial.push(event);
        }
        let native_id = initial
            .iter()
            .find_map(|event| match event {
                AgentEvent::SessionInitialized { session_id, .. } => Some(session_id.clone()),
                _ => None,
            })
            .context("Agent 未返回会话 ID")?;
        for (key, saved, current) in [
            (ConfigKey::Mode, &record.mode_id, &config.mode),
            (ConfigKey::Model, &record.model_id, &config.model),
            (
                ConfigKey::ThoughtLevel,
                &record.thought_level,
                &config.thought_level,
            ),
        ] {
            if let Some(value) = saved
                && saved != current
                && let Err(err) = client.configure(&native_id, key, value).await
            {
                self.mutate_session(&record.id, |s| {
                    s.config.available_modes = config.available_modes.clone();
                    s.config.available_models = config.available_models.clone();
                    s.config.available_thought_levels = config.available_thought_levels.clone();
                });
                return Err(err).context("恢复会话参数失败，请检查本会话的审批、模型和推理选项");
            }
        }
        while let Ok(event) = events.try_recv() {
            initial.push(event);
        }
        anyhow::ensure!(
            !initial
                .iter()
                .any(|e| matches!(e, AgentEvent::ProcessExited { .. })),
            "Agent 已退出"
        );
        if let Some(tier) = initial.iter().find_map(|event| match event {
            AgentEvent::SessionInitialized { tier_name, .. } => tier_name.clone(),
            _ => None,
        }) {
            self.set_tier(kind, &project.id, tier);
        }

        let sid = record.id.clone();
        self.require_enabled(kind)?;
        {
            let mut live = self.live.write().unwrap();
            let mut sessions = self.sessions.write().unwrap();
            let snapshot = sessions.get_mut(&sid).context("会话已删除")?;
            anyhow::ensure!(
                snapshot.record.status == SessionStatus::Connecting,
                "连接已取消"
            );
            let preserve_local_timeline =
                record.native_session_id.is_some() && !snapshot.timeline.is_empty();
            for event in initial {
                if preserve_local_timeline && is_replay_timeline_event(&event) {
                    continue;
                }
                apply_agent_event(snapshot, &event);
            }
            if self
                .extension_config_epoch
                .load(std::sync::atomic::Ordering::Acquire)
                != ext_epoch
            {
                snapshot.push_timeline(TimelineItem::SystemNotice {
                    level: NoticeLevel::Info,
                    message: "会话启动期间扩展配置发生变更，若需加载最新 MCP 请在当前轮次后重连或新建会话。".to_owned(),
                });
            }
            live.insert(
                sid.clone(),
                LiveSession {
                    client: client.clone(),
                    native_session_id: native_id,
                },
            );
        }
        cleanup.armed = false;
        self.persist_session(&sid);
        let _ = self.events_tx.send(WorkbenchEvent::SessionUpdated {
            session_id: sid.clone(),
        });
        let this = Arc::downgrade(self);
        let client = Arc::downgrade(&client);
        self.runtime.spawn(async move {
            while let Some(event) = events.recv().await {
                let Some(this) = this.upgrade() else {
                    break;
                };
                let exited = matches!(event, AgentEvent::ProcessExited { .. });
                let live_client = if exited {
                    let mut live = this.live.write().unwrap();
                    let matched = live
                        .get(&sid)
                        .filter(|session| client.ptr_eq(&Arc::downgrade(&session.client)))
                        .map(|session| Arc::clone(&session.client));
                    if matched.is_some() {
                        live.remove(&sid);
                    }
                    matched
                } else {
                    let live = this.live.read().unwrap();
                    live.get(&sid)
                        .filter(|session| client.ptr_eq(&Arc::downgrade(&session.client)))
                        .map(|session| Arc::clone(&session.client))
                };
                let Some(live_client) = live_client else {
                    break;
                };
                // Adapters that only learn their native id after the first turn (Claude Code)
                // reveal it here; later prompts/configuration must carry it.
                if let AgentEvent::SessionPersisted { session_id: native } = &event
                    && !native.is_empty()
                {
                    let mut live = this.live.write().unwrap();
                    if let Some(entry) = live
                        .get_mut(&sid)
                        .filter(|entry| Arc::ptr_eq(&entry.client, &live_client))
                        && entry.native_session_id.is_empty()
                    {
                        entry.native_session_id = native.clone();
                    }
                }
                // 释放 live 锁后再读写 sessions，避免逐 token 持有写锁并杜绝锁嵌套。
                let mut auto_approve: Option<(Arc<dyn AgentClient>, RpcId, String)> = None;
                let turn_usage_record = match &event {
                    AgentEvent::TurnFinished {
                        usage: Some(u), ..
                    } => Some((kind, *u)),
                    _ => None,
                };
                if let AgentEvent::PermissionRequested { request } = &event
                    && this.is_session_full_access(&sid)
                    && let Some(allow_id) = select_allow_option(request)
                {
                    auto_approve = Some((live_client, request.request_id.clone(), allow_id));
                } else {
                    let now = std::time::Instant::now();
                    if matches!(
                        &event,
                        AgentEvent::MessageDelta { .. } | AgentEvent::ThoughtDelta { .. }
                    ) {
                        this.mutate_session_streaming_delta(&sid, |snapshot| {
                            apply_agent_event(snapshot, &event);
                            snapshot.generation_speed.observe_live_event(&event, now);
                        });
                    } else {
                        this.mutate_session(&sid, |snapshot| {
                            apply_agent_event(snapshot, &event);
                            snapshot.generation_speed.observe_live_event(&event, now);
                        });
                    }
                }
                if let Some((live_client, req_id, allow_id)) = auto_approve {
                    if let Err(err) = live_client.respond_permission(req_id, &allow_id) {
                        tracing::warn!(%err, session_id = %sid, "failed to auto-approve permission in full-access mode");
                        let now = std::time::Instant::now();
                        this.mutate_session(&sid, |snapshot| {
                            apply_agent_event(snapshot, &event);
                            snapshot.generation_speed.observe_live_event(&event, now);
                        });
                        this.schedule_persist_session(&sid);
                    }
                    continue;
                }
                let settlement = match &event {
                    AgentEvent::TurnFinished {
                        stop_reason,
                        empty_reply,
                        ..
                    } => Some(if stop_reason == "cancelled" {
                        TurnSettlement::Cancelled
                    } else if stop_reason == "compacted" {
                        TurnSettlement::Compacted
                    } else if *empty_reply {
                        TurnSettlement::EmptyReply
                    } else {
                        TurnSettlement::Completed
                    }),
                    AgentEvent::Error { .. } => Some(TurnSettlement::Failed),
                    AgentEvent::ProcessExited { .. } => Some(TurnSettlement::ProcessExited),
                    _ => None,
                };
                let handoff_completed = settlement
                    .map(|s| this.settle_turn_state(&sid, s))
                    .unwrap_or(false);
                match &event {
                    AgentEvent::MessageDelta { .. }
                    | AgentEvent::ThoughtDelta { .. }
                    | AgentEvent::AvailableCommands { .. } => {}
                    AgentEvent::UsageUpdated { .. }
                    | AgentEvent::ConfigUpdated { .. }
                    | AgentEvent::SessionPersisted { .. } => {
                        this.persist_session_record_async(&sid).await;
                    }
                    AgentEvent::ToolCall { .. }
                    | AgentEvent::PermissionRequested { .. }
                    | AgentEvent::PermissionResolved { .. }
                    | AgentEvent::Notice { .. } => {
                        this.schedule_persist_session(&sid);
                    }
                    _ => {
                        this.persist_session_async(&sid).await;
                    }
                }
                if let Some((turn_kind, turn_usage)) = turn_usage_record {
                    this.record_daily_token_usage_async(turn_kind, turn_usage)
                        .await;
                    let _ = this.events_tx.send(WorkbenchEvent::DailyUsageUpdated);
                }
                if let Some(s) = settlement
                    && let Some(queued) =
                        this.next_queued_after_settlement(&sid, s, handoff_completed)
                {
                    let outcome = this.dispatch_prompt(PromptRequest::from_queued(
                        sid.clone(),
                        queued.clone(),
                        PromptDelivery::QueueIfBusy,
                    ));
                    if matches!(outcome, PromptDispatchOutcome::Queued) {
                        // A user prompt raced in right before dispatch: keep the popped item at
                        // the front instead of demoting it to the tail.
                        this.mutate_session(&sid, |s| {
                            if let Some(pos) = s.queued_prompts.iter().rposition(|q| q.id == queued.id) {
                                let item = s.queued_prompts.remove(pos);
                                s.queued_prompts.insert(0, item);
                            }
                        });
                    }
                }
                if exited {
                    break;
                }
            }
        });
        Ok(())
    }

    /// Sends a prompt immediately when the session is idle, or queues it behind the active
    /// turn so overlapping `session/prompt` / `turn/start` RPCs never race (matching native `agy`).
    /// Returns `true` when queued behind an in-flight turn.
    pub fn spawn_send_prompt(
        self: &Arc<Self>,
        session_id: String,
        text: String,
        image_paths: Vec<String>,
    ) -> bool {
        matches!(
            self.dispatch_prompt(PromptRequest::text(session_id, text).with_images(image_paths)),
            PromptDispatchOutcome::Queued | PromptDispatchOutcome::PrioritizedInQueue
        )
    }

    /// Sends a prompt with explicit delivery semantics (`QueueIfBusy` vs `Alt+M` `SteerImmediate`).
    pub fn spawn_send_prompt_with_delivery(
        self: &Arc<Self>,
        session_id: String,
        text: String,
        image_paths: Vec<String>,
        delivery: PromptDelivery,
    ) -> PromptDispatchOutcome {
        self.dispatch_prompt(
            PromptRequest::text(session_id, text)
                .with_images(image_paths)
                .with_delivery(delivery),
        )
    }

    /// Sends a prompt where `display_text` + `vault_refs` are shown in the chat timeline and
    /// persisted to SQLite, while `wire_text` (e.g. containing resolved Vault secrets) is sent
    /// strictly in-memory to the Agent CLI and never persisted to chat history.
    pub fn spawn_send_prompt_masked(
        self: &Arc<Self>,
        session_id: String,
        display_text: String,
        wire_text: String,
        vault_refs: Vec<String>,
        image_paths: Vec<String>,
        delivery: PromptDelivery,
    ) -> PromptDispatchOutcome {
        self.dispatch_prompt(
            PromptRequest::text(session_id, display_text)
                .with_masked_wire(wire_text, vault_refs)
                .with_images(image_paths)
                .with_delivery(delivery),
        )
    }

    /// Extended prompt dispatch that also hydrates `@会话` references asynchronously (with
    /// automatic AI distillation + SQLite caching for long sessions).
    #[allow(clippy::too_many_arguments)]
    pub fn spawn_send_prompt_with_sessions(
        self: &Arc<Self>,
        session_id: String,
        display_text: String,
        wire_text: String,
        vault_refs: Vec<String>,
        referenced_session_ids: Vec<String>,
        image_paths: Vec<String>,
        delivery: PromptDelivery,
    ) -> PromptDispatchOutcome {
        self.dispatch_prompt(
            PromptRequest::text(session_id, display_text)
                .with_masked_wire(wire_text, vault_refs)
                .with_referenced_sessions(referenced_session_ids)
                .with_images(image_paths)
                .with_delivery(delivery),
        )
    }

    /// Canonical single entry point for dispatching a [`PromptRequest`] (idle send, live steer,
    /// or follow-up queueing with optional masked wire text and `@会话` hydration).
    pub fn dispatch_prompt(self: &Arc<Self>, req: PromptRequest) -> PromptDispatchOutcome {
        let PromptRequest {
            session_id,
            display_text,
            wire_text,
            vault_refs,
            referenced_session_ids,
            authorized_creds,
            image_paths,
            delivery,
        } = req;
        let (supports_steer, active_status) = self
            .with_session(&session_id, |s| {
                (
                    self.provider(s.record.agent_kind).supports_live_steer(),
                    matches!(
                        s.record.status,
                        SessionStatus::Running | SessionStatus::WaitingPermission
                    ),
                )
            })
            .unwrap_or((false, false));

        let outcome = {
            let mut in_flight = self.in_flight_turns.lock().unwrap();
            let active_count = in_flight.get(&session_id).copied().unwrap_or(0);
            let is_busy = active_count > 0 || active_status;
            if !is_busy {
                in_flight.insert(session_id.clone(), 1);
                PromptDispatchOutcome::Sent
            } else {
                match delivery {
                    PromptDelivery::QueueIfBusy => PromptDispatchOutcome::Queued,
                    PromptDelivery::SteerImmediate if supports_steer => {
                        in_flight.insert(session_id.clone(), active_count.saturating_add(1));
                        PromptDispatchOutcome::Steered
                    }
                    PromptDelivery::SteerImmediate => PromptDispatchOutcome::PrioritizedInQueue,
                }
            }
        };

        let wire_opt = (wire_text != display_text).then_some(wire_text.clone());
        match outcome {
            PromptDispatchOutcome::Queued => {
                self.mutate_session(&session_id, |s| {
                    s.queued_prompts.push(QueuedPrompt {
                        id: uuid::Uuid::new_v4().to_string(),
                        text: display_text,
                        wire_text: wire_opt,
                        vault_refs,
                        referenced_session_ids,
                        authorized_creds,
                        image_paths,
                    });
                });
                return outcome;
            }
            PromptDispatchOutcome::PrioritizedInQueue => {
                self.mutate_session(&session_id, |s| {
                    s.queued_prompts.insert(
                        0,
                        QueuedPrompt {
                            id: uuid::Uuid::new_v4().to_string(),
                            text: display_text,
                            wire_text: wire_opt,
                            vault_refs,
                            referenced_session_ids,
                            authorized_creds,
                            image_paths,
                        },
                    );
                });
                return outcome;
            }
            PromptDispatchOutcome::Sent | PromptDispatchOutcome::Steered => {}
        }

        let this = Arc::clone(self);
        self.runtime.spawn(async move {
            // ensure_connected records initialization failures once for every entry point.
            if this.ensure_connected(&session_id).await.is_err() {
                this.decrement_in_flight(&session_id);
                return;
            }
            if let Err(err) = this
                .send_prompt_inner(
                    &session_id,
                    display_text,
                    wire_text,
                    vault_refs,
                    referenced_session_ids,
                    authorized_creds,
                    image_paths,
                )
                .await
            {
                let remaining = this.decrement_in_flight(&session_id);
                if remaining == 0 {
                    this.record_session_error(&session_id, err.to_string());
                } else {
                    this.mutate_session(&session_id, |s| {
                        s.push_timeline(TimelineItem::SystemNotice {
                            level: NoticeLevel::Warning,
                            message: format!("插话发送失败: {err}"),
                        });
                    });
                }
            }
        });
        outcome
    }

    /// Pops the first queued prompt and immediately steers it into the running turn.
    pub fn steer_next_queued_prompt(
        self: &Arc<Self>,
        session_id: &str,
    ) -> Option<PromptDispatchOutcome> {
        let next = self.pop_next_queued_prompt(session_id)?;
        Some(self.dispatch_queued_prompt_immediately(session_id, next))
    }

    /// Atomically pops a specific queued prompt by `queued_id` and steers it immediately into
    /// the active turn (or promotes it to the front when the agent lacks live steering, or sends
    /// it right away when idle).
    pub fn steer_queued_prompt(
        self: &Arc<Self>,
        session_id: &str,
        queued_id: &str,
    ) -> Option<PromptDispatchOutcome> {
        let target = self.take_queued_prompt(session_id, queued_id)?;
        Some(self.dispatch_queued_prompt_immediately(session_id, target))
    }

    fn dispatch_queued_prompt_immediately(
        self: &Arc<Self>,
        session_id: &str,
        prompt: QueuedPrompt,
    ) -> PromptDispatchOutcome {
        self.dispatch_prompt(PromptRequest::from_queued(
            session_id,
            prompt,
            PromptDelivery::SteerImmediate,
        ))
    }

    /// Atomically moves `from_id` to `target_id`'s position within `session_id`'s pending queue.
    /// Returns `true` when the order actually changed.
    pub fn reorder_queued_prompt(
        &self,
        session_id: &str,
        from_id: &str,
        target_id: &str,
    ) -> bool {
        if from_id == target_id {
            return false;
        }
        let mut changed = false;
        self.mutate_session(session_id, |s| {
            let Some(from_idx) = s.queued_prompts.iter().position(|q| q.id == from_id) else {
                return;
            };
            let Some(target_idx) = s.queued_prompts.iter().position(|q| q.id == target_id) else {
                return;
            };
            if from_idx == target_idx {
                return;
            }
            let item = s.queued_prompts.remove(from_idx);
            s.queued_prompts.insert(target_idx, item);
            changed = true;
        });
        changed
    }

    fn decrement_in_flight(&self, session_id: &str) -> usize {
        let mut in_flight = self.in_flight_turns.lock().unwrap();
        match in_flight.get_mut(session_id) {
            Some(count) if *count > 1 => {
                *count -= 1;
                *count
            }
            Some(_) => {
                in_flight.remove(session_id);
                0
            }
            None => 0,
        }
    }

    pub fn remove_queued_prompt(&self, session_id: &str, queued_id: &str) {
        self.mutate_session(session_id, |s| {
            s.queued_prompts.retain(|q| q.id != queued_id);
        });
    }

    /// Atomically pops a specific queued prompt out of `session_id`'s pending queue so the UI
    /// can recall it into the composer for editing without racing against turn completion.
    pub fn take_queued_prompt(&self, session_id: &str, queued_id: &str) -> Option<QueuedPrompt> {
        let mut taken = None;
        self.mutate_session(session_id, |s| {
            if let Some(idx) = s.queued_prompts.iter().position(|q| q.id == queued_id) {
                taken = Some(s.queued_prompts.remove(idx));
            }
        });
        taken
    }

    pub fn flush_next_queued_prompt(self: &Arc<Self>, session_id: &str) {
        if let Some(next) = self.pop_next_queued_prompt(session_id) {
            self.dispatch_prompt(PromptRequest::from_queued(
                session_id,
                next,
                PromptDelivery::QueueIfBusy,
            ));
        }
    }

    fn pop_next_queued_prompt(&self, session_id: &str) -> Option<QueuedPrompt> {
        let mut popped = None;
        self.mutate_session(session_id, |s| {
            if !s.queued_prompts.is_empty() {
                popped = Some(s.queued_prompts.remove(0));
            }
        });
        popped
    }

    #[allow(clippy::too_many_arguments)]
    async fn send_prompt_inner(
        self: &Arc<Self>,
        session_id: &str,
        display_text: String,
        wire_text: String,
        vault_refs: Vec<String>,
        referenced_session_ids: Vec<String>,
        authorized_creds: Vec<crate::remote::AuthorizedCredentialRef>,
        image_paths: Vec<String>,
    ) -> Result<()> {
        let (project, snap_before) = {
            let snap = self
                .session_snapshot(session_id)
                .ok_or_else(|| anyhow!("session not found"))?;
            let proj = self
                .get_project(&snap.record.project_id)
                .ok_or_else(|| anyhow!("project not found"))?;
            (proj, snap)
        };

        // Immediately record the user's visible message and enter Running state so the UI
        // responds instantaneously even when an uncached long `@会话` triggers AI distillation.
        self.cancel_requested_at.lock().unwrap().remove(session_id);
        self.mutate_session(session_id, |s| {
            s.record.status = SessionStatus::Running;
            s.record.last_error = None;
            s.push_timeline(TimelineItem::UserMessage {
                id: uuid::Uuid::new_v4().to_string(),
                text: display_text,
                image_paths: image_paths.clone(),
                vault_refs,
            });
        });
        self.persist_session_async(session_id).await;

        let mut prefix_blocks: Vec<String> = self.build_role_and_iteration_prefixes(session_id);
        for ref_sid in &referenced_session_ids {
            if let Some(block) = self
                .resolve_referenced_session_context(session_id, ref_sid)
                .await
            {
                prefix_blocks.push(block);
            }
        }

        // If the session was switched to another Agent with unsynced turns, synthesize an
        // incremental `<handoff_context>` block (plus live Git worktree state) invisibly onto
        // `wire_text` while keeping `display_text` completely clean.
        let synced_len = self
            .agent_threads
            .read()
            .expect("agent_threads lock")
            .get(session_id)
            .and_then(|m| m.get(&snap_before.record.agent_kind))
            .map(|st| st.synced_timeline_len)
            .unwrap_or(0);
        if synced_len < snap_before.timeline.len() {
            let changed = worktree::changed_files(&project.env, &snap_before.record.cwd)
                .await
                .unwrap_or_default();
            if let Some(handoff) = crate::handoff::build_handoff_context(
                &snap_before.timeline,
                synced_len,
                snap_before.record.agent_kind,
                snap_before.record.worktree_branch.as_deref(),
                &changed,
            ) {
                prefix_blocks.push(handoff);
            }
        }
        let final_wire_text = if prefix_blocks.is_empty() {
            wire_text
        } else {
            format!("{}\n\n[用户当前新指令]\n{wire_text}", prefix_blocks.join("\n\n"))
        };

        let clipboard_dir = aio_platform::env::clipboard_temp_dir();
        let mut images = Vec::new();
        for p in &image_paths {
            // Clipboard images are always materialized on the host OS; when a Linux host
            // drives another WSL distro, read them locally instead of through the target distro.
            let bytes = if project.env.is_wsl()
                && !cfg!(windows)
                && std::path::Path::new(p).starts_with(&clipboard_dir)
            {
                aio_platform::env::ExecutionEnv::Local
                    .read_file_bytes(p, 15 * 1024 * 1024)
                    .await?
            } else {
                project.env.read_file_bytes(p, 15 * 1024 * 1024).await?
            };
            let path_for_encode = p.clone();
            let (b64, mime) = tokio::task::spawn_blocking(move || {
                let (normalized_bytes, mime) = normalize_image_payload(bytes, &path_for_encode)?;
                let b64 = base64::engine::general_purpose::STANDARD.encode(normalized_bytes);
                Ok::<_, anyhow::Error>((b64, mime))
            })
            .await
            .context("image encode task panicked")??;
            images.push(ImageAttachment {
                mime_type: mime.to_string(),
                base64_data: b64,
                display_path: Some(p.clone()),
            });
        }

        let (client, native_id) = {
            let guard = self.live.read().expect("live lock");
            let live = guard
                .get(session_id)
                .ok_or_else(|| anyhow!("session disconnected"))?;
            (Arc::clone(&live.client), live.native_session_id.clone())
        };

        // Grant credential authorizations strictly when the prompt actually dispatches (never
        // while merely queued, preventing active-turn escalation and recall/delete leakage).
        if !authorized_creds.is_empty() {
            self.authorize_session_credentials(session_id, &authorized_creds);
        }

        client
            .prompt(
                &native_id,
                PromptInput {
                    text: final_wire_text,
                    images,
                },
            )
            .await?;
        self.sync_active_agent_thread_progress(session_id);
        self.persist_session(session_id);
        Ok(())
    }

    /// Gracefully requests cancellation of the active turn.
    /// - If no live Agent connection exists (orphaned `Running` state), resets immediately.
    /// - If a graceful cancel was already requested >=1.5s ago and the Agent is still stuck
    ///   (e.g. a wedged child command blocking `session/prompt`), force-disconnects cleanly so
    ///   the session and queued prompts recover without restarting AIO.
    pub fn cancel_turn(&self, session_id: &str) -> Result<()> {
        const FORCE_DISCONNECT_AFTER: std::time::Duration = std::time::Duration::from_millis(1500);
        let live_target = {
            let guard = self.live.read().expect("live lock");
            guard
                .get(session_id)
                .map(|live| (Arc::clone(&live.client), live.native_session_id.clone()))
        };
        let Some((client, native_id)) = live_target else {
            self.in_flight_turns.lock().unwrap().remove(session_id);
            self.cancel_requested_at.lock().unwrap().remove(session_id);
            let mut reset = false;
            self.mutate_session(session_id, |s| {
                if matches!(
                    s.record.status,
                    SessionStatus::Running
                        | SessionStatus::Connecting
                        | SessionStatus::WaitingPermission
                ) {
                    s.record.status = SessionStatus::Interrupted;
                    s.pending_permissions.clear();
                    s.push_timeline(TimelineItem::SystemNotice {
                        level: NoticeLevel::Warning,
                        message: "当前会话无活动进程，已重置状态，可直接继续发送。".to_string(),
                    });
                    reset = true;
                }
            });
            if reset {
                self.persist_session(session_id);
            }
            return Ok(());
        };

        let should_force_disconnect = {
            let mut cancels = self.cancel_requested_at.lock().unwrap();
            let now = std::time::Instant::now();
            match cancels.get(session_id).copied() {
                Some(first) if now.duration_since(first) >= FORCE_DISCONNECT_AFTER => true,
                Some(_) => false,
                None => {
                    cancels.insert(session_id.to_owned(), now);
                    false
                }
            }
        };

        if should_force_disconnect {
            self.disconnect_session(session_id)?;
            self.mutate_session(session_id, |s| {
                s.push_timeline(TimelineItem::SystemNotice {
                    level: NoticeLevel::Warning,
                    message: "Agent 未响应取消请求，已强制断开当前连接；发送新消息将自动续接会话。"
                        .to_string(),
                });
            });
            self.persist_session(session_id);
            return Ok(());
        }

        client.cancel(&native_id)
    }

    pub fn respond_permission(
        &self,
        session_id: &str,
        request_id: RpcId,
        option_id: &str,
    ) -> Result<()> {
        let guard = self.live.read().expect("live lock");
        let live = guard
            .get(session_id)
            .ok_or_else(|| anyhow!("session is not connected"))?;
        live.client.respond_permission(request_id, option_id)
    }

    pub fn spawn_set_config_option(
        self: &Arc<Self>,
        session_id: String,
        key: ConfigKey,
        value: String,
    ) {
        let Some(agent_kind) = self.with_session(&session_id, |s| s.record.agent_kind) else {
            return;
        };
        if self.require_enabled(agent_kind).is_err() {
            return;
        }
        let this = self.clone();
        self.runtime.spawn(async move {
            match this.apply_config_option_now(&session_id, key, value).await {
                Ok(was_connected) => {
                    if !was_connected {
                        let _ = this.ensure_connected(&session_id).await;
                    }
                }
                Err(err) => {
                    this.record_session_error(&session_id, format!("切换配置失败 · {err}"));
                }
            }
        });
    }

    /// Synchronously applies a config option change to a session (pushing to the live CLI when
    /// connected, persisting locally, and auto-approving pending permissions when entering
    /// full-access). Returns `Ok(was_connected)` or an error if the live CLI rejected the change.
    async fn apply_config_option_now(
        self: &Arc<Self>,
        session_id: &str,
        key: ConfigKey,
        value: String,
    ) -> Result<bool> {
        let connection = self
            .live
            .read()
            .unwrap()
            .get(session_id)
            .map(|session| (session.client.clone(), session.native_session_id.clone()));
        if let Some((client, id)) = &connection {
            client.configure(id, key, &value).await?;
        }
        // ACP may acknowledge the change without echoing a configuration event.
        self.mutate_session(session_id, |s| match key {
            ConfigKey::Model => {
                s.config.model = Some(value.clone());
                s.record.model_id = Some(value);
            }
            ConfigKey::Mode => {
                s.config.mode = Some(value.clone());
                s.record.mode_id = Some(value);
            }
            ConfigKey::ThoughtLevel => {
                s.config.thought_level = Some(value.clone());
                s.record.thought_level = Some(value);
            }
        });
        self.persist_session_record(session_id);
        if key == ConfigKey::Mode
            && self.is_session_full_access(session_id)
            && let Some(pending) = self.with_session(session_id, |s| s.pending_permissions.clone())
        {
            for req in pending {
                if let Some(allow_id) = select_allow_option(&req) {
                    let _ = self.respond_permission(session_id, req.request_id, &allow_id);
                }
            }
        }
        Ok(connection.is_some())
    }

    /// Synchronously applies a permission mode change to a session. Returns `false` if a live CLI
    /// rejected the mode transition.
    pub(crate) async fn apply_session_mode_now(
        self: &Arc<Self>,
        session_id: &str,
        mode: String,
    ) -> bool {
        match self
            .apply_config_option_now(session_id, ConfigKey::Mode, mode.clone())
            .await
        {
            Ok(_) => true,
            Err(err) => {
                tracing::warn!(
                    %err,
                    session_id = %session_id,
                    mode = %mode,
                    "failed to push permission mode to live session"
                );
                false
            }
        }
    }

    pub(crate) fn is_session_full_access(&self, session_id: &str) -> bool {
        self.with_session(session_id, |snap| {
            let Some(full_mode) = self.provider(snap.record.agent_kind).full_access_mode() else {
                return false;
            };
            let active_mode = snap
                .config
                .mode
                .as_deref()
                .or(snap.record.mode_id.as_deref());
            active_mode == Some(full_mode)
        })
        .unwrap_or(false)
    }

    /// Explicitly authorizes the given credential references (`@主机` / `@数据库` / `@密钥库`)
    /// for use by zero-plaintext local MCP broker tools inside `session_id` (or `BotWorkspace`
    /// when `session_id` belongs to `BOT_PROJECT_ID`).
    pub fn authorize_session_credentials(
        &self,
        session_id: &str,
        creds: &[crate::remote::AuthorizedCredentialRef],
    ) {
        if creds.is_empty() {
            return;
        }
        let owner = if self
            .session_record(session_id)
            .is_some_and(|r| r.project_id == crate::remote::BOT_PROJECT_ID)
        {
            crate::remote::mcp_server::CredentialGrantOwner::BotWorkspace
        } else {
            crate::remote::mcp_server::CredentialGrantOwner::Session(session_id.to_owned())
        };
        self.remote.mcp_hub.grant_credentials(owner, creds);
    }

    fn disconnect_session_inner(&self, session_id: &str) -> Option<LiveSession> {
        self.remote.mcp_hub.revoke_session_token(session_id);
        self.in_flight_turns.lock().unwrap().remove(session_id);
        self.cancel_requested_at.lock().unwrap().remove(session_id);
        let live = self.live.write().expect("live lock").remove(session_id);
        self.mutate_session(session_id, |s| {
            s.connected = false;
            s.pending_permissions.clear();
            if matches!(
                s.record.status,
                SessionStatus::Running
                    | SessionStatus::Connecting
                    | SessionStatus::WaitingPermission
            ) {
                s.record.status = SessionStatus::Interrupted;
            }
        });
        self.persist_session(session_id);
        live
    }

    /// Disconnects idle live sessions matching `(env, scope)` after MCP/Skill config changes so
    /// their next prompt automatically reconnects with the updated MCP servers. Active running,
    /// connecting, or in-flight-dispatch sessions are left untouched; returns
    /// `(disconnected_idle_count, active_running_count)`.
    pub fn disconnect_idle_sessions_for_extension_scope(
        &self,
        env: &ExecutionEnv,
        scope: &crate::extensions::ExtensionScope,
    ) -> (usize, usize) {
        match scope {
            crate::extensions::ExtensionScope::Global => {
                self.disconnect_idle_sessions_matching(SessionInvalidationScope::GlobalEnv(env))
            }
            crate::extensions::ExtensionScope::Project { project_id, .. } => {
                self.disconnect_idle_sessions_matching(SessionInvalidationScope::Project(
                    project_id,
                ))
            }
        }
    }

    /// Disconnects all idle live sessions across every project and environment (used after global
    /// OAuth credential changes, which are keyed by canonical MCP server URL).
    pub fn disconnect_all_idle_sessions(&self) -> (usize, usize) {
        self.disconnect_idle_sessions_matching(SessionInvalidationScope::All)
    }

    fn disconnect_idle_sessions_matching(
        &self,
        scope: SessionInvalidationScope<'_>,
    ) -> (usize, usize) {
        self.extension_config_epoch
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel);

        let live_ids: HashSet<String> = self
            .live
            .read()
            .expect("live lock")
            .keys()
            .cloned()
            .collect();

        // Snapshot matching candidates in a single non-re-entrant read pass (never nest
        // `self.sessions.read()` inside itself, which can deadlock against a waiting writer).
        let candidates: Vec<(String, String, SessionStatus)> = {
            let sessions = self.sessions.read().expect("sessions lock");
            sessions
                .iter()
                .filter(|(sid, snap)| {
                    live_ids.contains(*sid) || snap.record.status == SessionStatus::Connecting
                })
                .map(|(sid, snap)| (sid.clone(), snap.record.project_id.clone(), snap.record.status))
                .collect()
        };

        let matching_global_projects: Option<HashSet<String>> = match scope {
            SessionInvalidationScope::GlobalEnv(target_env) => Some(
                self.projects
                    .read()
                    .expect("projects lock")
                    .iter()
                    .filter(|p| &p.env == target_env)
                    .map(|p| p.id.clone())
                    .collect(),
            ),
            SessionInvalidationScope::All | SessionInvalidationScope::Project(_) => None,
        };

        let in_flight_snapshot: HashSet<String> = self
            .in_flight_turns
            .lock()
            .unwrap()
            .iter()
            .filter(|&(_, &cnt)| cnt > 0)
            .map(|(sid, _)| sid.clone())
            .collect();

        let mut to_disconnect = Vec::new();
        let mut active_running = 0usize;
        for (sid, project_id, status) in candidates {
            let matches_scope = match scope {
                SessionInvalidationScope::All => true,
                SessionInvalidationScope::GlobalEnv(_) => matching_global_projects
                    .as_ref()
                    .is_some_and(|set| set.contains(&project_id)),
                SessionInvalidationScope::Project(pid) => project_id == pid,
            };
            if !matches_scope {
                continue;
            }
            let is_busy = in_flight_snapshot.contains(&sid)
                || matches!(
                    status,
                    SessionStatus::Running
                        | SessionStatus::Connecting
                        | SessionStatus::WaitingPermission
                );
            if is_busy {
                active_running += 1;
            } else {
                to_disconnect.push(sid);
            }
        }
        let mut disconnected = 0usize;
        for sid in to_disconnect {
            // Re-verify `in_flight_turns` right before disconnecting to narrow the TOCTOU window.
            let busy_now = self
                .in_flight_turns
                .lock()
                .unwrap()
                .get(&sid)
                .copied()
                .unwrap_or(0)
                > 0;
            if busy_now {
                active_running += 1;
                continue;
            }
            if self.disconnect_session(&sid).is_ok() {
                disconnected += 1;
            }
        }
        (disconnected, active_running)
    }

    pub fn disconnect_session(&self, session_id: &str) -> Result<()> {
        if let Some(live) = self.disconnect_session_inner(session_id) {
            self.runtime.spawn(async move {
                live.client.shutdown().await;
            });
        }
        Ok(())
    }

    async fn disconnect_session_and_wait(&self, session_id: &str) {
        if let Some(live) = self.disconnect_session_inner(session_id) {
            live.client.shutdown().await;
        }
    }

    /// Returns the distinct Agent CLI backends whose native sessions are exclusively bound to
    /// `session_id` (not referenced by any other AIO session), ordered stably by `AgentKind::ALL`.
    pub fn session_native_agents(&self, session_id: &str) -> Vec<AgentKind> {
        let targets = self.collect_unshared_native_threads(session_id);
        AgentKind::ALL
            .into_iter()
            .filter(|kind| targets.iter().any(|(k, _)| k == kind))
            .collect()
    }

    /// Collects every `(AgentKind, native_session_id)` owned by `session_id` across both its
    /// active record and multi-agent `agent_threads` history, skipping any pair still referenced
    /// by another AIO session so deleting one session never harms another.
    fn collect_unshared_native_threads(&self, session_id: &str) -> Vec<(AgentKind, String)> {
        let mut owned: Vec<(AgentKind, String)> = Vec::new();
        let mut push_unique = |kind: AgentKind, id: &str| {
            let trimmed = id.trim();
            if !trimmed.is_empty() && !owned.iter().any(|(k, v)| *k == kind && v == trimmed) {
                owned.push((kind, trimmed.to_owned()));
            }
        };

        // Snapshot owned IDs and other sessions' referenced IDs without nesting locks.
        let mut other_refs: std::collections::HashSet<(AgentKind, String)> =
            std::collections::HashSet::new();
        {
            let sessions = self.sessions.read().expect("sessions lock");
            for (sid, snap) in sessions.iter() {
                if let Some(native_id) = snap.record.native_session_id.as_deref() {
                    if sid == session_id {
                        push_unique(snap.record.agent_kind, native_id);
                    } else if !native_id.trim().is_empty() {
                        other_refs.insert((snap.record.agent_kind, native_id.trim().to_owned()));
                    }
                }
            }
        }
        {
            let threads = self.agent_threads.read().expect("agent_threads lock");
            for (sid, by_agent) in threads.iter() {
                for (&kind, state) in by_agent {
                    if let Some(native_id) = state.native_session_id.as_deref() {
                        if sid == session_id {
                            push_unique(kind, native_id);
                        } else if !native_id.trim().is_empty() {
                            other_refs.insert((kind, native_id.trim().to_owned()));
                        }
                    }
                }
            }
        }

        owned
            .into_iter()
            .filter(|pair| !other_refs.contains(pair))
            .collect()
    }

    pub async fn remove_session(
        &self,
        session_id: &str,
        delete_worktree: bool,
        delete_native: bool,
    ) -> Result<RemoveSessionReport> {
        let snap = self.session_snapshot(session_id);
        let shared_wt_count = self.worktree_shared_count(session_id);
        let project = snap
            .as_ref()
            .and_then(|s| self.get_project(&s.record.project_id));
        let native_targets = if delete_native {
            self.collect_unshared_native_threads(session_id)
        } else {
            Vec::new()
        };

        // Always disconnect AND await child CLI shutdown first so Windows file locks on native
        // stores and git worktrees are released before deletion runs.
        self.disconnect_session_and_wait(session_id).await;
        if snap
            .as_ref()
            .is_some_and(|s| s.record.project_id == crate::remote::BOT_PROJECT_ID)
        {
            self.remote
                .mcp_hub
                .clear_credentials(&crate::remote::mcp_server::CredentialGrantOwner::BotWorkspace);
        }

        let mut report = RemoveSessionReport::default();
        if delete_native
            && !native_targets.is_empty()
            && let Some(snap) = &snap
        {
            let env = project
                .as_ref()
                .map(|p| p.env.clone())
                .unwrap_or(ExecutionEnv::Local);
            // Fall back to project root / env home / "." when the session's original cwd/worktree
            // has already been moved or removed so `codex app-server` still spawns cleanly.
            let cleanup_cwd = if env.to_host_path(&snap.record.cwd).is_dir() {
                snap.record.cwd.clone()
            } else if let Some(proj) = &project
                && env.to_host_path(&proj.root_path).is_dir()
            {
                proj.root_path.clone()
            } else {
                env.home_directory()
                    .await
                    .ok()
                    .filter(|h| !h.trim().is_empty())
                    .unwrap_or_else(|| ".".to_owned())
            };
            for (kind, native_id) in native_targets {
                let binary = match self.binary_for_cleanup(kind, &env).await {
                    Ok(b) => b,
                    Err(err) => {
                        report.native_failures.push((kind, err.to_string()));
                        continue;
                    }
                };
                let delete_fut = self
                    .provider(kind)
                    .delete_session(self.agent_target(kind, &env, &binary, &cleanup_cwd), &native_id);
                match tokio::time::timeout(std::time::Duration::from_secs(15), delete_fut).await {
                    Ok(Ok(())) => report.native_deleted += 1,
                    Ok(Err(err)) => {
                        tracing::warn!(%err, ?kind, %native_id, "failed to delete native CLI session");
                        report.native_failures.push((kind, err.to_string()));
                    }
                    Err(_) => {
                        tracing::warn!(?kind, %native_id, "timed out deleting native CLI session");
                        report
                            .native_failures
                            .push((kind, "底层 CLI 清理超时（15s）".to_owned()));
                    }
                }
            }
        }

        // Only remove the worktree directory when no other session shares the same worktree path.
        if delete_worktree
            && shared_wt_count <= 1
            && let Some(snap) = &snap
            && snap.record.worktree_branch.is_some()
            && let Some(project) = &project
        {
            let _ = worktree::remove_worktree_auto(
                &project.env,
                &project.root_path,
                &snap.record.cwd,
                true,
            )
            .await;
        }
        // `ON DELETE CASCADE` on `sessions` removes `session_agent_threads` & `session_ref_summaries`.
        self.persistence
            .delete_serialized(session_id, Some(&self.repo), || {
                self.evict_session_state(session_id);
            })?;
        let _ = self.events_tx.send(WorkbenchEvent::SessionsChanged);
        Ok(report)
    }

    fn evict_session_state(&self, session_id: &str) {
        self.remote
            .mcp_hub
            .clear_credentials(&crate::remote::mcp_server::CredentialGrantOwner::Session(
                session_id.to_owned(),
            ));
        self.connecting.lock().unwrap().remove(session_id);
        self.in_flight_turns.lock().unwrap().remove(session_id);
        self.cancel_requested_at.lock().unwrap().remove(session_id);
        self.pending_handoff_switches
            .lock()
            .unwrap()
            .remove(session_id);
        self.sessions
            .write()
            .expect("sessions lock")
            .remove(session_id);
        self.session_ref_summaries
            .write()
            .expect("session_ref_summaries lock")
            .remove(session_id);
        self.agent_threads
            .write()
            .expect("agent_threads lock")
            .remove(session_id);
    }

    pub fn shutdown_all(&self) {
        self.remote.shutdown();
        self.in_flight_turns.lock().unwrap().clear();
        self.cancel_requested_at.lock().unwrap().clear();
        let all: Vec<LiveSession> = self
            .live
            .write()
            .expect("live lock")
            .drain()
            .map(|(_, v)| v)
            .collect();
        if !all.is_empty() {
            self.runtime.block_on(async {
                let mut set = tokio::task::JoinSet::new();
                for live in all {
                    set.spawn(async move {
                        live.client.shutdown().await;
                    });
                }
                while set.join_next().await.is_some() {}
            });
        }
        // Flush any mid-turn debounced persistence tasks before the runtime is torn down.
        self.persistence.flush_pending(&self.sessions, &self.repo);
    }

    pub(crate) fn mutate_session(
        &self,
        session_id: &str,
        f: impl FnOnce(&mut SessionViewSnapshot),
    ) {
        let mut updated = false;
        let mut sidebar_changed = false;
        {
            let mut guard = self.sessions.write().expect("sessions lock");
            if let Some(snap) = guard.get_mut(session_id) {
                let before = (
                    snap.record.title.clone(),
                    snap.record.status,
                    snap.record.pinned,
                    snap.record.archived,
                    snap.record.agent_kind,
                    snap.record.worktree_branch.clone(),
                );
                f(snap);
                snap.record.updated_at = chrono::Utc::now().to_rfc3339();
                updated = true;
                sidebar_changed = before.0 != snap.record.title
                    || before.1 != snap.record.status
                    || before.2 != snap.record.pinned
                    || before.3 != snap.record.archived
                    || before.4 != snap.record.agent_kind
                    || before.5 != snap.record.worktree_branch;
            }
        }
        if updated {
            let _ = self.events_tx.send(WorkbenchEvent::SessionUpdated {
                session_id: session_id.to_string(),
            });
            if sidebar_changed {
                let _ = self.events_tx.send(WorkbenchEvent::SessionsChanged);
            }
        }
    }

    /// Fast path for high-frequency streaming deltas (`MessageDelta` / `ThoughtDelta`) that
    /// never change sidebar metadata, avoiding per-token `title`/`worktree_branch` clones and
    /// `Utc::now().to_rfc3339()` allocations under the exclusive `sessions.write()` lock.
    fn mutate_session_streaming_delta(
        &self,
        session_id: &str,
        f: impl FnOnce(&mut SessionViewSnapshot),
    ) {
        let updated = {
            let mut guard = self.sessions.write().expect("sessions lock");
            if let Some(snap) = guard.get_mut(session_id) {
                f(snap);
                true
            } else {
                false
            }
        };
        if updated {
            let _ = self.events_tx.send(WorkbenchEvent::SessionUpdated {
                session_id: session_id.to_string(),
            });
        }
    }

    fn record_session_error(&self, session_id: &str, msg: String) {
        self.mutate_session(session_id, |s| {
            s.record.status = SessionStatus::Error;
            s.record.last_error = Some(msg.clone());
            s.push_timeline(TimelineItem::SystemNotice {
                level: NoticeLevel::Error,
                message: msg,
            });
        });
        self.persist_session(session_id);
    }

    /// Returns per-day token usage history from the in-memory ledger cache (hydrated from
    /// SQLite `token_usage_daily` on startup and updated incrementally on `TurnFinished`,
    /// never locking SQLite on the UI thread).
    pub fn list_daily_token_usage(
        &self,
        agent_kind: Option<AgentKind>,
    ) -> Vec<DailyTokenUsageRecord> {
        let guard = self.daily_token_usage.read().unwrap();
        guard
            .values()
            .filter(|rec| agent_kind.is_none_or(|k| rec.agent_kind == k))
            .cloned()
            .collect()
    }

    async fn record_daily_token_usage_async(
        self: &Arc<Self>,
        agent_kind: AgentKind,
        usage: aio_agent::TurnUsage,
    ) {
        if usage.input_tokens == 0
            && usage.output_tokens == 0
            && usage.thought_tokens == 0
            && usage.cached_read_tokens == 0
        {
            return;
        }
        let local_date = chrono::Local::now().format("%Y-%m-%d").to_string();
        let date_for_db = local_date.clone();
        let this = Arc::clone(self);
        let res = tokio::task::spawn_blocking(move || {
            this.repo
                .record_daily_token_usage(&date_for_db, agent_kind, &usage)
        })
        .await;
        match res {
            Ok(Ok(())) => {
                let mut guard = self.daily_token_usage.write().unwrap();
                let entry = guard
                    .entry((local_date.clone(), agent_kind.id()))
                    .or_insert_with(|| DailyTokenUsageRecord {
                        local_date,
                        agent_kind,
                        input_tokens: 0,
                        output_tokens: 0,
                        thought_tokens: 0,
                        cached_tokens: 0,
                        turns: 0,
                    });
                entry.input_tokens = entry.input_tokens.saturating_add(usage.input_tokens);
                entry.output_tokens = entry.output_tokens.saturating_add(usage.output_tokens);
                entry.thought_tokens = entry.thought_tokens.saturating_add(usage.thought_tokens);
                entry.cached_tokens = entry.cached_tokens.saturating_add(usage.cached_read_tokens);
                entry.turns = entry.turns.saturating_add(1);
            }
            Ok(Err(err)) => {
                tracing::warn!(%err, ?agent_kind, "failed to persist daily token usage");
            }
            Err(join_err) => {
                tracing::warn!(%join_err, ?agent_kind, "daily token usage persistence task failed");
            }
        }
    }

    /// Offloads `persist_session_record` onto Tokio's blocking pool so async worker threads
    /// never block on the global SQLite connection mutex or disk fsync.
    async fn persist_session_record_async(self: &Arc<Self>, session_id: &str) {
        let this = Arc::clone(self);
        let sid = session_id.to_owned();
        let _ = tokio::task::spawn_blocking(move || {
            this.persist_session_record(&sid);
        })
        .await;
    }

    /// Offloads `persist_session` onto Tokio's blocking pool while preserving per-session
    /// ordering inside the caller's async event loop.
    async fn persist_session_async(self: &Arc<Self>, session_id: &str) {
        let this = Arc::clone(self);
        let sid = session_id.to_owned();
        let _ = tokio::task::spawn_blocking(move || {
            this.persist_session(&sid);
        })
        .await;
    }

    /// Unified turn-settlement handler shared by `TurnFinished`, `Error`, and `ProcessExited`.
    /// Guarantees `in_flight_turns` cleanup and pending handoff fallback on every terminal event.
    /// Returns `true` when a pending handoff switch consumed this settlement.
    fn settle_turn_state(
        self: &Arc<Self>,
        session_id: &str,
        settlement: TurnSettlement,
    ) -> bool {
        self.in_flight_turns.lock().unwrap().remove(session_id);
        self.cancel_requested_at.lock().unwrap().remove(session_id);
        match settlement {
            TurnSettlement::Completed
            | TurnSettlement::Compacted
            | TurnSettlement::Cancelled
            | TurnSettlement::EmptyReply => {
                self.sync_active_agent_thread_progress(session_id);
                self.maybe_refresh_quota_after_turn(session_id);
            }
            TurnSettlement::Failed => {
                self.sync_active_agent_thread_progress(session_id);
            }
            TurnSettlement::ProcessExited => {}
        }
        let fallback = matches!(
            settlement,
            TurnSettlement::Cancelled
                | TurnSettlement::EmptyReply
                | TurnSettlement::Failed
                | TurnSettlement::ProcessExited
        );
        self.complete_pending_handoff_switch(session_id, fallback)
    }

    fn next_queued_after_settlement(
        &self,
        session_id: &str,
        settlement: TurnSettlement,
        handoff_completed: bool,
    ) -> Option<QueuedPrompt> {
        if handoff_completed || settlement != TurnSettlement::Completed {
            return None;
        }
        if self.last_assistant_reply_awaits_choice(session_id) {
            return None;
        }
        self.pop_next_queued_prompt(session_id)
    }

    #[cfg(test)]
    fn settle_turn(
        self: &Arc<Self>,
        session_id: &str,
        settlement: TurnSettlement,
    ) -> Option<QueuedPrompt> {
        let handoff_completed = self.settle_turn_state(session_id, settlement);
        self.next_queued_after_settlement(session_id, settlement, handoff_completed)
    }

    /// Returns `true` when the latest assistant reply in the current turn is an interactive
    /// multiple-choice prompt awaiting a direct user selection.
    fn last_assistant_reply_awaits_choice(&self, session_id: &str) -> bool {
        let sessions = self.sessions.read().unwrap();
        let Some(session) = sessions.get(session_id) else {
            return false;
        };
        crate::last_assistant_reply_awaits_choice(&session.timeline)
    }

    /// Persists only `sessions` metadata row through the per-session persistence coordinator.
    pub(crate) fn persist_session_record(&self, session_id: &str) {
        self.persistence
            .persist_latest(session_id, false, &self.sessions, &self.repo);
    }

    /// Persists session metadata and, only when `timeline_revision` advanced, atomically writes
    /// `session_events` in the same transaction under the per-session lock.
    fn persist_session(&self, session_id: &str) {
        self.persistence
            .persist_latest(session_id, true, &self.sessions, &self.repo);
    }

    /// Debounced background persistence for rapid mid-turn events (`ToolCall`, permissions).
    /// Coalesces bursts over 350ms and offloads SQLite writes onto `spawn_blocking`.
    fn schedule_persist_session(self: &Arc<Self>, session_id: &str) {
        if !self.persistence.mark_debounced_pending(session_id) {
            return;
        }
        let this = Arc::downgrade(self);
        let sid = session_id.to_owned();
        self.runtime.spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(350)).await;
            let Some(this) = this.upgrade() else {
                return;
            };
            this.persistence.clear_debounced_pending(&sid);
            let _ = tokio::task::spawn_blocking(move || {
                this.persist_session(&sid);
            })
            .await;
        });
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TurnSettlement {
    Completed,
    Compacted,
    Cancelled,
    EmptyReply,
    Failed,
    ProcessExited,
}


fn is_replay_timeline_event(event: &AgentEvent) -> bool {
    matches!(
        event,
        AgentEvent::UserMessageReplayed { .. }
            | AgentEvent::ThoughtDelta { .. }
            | AgentEvent::MessageDelta { .. }
            | AgentEvent::ToolCall { .. }
            | AgentEvent::TurnFinished { .. }
    )
}

fn select_reject_option(request: &aio_agent::PermissionRequest) -> Option<String> {
    request.select_reject_option_id()
}

fn select_allow_option(request: &aio_agent::PermissionRequest) -> Option<String> {
    request.select_allow_option_id()
}


#[cfg(test)]
mod tests {
    use super::*;
    use crate::vault::{VaultEntryDraft, VaultEntryKind, VaultSecretPayload};
    use aio_agent::{AgentProvider, ContextUsage, TurnUsage};

    fn registry() -> AgentRegistry {
        AgentRegistry::new([
            Arc::new(aio_agent_agy::Agy) as Arc<dyn AgentProvider>,
            Arc::new(aio_agent_codex::Codex),
            Arc::new(aio_agent_claude::Claude),
            Arc::new(aio_agent_kimi::Kimi),
        ])
        .unwrap()
    }

    #[tokio::test]
    async fn recovers_stale_running_sessions_and_persists_timeline() {
        let db = Database::open_in_memory().expect("db");
        let svc = WorkbenchService::new(db.clone(), tokio::runtime::Handle::current(), registry())
            .expect("svc");
        let project = svc
            .add_project("demo".into(), "/tmp/demo".into(), ExecutionEnv::Local)
            .expect("add project");
        let session = svc
            .create_session(
                &project.id,
                AgentKind::Agy,
                Some("测试会话".into()),
                false,
                None,
                Vec::new(),
            )
            .await
            .expect("create session");

        svc.mutate_session(&session.id, |snap| {
            snap.record.status = SessionStatus::Running;
            apply_agent_event(
                snap,
                &AgentEvent::MessageDelta {
                    text: "hello ".into(),
                    message_id: Some("m1".into()),
                },
            );
            apply_agent_event(
                snap,
                &AgentEvent::MessageDelta {
                    text: "world".into(),
                    message_id: Some("m1".into()),
                },
            );
            apply_agent_event(
                snap,
                &AgentEvent::UsageUpdated {
                    context: ContextUsage {
                        used: 5000,
                        size: 1_048_576,
                    },
                    turn_usage: None,
                },
            );
        });
        svc.persist_session(&session.id);

        // Simulate restart against the same DB
        let restarted = WorkbenchService::new(db, tokio::runtime::Handle::current(), registry())
            .expect("restarted");
        let snap = restarted
            .session_snapshot(&session.id)
            .expect("restored session");
        assert_eq!(snap.record.status, SessionStatus::Interrupted);
        assert_eq!(snap.record.context_used, 5000);
        assert_eq!(snap.timeline.len(), 1);
        match snap.timeline[0].as_ref() {
            TimelineItem::AssistantMessage { text, .. } => assert_eq!(text, "hello world"),
            other => panic!("unexpected timeline item: {other:?}"),
        }
    }

    #[tokio::test]
    async fn flags_empty_reply_and_unexpected_exit_cleanly() {
        let db = Database::open_in_memory().expect("db");
        let svc =
            WorkbenchService::new(db, tokio::runtime::Handle::current(), registry()).expect("svc");
        let project = svc
            .add_project("demo".into(), "/tmp/demo".into(), ExecutionEnv::Local)
            .expect("add project");
        let session = svc
            .create_session(&project.id, AgentKind::Agy, None, false, None, Vec::new())
            .await
            .expect("create");

        svc.mutate_session(&session.id, |snap| {
            apply_agent_event(
                snap,
                &AgentEvent::TurnFinished {
                    stop_reason: "end_turn".into(),
                    usage: Some(TurnUsage {
                        input_tokens: 100,
                        output_tokens: 0,
                        cached_read_tokens: 0,
                        cached_write_tokens: 0,
                        thought_tokens: 0,
                        total_tokens: 100,
                    }),
                    empty_reply: true,
                },
            );
        });
        let snap = svc.session_snapshot(&session.id).expect("snap");
        assert_eq!(snap.record.status, SessionStatus::Interrupted);
        assert_eq!(snap.record.total_input_tokens, 100);
        assert!(matches!(
            snap.timeline.last().map(Arc::as_ref),
            Some(TimelineItem::SystemNotice {
                level: NoticeLevel::Warning,
                ..
            })
        ));
    }

    #[tokio::test]
    async fn queues_follow_up_prompts_while_session_is_running() {
        let db = Database::open_in_memory().expect("db");
        let svc =
            WorkbenchService::new(db, tokio::runtime::Handle::current(), registry()).expect("svc");
        let project = svc
            .add_project("demo".into(), "/tmp/demo".into(), ExecutionEnv::Local)
            .expect("add project");
        let session = svc
            .create_session(&project.id, AgentKind::Agy, None, false, None, Vec::new())
            .await
            .expect("create");

        svc.mutate_session(&session.id, |s| {
            s.record.status = SessionStatus::Running;
        });
        assert!(svc.spawn_send_prompt(
            session.id.clone(),
            "第二条追加消息".into(),
            Vec::new()
        ));
        let snap = svc.session_snapshot(&session.id).expect("snap");
        assert_eq!(snap.queued_prompts.len(), 1);
        assert_eq!(snap.queued_prompts[0].text, "第二条追加消息");
        assert!(snap.timeline.is_empty());

        assert!(svc.spawn_send_prompt(
            session.id.clone(),
            "第三条追加消息".into(),
            vec!["/tmp/a.png".into()]
        ));
        let snap = svc.session_snapshot(&session.id).expect("snap");
        assert_eq!(snap.queued_prompts.len(), 2);
        let first_id = snap.queued_prompts[0].id.clone();
        let taken = svc
            .take_queued_prompt(&session.id, &first_id)
            .expect("take first queued prompt");
        assert_eq!(taken.text, "第二条追加消息");
        assert!(svc.take_queued_prompt(&session.id, &first_id).is_none());

        let snap = svc.session_snapshot(&session.id).expect("snap");
        assert_eq!(snap.queued_prompts.len(), 1);
        assert_eq!(snap.queued_prompts[0].text, "第三条追加消息");
        let qid = snap.queued_prompts[0].id.clone();
        svc.remove_queued_prompt(&session.id, &qid);
        assert!(
            svc.session_snapshot(&session.id)
                .expect("snap")
                .queued_prompts
                .is_empty()
        );

        // Disconnecting mid-turn must release the in-flight guard so subsequent prompts do not stay stuck.
        svc.in_flight_turns
            .lock()
            .unwrap()
            .insert(session.id.clone(), 1);
        svc.disconnect_session(&session.id).expect("disconnect");
        assert!(
            !svc.in_flight_turns
                .lock()
                .unwrap()
                .contains_key(&session.id)
        );
    }

    #[tokio::test]
    async fn steer_immediate_bypasses_queue_for_both_agy_and_codex() {
        let db = Database::open_in_memory().expect("db");
        let svc =
            WorkbenchService::new(db, tokio::runtime::Handle::current(), registry()).expect("svc");
        let project = svc
            .add_project("demo".into(), "/tmp/demo".into(), ExecutionEnv::Local)
            .expect("add project");

        // Agy supports live steering: SteerImmediate bypasses queue while QueueIfBusy queues.
        let agy_session = svc
            .create_session(&project.id, AgentKind::Agy, None, false, None, Vec::new())
            .await
            .expect("create agy");
        svc.mutate_session(&agy_session.id, |s| {
            s.record.status = SessionStatus::Running;
        });
        svc.in_flight_turns
            .lock()
            .unwrap()
            .insert(agy_session.id.clone(), 1);
        assert_eq!(
            svc.spawn_send_prompt_with_delivery(
                agy_session.id.clone(),
                "先只改接口层".into(),
                Vec::new(),
                PromptDelivery::SteerImmediate,
            ),
            PromptDispatchOutcome::Steered
        );
        assert!(
            svc.session_snapshot(&agy_session.id)
                .expect("snap")
                .queued_prompts
                .is_empty()
        );

        // Codex App Server v2 also supports live steering (`turn/steer`): QueueIfBusy queues,
        // SteerImmediate steers directly without queueing.
        let mut settings = svc.agent_settings();
        settings.agents.get_mut(&AgentKind::Codex).unwrap().enabled = true;
        svc.save_agent_settings(settings).expect("enable codex");
        let codex_session = svc
            .create_session(
                &project.id,
                AgentKind::Codex,
                None,
                false,
                None,
                Vec::new(),
            )
            .await
            .expect("create codex");
        svc.mutate_session(&codex_session.id, |s| {
            s.record.status = SessionStatus::Running;
        });
        svc.in_flight_turns
            .lock()
            .unwrap()
            .insert(codex_session.id.clone(), 1);
        assert_eq!(
            svc.spawn_send_prompt_with_delivery(
                codex_session.id.clone(),
                "普通排队".into(),
                Vec::new(),
                PromptDelivery::QueueIfBusy,
            ),
            PromptDispatchOutcome::Queued
        );
        assert_eq!(
            svc.spawn_send_prompt_with_delivery(
                codex_session.id.clone(),
                "运行中直接插话".into(),
                Vec::new(),
                PromptDelivery::SteerImmediate,
            ),
            PromptDispatchOutcome::Steered
        );
        let queued = svc
            .session_snapshot(&codex_session.id)
            .expect("snap")
            .queued_prompts;
        assert_eq!(queued.len(), 1);
        assert_eq!(queued[0].text, "普通排队");
    }

    #[tokio::test]
    async fn reorder_and_steer_specific_queued_prompt() {
        let db = Database::open_in_memory().expect("db");
        let svc =
            WorkbenchService::new(db, tokio::runtime::Handle::current(), registry()).expect("svc");
        let project = svc
            .add_project("demo".into(), "/tmp/demo".into(), ExecutionEnv::Local)
            .expect("add project");

        let agy_session = svc
            .create_session(&project.id, AgentKind::Agy, None, false, None, Vec::new())
            .await
            .expect("create agy");
        svc.mutate_session(&agy_session.id, |s| {
            s.record.status = SessionStatus::Running;
        });
        svc.in_flight_turns
            .lock()
            .unwrap()
            .insert(agy_session.id.clone(), 1);

        for text in ["A", "B", "C", "D"] {
            assert_eq!(
                svc.spawn_send_prompt_with_delivery(
                    agy_session.id.clone(),
                    text.into(),
                    Vec::new(),
                    PromptDelivery::QueueIfBusy,
                ),
                PromptDispatchOutcome::Queued
            );
        }
        let ids: Vec<String> = svc
            .session_snapshot(&agy_session.id)
            .expect("snap")
            .queued_prompts
            .into_iter()
            .map(|q| q.id)
            .collect();

        // Drag #1 (A) onto #3 (C) -> [B, C, A, D]
        assert!(svc.reorder_queued_prompt(&agy_session.id, &ids[0], &ids[2]));
        let texts: Vec<String> = svc
            .session_snapshot(&agy_session.id)
            .expect("snap")
            .queued_prompts
            .into_iter()
            .map(|q| q.text)
            .collect();
        assert_eq!(texts, vec!["B", "C", "A", "D"]);

        // Drag #4 (D) onto #1 (B) -> [D, B, C, A]
        assert!(svc.reorder_queued_prompt(&agy_session.id, &ids[3], &ids[1]));
        let texts: Vec<String> = svc
            .session_snapshot(&agy_session.id)
            .expect("snap")
            .queued_prompts
            .into_iter()
            .map(|q| q.text)
            .collect();
        assert_eq!(texts, vec!["D", "B", "C", "A"]);

        // Same-id or missing-id reorder is a no-op
        assert!(!svc.reorder_queued_prompt(&agy_session.id, &ids[1], &ids[1]));
        assert!(!svc.reorder_queued_prompt(&agy_session.id, "missing", &ids[1]));

        // Steer specific middle item C (ids[2]) immediately -> leaves [D, B, A]
        assert_eq!(
            svc.steer_queued_prompt(&agy_session.id, &ids[2]),
            Some(PromptDispatchOutcome::Steered)
        );
        let texts: Vec<String> = svc
            .session_snapshot(&agy_session.id)
            .expect("snap")
            .queued_prompts
            .into_iter()
            .map(|q| q.text)
            .collect();
        assert_eq!(texts, vec!["D", "B", "A"]);
        assert!(svc.steer_queued_prompt(&agy_session.id, &ids[2]).is_none());

        // Codex also supports live steering via `turn/steer`: steering a later item removes it
        // from the queue and dispatches immediately while preserving remaining queued items.
        let mut settings = svc.agent_settings();
        settings.agents.get_mut(&AgentKind::Codex).unwrap().enabled = true;
        svc.save_agent_settings(settings).expect("enable codex");
        let codex_session = svc
            .create_session(
                &project.id,
                AgentKind::Codex,
                None,
                false,
                None,
                Vec::new(),
            )
            .await
            .expect("create codex");
        svc.mutate_session(&codex_session.id, |s| {
            s.record.status = SessionStatus::Running;
        });
        svc.in_flight_turns
            .lock()
            .unwrap()
            .insert(codex_session.id.clone(), 1);
        for text in ["一", "二", "三"] {
            svc.spawn_send_prompt_with_delivery(
                codex_session.id.clone(),
                text.into(),
                Vec::new(),
                PromptDelivery::QueueIfBusy,
            );
        }
        let third_id = svc
            .session_snapshot(&codex_session.id)
            .expect("snap")
            .queued_prompts[2]
            .id
            .clone();
        assert_eq!(
            svc.steer_queued_prompt(&codex_session.id, &third_id),
            Some(PromptDispatchOutcome::Steered)
        );
        let texts: Vec<String> = svc
            .session_snapshot(&codex_session.id)
            .expect("snap")
            .queued_prompts
            .into_iter()
            .map(|q| q.text)
            .collect();
        assert_eq!(texts, vec!["一", "二"]);
    }

    #[test]
    fn full_access_selects_allow_option_and_never_picks_deny() {
        let req = aio_agent::PermissionRequest {
            request_id: RpcId::Number(1),
            session_id: "s1".into(),
            tool_call: aio_agent::ToolCallState {
                tool_call_id: "c1".into(),
                name: "run_command".into(),
                title: Some("kubectl delete pod".into()),
                kind: None,
                status: "pending".into(),
                locations: Vec::new(),
                raw_input: None,
                raw_output: None,
                diff_preview: None,
            },
            options: vec![
                aio_agent::PermissionOption {
                    option_id: "deny".into(),
                    name: "Deny".into(),
                    kind: Some("reject_once".into()),
                },
                aio_agent::PermissionOption {
                    option_id: "allow".into(),
                    name: "Allow".into(),
                    kind: Some("allow_once".into()),
                },
            ],
        };
        assert_eq!(select_allow_option(&req).as_deref(), Some("allow"));

        let deny_only = aio_agent::PermissionRequest {
            options: vec![aio_agent::PermissionOption {
                option_id: "deny".into(),
                name: "Deny".into(),
                kind: Some("reject_once".into()),
            }],
            ..req
        };
        assert_eq!(select_allow_option(&deny_only), None);
    }

    #[tokio::test]
    async fn renames_pins_archives_exports_and_lists_workspace_files() {
        let root = std::env::temp_dir().join(format!("aio-wb-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(root.join("src")).expect("src dir");
        std::fs::create_dir_all(root.join("target")).expect("target dir");
        std::fs::write(root.join("src/main.rs"), "fn main() {}").expect("main.rs");
        std::fs::write(root.join("target/ignored.o"), "bin").expect("ignored");

        let files = list_workspace_files(&root.to_string_lossy(), 100);
        assert_eq!(files, vec!["src/main.rs".to_string()]);

        let db = Database::open_in_memory().expect("db");
        let svc =
            WorkbenchService::new(db, tokio::runtime::Handle::current(), registry()).expect("svc");
        let proj = svc
            .add_project(
                "orig".into(),
                root.to_string_lossy().into_owned(),
                ExecutionEnv::Local,
            )
            .expect("add project");
        let renamed_proj = svc
            .rename_project(&proj.id, "renamed-proj".into())
            .expect("rename project");
        assert_eq!(renamed_proj.name, "renamed-proj");

        let s1 = svc
            .create_session(
                &proj.id,
                AgentKind::Agy,
                Some("first".into()),
                false,
                None,
                vec![],
            )
            .await
            .expect("s1");
        let s2 = svc
            .create_session(
                &proj.id,
                AgentKind::Agy,
                Some("second".into()),
                false,
                None,
                vec![],
            )
            .await
            .expect("s2");

        svc.rename_session(&s1.id, "first-renamed".into())
            .expect("rename session");
        svc.set_session_pinned(&s1.id, true).expect("pin s1");
        let ordered = svc.list_sessions(Some(&proj.id));
        assert_eq!(ordered[0].id, s1.id);
        assert!(ordered[0].pinned);
        assert_eq!(ordered[0].title, "first-renamed");

        svc.set_session_archived(&s2.id, true).expect("archive s2");
        assert!(svc.session_snapshot(&s2.id).unwrap().record.archived);

        let exported = svc
            .export_session_markdown(&s1.id)
            .expect("export markdown");
        let content = std::fs::read_to_string(&exported).expect("read exported md");
        assert!(content.contains("# first-renamed"));
        let _ = std::fs::remove_file(exported);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn preserves_custom_title_and_saved_config_across_session_reinit() {
        let db = Database::open_in_memory().expect("db");
        let svc = WorkbenchService::new(db.clone(), tokio::runtime::Handle::current(), registry())
            .expect("svc");
        let proj = svc
            .add_project("demo".into(), "/tmp/demo".into(), ExecutionEnv::Local)
            .expect("proj");
        let auto_sess = svc
            .create_session(&proj.id, AgentKind::Agy, None, false, None, vec![])
            .await
            .expect("auto_sess");
        let custom_sess = svc
            .create_session(&proj.id, AgentKind::Agy, None, false, None, vec![])
            .await
            .expect("custom_sess");

        // User renames custom_sess and saves mode/model/thought preferences.
        svc.rename_session(&custom_sess.id, "我的自定义标题".into())
            .expect("rename");
        svc.mutate_session(&custom_sess.id, |s| {
            s.record.mode_id = Some("accept-edits".into());
            s.record.model_id = Some("gemini-4-carbon".into());
            s.record.thought_level = Some("xhigh".into());
        });
        svc.persist_session(&custom_sess.id);

        // Simulate app restart from SQLite + ACP replaying default SessionInitialized & TitleUpdated.
        let reloaded = WorkbenchService::new(db, tokio::runtime::Handle::current(), registry())
            .expect("reload");
        reloaded.mutate_session(&custom_sess.id, |snap| {
            apply_agent_event(
                snap,
                &AgentEvent::SessionInitialized {
                    resumable: true,
                    session_id: "native-1".into(),
                    config: SessionConfigState {
                        model: Some("gemini-4-neon".into()),
                        thought_level: Some("high".into()),
                        mode: Some("default".into()),
                        ..Default::default()
                    },
                    tier_name: None,
                },
            );
            apply_agent_event(
                snap,
                &AgentEvent::TitleUpdated {
                    title: "服务器旧标题".into(),
                },
            );
        });
        let snap = reloaded.session_snapshot(&custom_sess.id).unwrap();
        assert_eq!(snap.record.title, "我的自定义标题");
        assert!(snap.record.title_locked);
        assert_eq!(snap.record.mode_id.as_deref(), Some("accept-edits"));
        assert_eq!(snap.record.model_id.as_deref(), Some("gemini-4-carbon"));
        assert_eq!(snap.record.thought_level.as_deref(), Some("xhigh"));
        assert_eq!(snap.config.mode.as_deref(), Some("accept-edits"));

        // Auto-titled session (title_locked == false) still accepts server title updates.
        reloaded.mutate_session(&auto_sess.id, |snap| {
            apply_agent_event(
                snap,
                &AgentEvent::TitleUpdated {
                    title: "自动生成标题".into(),
                },
            );
        });
        assert_eq!(
            reloaded
                .session_snapshot(&auto_sess.id)
                .unwrap()
                .record
                .title,
            "自动生成标题"
        );
    }

    #[test]
    fn transcodes_bmp_payload_to_png_and_sniffs_real_magic_headers() {
        // Synthesize a genuine 2x2 BMP image (like Windows clipboard CF_DIB screenshots)
        let img = image::RgbaImage::from_pixel(2, 2, image::Rgba([20, 120, 240, 255]));
        let mut bmp_bytes = Vec::new();
        image::DynamicImage::ImageRgba8(img)
            .write_to(
                &mut std::io::Cursor::new(&mut bmp_bytes),
                image::ImageFormat::Bmp,
            )
            .unwrap();
        assert!(bmp_bytes.starts_with(b"BM"));

        let (normalized, mime) = normalize_image_payload(bmp_bytes, "paste.png").unwrap();
        assert_eq!(mime, "image/png");
        assert!(normalized.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]));

        // Real JPEG bytes pass through as image/jpeg even if extension is .png
        let fake_jpeg = vec![0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10];
        let (out, jpeg_mime) = normalize_image_payload(fake_jpeg.clone(), "misnamed.png").unwrap();
        assert_eq!(jpeg_mime, "image/jpeg");
        assert_eq!(out, fake_jpeg);
    }

    #[test]
    fn vault_keeps_secrets_out_of_sqlite_and_preserves_secret_on_metadata_edit() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let db = Database::open_in_memory().unwrap();
        let svc = WorkbenchService::new(db.clone(), rt.handle().clone(), registry()).unwrap();

        let created = svc
            .upsert_vault_entry(VaultEntryDraft {
                id: None,
                kind: VaultEntryKind::Secret,
                title: "WSL sudo".into(),
                env: Some(crate::VaultEnv::Local),
                tags: vec!["sudo".into()],
                pinned: true,
                username: "alice".into(),
                target: "wsl".into(),
                content: String::new(),
                notes: "本机密码".into(),
                terminal_binding: Some(crate::VaultTerminalBinding::Wsl {
                    distro: "Ubuntu".into(),
                }),
                secret_update: Some(VaultSecretPayload {
                    primary: "TopSecretSudo#99".into(),
                    extras: vec![crate::VaultSecretField {
                        label: "Token".into(),
                        value: "tok-xyz".into(),
                    }],
                }),
            })
            .unwrap();
        assert!(created.has_secret);
        assert_eq!(created.extra_secret_labels, vec!["Token"]);

        // SQLite KV must never contain plaintext secret values.
        let raw_kv = db.get_kv("workbench.vault_entries").unwrap().unwrap();
        assert!(!raw_kv.contains("TopSecretSudo#99"));
        assert!(!raw_kv.contains("tok-xyz"));

        // Editing title with `secret_update: None` keeps the stored secret intact.
        let updated = svc
            .upsert_vault_entry(VaultEntryDraft {
                id: Some(created.id.clone()),
                kind: VaultEntryKind::Secret,
                title: "WSL Ubuntu sudo".into(),
                env: Some(crate::VaultEnv::Local),
                tags: vec!["sudo".into(), "wsl".into()],
                pinned: true,
                username: "alice".into(),
                target: "wsl".into(),
                content: String::new(),
                notes: "更新备注".into(),
                terminal_binding: Some(crate::VaultTerminalBinding::Wsl {
                    distro: "Ubuntu".into(),
                }),
                secret_update: None,
            })
            .unwrap();
        assert!(updated.has_secret);
        let secret = svc.load_vault_secret(&updated.id).unwrap().unwrap();
        assert_eq!(secret.primary, "TopSecretSudo#99");
        assert_eq!(secret.extras[0].value, "tok-xyz");

        svc.delete_vault_entry(&updated.id).unwrap();
        assert!(svc.list_vault_entries().is_empty());
        assert!(svc.load_vault_secret(&updated.id).unwrap().is_none());
    }

    #[test]
    fn wiki_workspace_project_and_sessions_stay_isolated_from_coding_lists() {
        let dir = tempfile::tempdir().unwrap();
        let rt = tokio::runtime::Runtime::new().unwrap();
        let db = Database::open_in_memory().unwrap();
        let svc = WorkbenchService::new(db, rt.handle().clone(), registry()).unwrap();
        let wiki_dir = dir.path().join("my-wiki");
        svc.set_wiki_root(Some(wiki_dir.to_string_lossy().into_owned()))
            .unwrap();

        let wiki_proj = svc.ensure_wiki_project().unwrap();
        assert_eq!(wiki_proj.id, crate::wiki::WIKI_PROJECT_ID);
        assert!(
            svc.list_projects()
                .iter()
                .all(|p| p.id != crate::wiki::WIKI_PROJECT_ID)
        );
        assert!(svc.get_project(crate::wiki::WIKI_PROJECT_ID).is_some());

        let wiki_sess = svc
            .create_wiki_session(None, Some("测试知识库会话".into()))
            .unwrap();
        assert_eq!(wiki_sess.project_id, crate::wiki::WIKI_PROJECT_ID);
        assert!(
            svc.list_sessions(None)
                .iter()
                .all(|s| s.id != wiki_sess.id)
        );
        let wiki_sessions = svc.list_sessions(Some(crate::wiki::WIKI_PROJECT_ID));
        assert_eq!(wiki_sessions.len(), 1);
        assert_eq!(wiki_sessions[0].id, wiki_sess.id);
    }

    #[tokio::test]
    async fn switches_agent_in_place_preserving_threads_and_protecting_shared_worktrees() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open_in_memory().unwrap();
        let svc = WorkbenchService::new(db, tokio::runtime::Handle::current(), registry()).unwrap();
        let mut settings = svc.agent_settings();
        settings.agents.get_mut(&AgentKind::Codex).unwrap().enabled = true;
        svc.save_agent_settings(settings).unwrap();
        let project = svc
            .add_project(
                "demo".into(),
                dir.path().to_string_lossy().into_owned(),
                ExecutionEnv::Local,
            )
            .unwrap();

        let s1 = svc
            .create_session(&project.id, AgentKind::Agy, Some("主会话".into()), false, None, vec![])
            .await
            .unwrap();

        // Simulate Agy completing a turn with a persisted native thread ID
        svc.mutate_session(&s1.id, |snap| {
            snap.record.native_session_id = Some("agy-thread-1".into());
            snap.push_timeline(TimelineItem::UserMessage {
                id: "u1".into(),
                text: "设计方案".into(),
                image_paths: Vec::new(),
                vault_refs: Vec::new(),
            });
            snap.push_timeline(TimelineItem::AssistantMessage {
                id: "a1".into(),
                text: "方案如下".into(),
                agent_kind: Some(AgentKind::Agy),
            });
        });
        svc.sync_active_agent_thread_progress(&s1.id);

        // Switch Agy -> Codex: Codex gets 1 inherited turn & fresh native_session_id
        let inherited = svc.switch_session_agent(&s1.id, AgentKind::Codex).unwrap();
        assert_eq!(inherited, 1);
        let snap = svc.session_snapshot(&s1.id).unwrap();
        assert_eq!(snap.record.agent_kind, AgentKind::Codex);
        assert_eq!(snap.record.native_session_id, None);
        assert!(matches!(
            snap.timeline.last().map(Arc::as_ref),
            Some(TimelineItem::AgentSwitched {
                from: AgentKind::Agy,
                to: AgentKind::Codex,
                inherited_turns: 1
            })
        ));

        // Simulate Codex completing a turn
        svc.mutate_session(&s1.id, |snap| {
            snap.record.native_session_id = Some("codex-thread-1".into());
            snap.push_timeline(TimelineItem::UserMessage {
                id: "u2".into(),
                text: "开始实现".into(),
                image_paths: Vec::new(),
                vault_refs: Vec::new(),
            });
            snap.push_timeline(TimelineItem::AssistantMessage {
                id: "a2".into(),
                text: "已修改文件".into(),
                agent_kind: Some(AgentKind::Codex),
            });
        });
        svc.sync_active_agent_thread_progress(&s1.id);

        // Switch Codex -> Agy: Agy restores `agy-thread-1` and only inherits Codex's 1 incremental turn!
        let delta_turns = svc.switch_session_agent(&s1.id, AgentKind::Agy).unwrap();
        assert_eq!(delta_turns, 1);
        let snap_back = svc.session_snapshot(&s1.id).unwrap();
        assert_eq!(snap_back.record.agent_kind, AgentKind::Agy);
        assert_eq!(
            snap_back.record.native_session_id.as_deref(),
            Some("agy-thread-1")
        );

        // Shared worktree ref-counting check
        let wt_path = dir.path().join("wt-shared").to_string_lossy().into_owned();
        let w1 = svc
            .create_session_with_options(
                &project.id,
                AgentKind::Agy,
                None,
                true,
                None,
                vec![],
                worktree::WorktreeCreateOptions {
                    reuse_worktree: Some((wt_path.clone(), "feat/shared".into())),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        let w2 = svc
            .create_session_with_options(
                &project.id,
                AgentKind::Codex,
                None,
                true,
                None,
                vec![],
                worktree::WorktreeCreateOptions {
                    reuse_worktree: Some((wt_path.clone(), "feat/shared".into())),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(svc.worktree_shared_count(&w1.id), 2);
        let wts = svc.list_project_worktrees(&project.id);
        assert_eq!(wts.len(), 1);
        assert_eq!(wts[0].session_count, 2);
        svc.remove_session(&w1.id, true, false).await.unwrap();
        assert_eq!(svc.worktree_shared_count(&w2.id), 1);
    }

    #[tokio::test]
    async fn env_report_reuses_workspace_probe_cache_without_reprobing() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open_in_memory().unwrap();
        let svc = WorkbenchService::new(db, tokio::runtime::Handle::current(), registry()).unwrap();
        let project = svc
            .add_project(
                "demo".into(),
                dir.path().to_string_lossy().into_owned(),
                ExecutionEnv::Local,
            )
            .unwrap();

        let mut cached = aio_agent::AgentReport::default();
        cached.health.installed = true;
        cached.health.version = Some("1.2.3".into());
        cached.health.binary_path = Some("/usr/local/bin/agy".into());
        cached.health.signed_in = Some(true);
        svc.seed_report_for_test(AgentKind::Agy, Some(project.id.clone()), cached);

        let via_env = svc.agent_report_for_env(AgentKind::Agy, &ExecutionEnv::Local);
        assert_eq!(via_env.health.version.as_deref(), Some("1.2.3"));
        assert_eq!(
            via_env.health.binary_path.as_deref(),
            Some("/usr/local/bin/agy")
        );

        // Non-forced env refresh must short-circuit and backfill `env_reports` without entering `probing`.
        svc.refresh_agent_for_env(AgentKind::Agy, ExecutionEnv::Local, false);
        let after = svc.agent_report_for_env(AgentKind::Agy, &ExecutionEnv::Local);
        assert!(!after.probing);
        assert_eq!(after.health.version.as_deref(), Some("1.2.3"));
    }

    #[tokio::test]
    async fn unified_quota_store_shares_across_projects_and_respects_cooldown() {
        let dir_a = tempfile::tempdir().unwrap();
        let dir_b = tempfile::tempdir().unwrap();
        let db = Database::open_in_memory().unwrap();
        let svc = WorkbenchService::new(db, tokio::runtime::Handle::current(), registry()).unwrap();
        let proj_a = svc
            .add_project(
                "proj-a".into(),
                dir_a.path().to_string_lossy().into_owned(),
                ExecutionEnv::Local,
            )
            .unwrap();
        let proj_b = svc
            .add_project(
                "proj-b".into(),
                dir_b.path().to_string_lossy().into_owned(),
                ExecutionEnv::Local,
            )
            .unwrap();
        let proj_wsl = svc
            .add_project(
                "proj-wsl".into(),
                "/home/dev/repo".into(),
                ExecutionEnv::Wsl {
                    distro: "Ubuntu-24.04".into(),
                },
            )
            .unwrap();

        let snap = aio_agent::QuotaSnapshot {
            fetched_at: "2026-12-23T11:35:00Z".into(),
            groups: vec![aio_agent::QuotaGroup {
                name: "Gemini Models".into(),
                description: None,
                buckets: vec![aio_agent::QuotaBucket {
                    id: "5h".into(),
                    name: "5h".into(),
                    window: "5h".into(),
                    description: None,
                    remaining_fraction: 0.72,
                    reset_time: None,
                }],
            }],
        };
        svc.record_quota_snapshot(AgentKind::Agy, &ExecutionEnv::Local, snap);

        // Both Local projects and default scope share the exact same live quota snapshot.
        let qa = svc.quota_state_for_scope(AgentKind::Agy, Some(&proj_a.id));
        let qb = svc.quota_state_for_scope(AgentKind::Agy, Some(&proj_b.id));
        let q_bot = svc.quota_state_for_scope(AgentKind::Agy, Some(crate::BOT_PROJECT_ID));
        assert_eq!(qa.snapshot.as_ref().unwrap().groups[0].buckets[0].remaining_fraction, 0.72);
        assert_eq!(qb.snapshot.as_ref().unwrap().groups[0].buckets[0].remaining_fraction, 0.72);
        assert_eq!(q_bot.snapshot.as_ref().unwrap().groups[0].buckets[0].remaining_fraction, 0.72);
        assert_eq!(
            svc.agent_report(AgentKind::Agy, Some(&proj_b.id))
                .quota
                .unwrap()
                .groups[0]
                .buckets[0]
                .remaining_fraction,
            0.72
        );

        // Distinct ExecutionEnv (WSL) stays isolated from Local quota.
        assert!(
            svc.quota_state_for_scope(AgentKind::Agy, Some(&proj_wsl.id))
                .snapshot
                .is_none()
        );

        // Non-forced refresh within cooldown must not start a redundant probe.
        svc.refresh_quota_for_scope(AgentKind::Agy, Some(&proj_a.id), false);
        assert!(!svc.quota_state(AgentKind::Agy, &ExecutionEnv::Local).probing);
    }

    #[tokio::test]
    async fn failed_turn_settlement_clears_in_flight_turns_and_unblocks_handoff() {
        let db = Database::open_in_memory().expect("db");
        let svc =
            WorkbenchService::new(db, tokio::runtime::Handle::current(), registry()).expect("svc");
        let mut settings = svc.agent_settings();
        settings.agents.get_mut(&AgentKind::Codex).unwrap().enabled = true;
        svc.save_agent_settings(settings).unwrap();

        let project = svc
            .add_project("demo".into(), "/tmp/demo".into(), ExecutionEnv::Local)
            .expect("project");
        let session = svc
            .create_session(&project.id, AgentKind::Codex, None, false, None, Vec::new())
            .await
            .expect("session");

        // Simulate an active turn that emits `AgentEvent::Error` (e.g. Codex turn/failed)
        svc.in_flight_turns
            .lock()
            .unwrap()
            .insert(session.id.clone(), 1);
        svc.mutate_session(&session.id, |snap| {
            apply_agent_event(
                snap,
                &AgentEvent::Error {
                    message: "model overloaded".into(),
                },
            );
        });
        let next = svc.settle_turn(&session.id, TurnSettlement::Failed);
        assert!(next.is_none());
        assert!(
            !svc.in_flight_turns.lock().unwrap().contains_key(&session.id),
            "AgentEvent::Error must clear in_flight_turns so future prompts do not stay queued forever"
        );
        assert_eq!(
            svc.session_snapshot(&session.id).unwrap().record.status,
            SessionStatus::Error
        );
    }

    #[tokio::test]
    async fn project_root_workdir_ignores_stale_reuse_worktree_and_reuse_spec_uses_target() {
        let db = Database::open_in_memory().expect("db");
        let svc =
            WorkbenchService::new(db, tokio::runtime::Handle::current(), registry()).expect("svc");
        let project = svc
            .add_project("demo".into(), "/tmp/demo".into(), ExecutionEnv::Local)
            .expect("project");

        // Legacy wrapper with `use_worktree = false` must NEVER honor a stale `reuse_worktree`.
        let root_sess = svc
            .create_session_with_options(
                &project.id,
                AgentKind::Agy,
                Some("root".into()),
                false,
                None,
                Vec::new(),
                worktree::WorktreeCreateOptions {
                    reuse_worktree: Some(("/tmp/stale-wt".into(), "feat/stale".into())),
                    ..Default::default()
                },
            )
            .await
            .expect("root session");
        assert_eq!(root_sess.cwd, "/tmp/demo");
        assert_eq!(root_sess.worktree_branch, None);

        // Explicit `SessionWorkdirSpec::ReuseWorktree` binds directly to the reused worktree.
        let reused = svc
            .create_session_in_workdir(
                &project.id,
                AgentKind::Agy,
                Some("reused".into()),
                SessionWorkdirSpec::ReuseWorktree {
                    cwd: "/tmp/demo-wt".into(),
                    branch: "feat/demo".into(),
                },
            )
            .await
            .expect("reused session");
        assert_eq!(reused.cwd, "/tmp/demo-wt");
        assert_eq!(reused.worktree_branch.as_deref(), Some("feat/demo"));
    }

    #[tokio::test]
    async fn cancel_turn_recovers_orphaned_running_session_and_clears_in_flight() {
        let db = Database::open_in_memory().expect("db");
        let svc =
            WorkbenchService::new(db, tokio::runtime::Handle::current(), registry()).expect("svc");
        let project = svc
            .add_project("demo".into(), "/tmp/demo".into(), ExecutionEnv::Local)
            .expect("project");
        let session = svc
            .create_session(&project.id, AgentKind::Agy, Some("orphaned".into()), false, None, Vec::new())
            .await
            .expect("session");

        svc.mutate_session(&session.id, |s| {
            s.record.status = SessionStatus::Running;
        });
        svc.in_flight_turns
            .lock()
            .unwrap()
            .insert(session.id.clone(), 1);

        svc.cancel_turn(&session.id).expect("cancel_turn");

        let snap = svc.session_snapshot(&session.id).expect("snapshot");
        assert_eq!(snap.record.status, SessionStatus::Interrupted);
        assert!(!svc.in_flight_turns.lock().unwrap().contains_key(&session.id));
    }

    #[tokio::test]
    async fn reorders_and_moves_projects_freely_with_persistence() {
        let db = Database::open_in_memory().expect("db");
        let svc = WorkbenchService::new(db.clone(), tokio::runtime::Handle::current(), registry())
            .expect("svc");
        let p1 = svc
            .add_project("alpha".into(), "/tmp/alpha".into(), ExecutionEnv::Local)
            .expect("p1");
        let p2 = svc
            .add_project("beta".into(), "/tmp/beta".into(), ExecutionEnv::Local)
            .expect("p2");
        let p3 = svc
            .add_project("gamma".into(), "/tmp/gamma".into(), ExecutionEnv::Local)
            .expect("p3");

        let ids = |s: &WorkbenchService| -> Vec<String> {
            s.list_projects().into_iter().map(|p| p.id).collect()
        };
        assert_eq!(ids(&svc), vec![p3.id.clone(), p2.id.clone(), p1.id.clone()]);

        // Drag p1 above p3 -> [p1, p3, p2], and verify persistence across SQLite reload.
        assert!(svc.reorder_project(&p1.id, &p3.id).expect("reorder up"));
        assert_eq!(ids(&svc), vec![p1.id.clone(), p3.id.clone(), p2.id.clone()]);

        // Renaming p2 updates its timestamp but must NOT jump it ahead of custom order.
        svc.rename_project(&p2.id, "beta-renamed".into())
            .expect("rename");
        assert_eq!(ids(&svc), vec![p1.id.clone(), p3.id.clone(), p2.id.clone()]);

        let reloaded = WorkbenchService::new(db.clone(), tokio::runtime::Handle::current(), registry())
            .expect("reload");
        assert_eq!(
            ids(&reloaded),
            vec![p1.id.clone(), p3.id.clone(), p2.id.clone()]
        );

        // Drag p1 down onto p2 -> [p3, p2, p1].
        assert!(reloaded.reorder_project(&p1.id, &p2.id).expect("reorder down"));
        assert_eq!(
            ids(&reloaded),
            vec![p3.id.clone(), p2.id.clone(), p1.id.clone()]
        );

        // Move up/down and move-to-top respect list boundaries.
        assert!(!reloaded.move_project(&p3.id, true).expect("already top"));
        assert!(!reloaded.move_project(&p1.id, false).expect("already bottom"));
        assert!(reloaded.move_project(&p2.id, true).expect("move p2 up"));
        assert_eq!(
            ids(&reloaded),
            vec![p2.id.clone(), p3.id.clone(), p1.id.clone()]
        );
        assert!(reloaded.move_project_to_top(&p1.id).expect("move p1 top"));
        assert_eq!(
            ids(&reloaded),
            vec![p1.id.clone(), p2.id.clone(), p3.id.clone()]
        );
        assert!(!reloaded.move_project_to_top(&p1.id).expect("already top"));

        let reloaded_again =
            WorkbenchService::new(db, tokio::runtime::Handle::current(), registry())
                .expect("reload2");
        assert_eq!(
            ids(&reloaded_again),
            vec![p1.id.clone(), p2.id.clone(), p3.id.clone()]
        );

        // Same-id, missing-id, and internal project IDs are safe no-ops.
        assert!(!reloaded_again.reorder_project(&p1.id, &p1.id).expect("self"));
        assert!(!reloaded_again.reorder_project("missing", &p1.id).expect("missing"));
        assert!(
            !reloaded_again
                .reorder_project(crate::wiki::WIKI_PROJECT_ID, &p1.id)
                .expect("internal")
        );
        assert!(
            !reloaded_again
                .move_project(crate::remote::BOT_PROJECT_ID, true)
                .expect("internal move")
        );
    }

    #[tokio::test]
    async fn remove_session_cleans_unshared_native_threads_and_reports_failures() {
        struct RecordingDeleteProvider {
            kind: AgentKind,
            deleted: Arc<std::sync::Mutex<Vec<String>>>,
            fail_id: Option<&'static str>,
        }

        #[aio_agent::async_trait]
        impl aio_agent::AgentProvider for RecordingDeleteProvider {
            fn kind(&self) -> AgentKind {
                self.kind
            }
            fn protocol(&self) -> &'static str {
                "Fake"
            }
            fn options(&self) -> SessionConfigState {
                SessionConfigState::default()
            }
            async fn probe(&self, _: aio_agent::Target<'_>, _: &mut aio_agent::AgentReport) -> Result<()> {
                Ok(())
            }
            async fn list_sessions(&self, _: aio_agent::Target<'_>) -> Result<Vec<NativeSessionSummary>> {
                Ok(Vec::new())
            }
            async fn delete_session(&self, _: aio_agent::Target<'_>, session_id: &str) -> Result<()> {
                if self.fail_id == Some(session_id) {
                    bail!("mock cli delete error");
                }
                self.deleted.lock().unwrap().push(session_id.to_owned());
                Ok(())
            }
            async fn connect(&self, _: aio_agent::Target<'_>) -> Result<Connection> {
                bail!("unused")
            }
        }

        let agy_deleted = Arc::new(std::sync::Mutex::new(Vec::new()));
        let codex_deleted = Arc::new(std::sync::Mutex::new(Vec::new()));
        let reg = AgentRegistry::new([
            Arc::new(RecordingDeleteProvider {
                kind: AgentKind::Agy,
                deleted: Arc::clone(&agy_deleted),
                fail_id: None,
            }) as Arc<dyn aio_agent::AgentProvider>,
            Arc::new(RecordingDeleteProvider {
                kind: AgentKind::Codex,
                deleted: Arc::clone(&codex_deleted),
                fail_id: Some("codex-fail"),
            }),
            Arc::new(RecordingDeleteProvider {
                kind: AgentKind::Claude,
                deleted: Arc::new(std::sync::Mutex::new(Vec::new())),
                fail_id: None,
            }),
            Arc::new(RecordingDeleteProvider {
                kind: AgentKind::Kimi,
                deleted: Arc::new(std::sync::Mutex::new(Vec::new())),
                fail_id: None,
            }),
        ])
        .unwrap();

        let db = Database::open_in_memory().expect("db");
        let svc = WorkbenchService::new(db, tokio::runtime::Handle::current(), reg).expect("svc");
        // Configure explicit binary paths so `binary_for_cleanup` doesn't depend on host PATH.
        let mut settings = svc.agent_settings();
        for kind in AgentKind::ALL {
            if let Some(cfg) = settings.agents.get_mut(&kind) {
                cfg.enabled = true;
                cfg.local_path = Some("/bin/true".into());
            }
        }
        svc.save_agent_settings(settings).unwrap();

        let project = svc
            .add_project("demo".into(), "/tmp/demo".into(), ExecutionEnv::Local)
            .expect("project");

        // Session A holds both an exclusive Agy thread, an exclusive Codex thread, and a shared Agy thread won't apply here.
        let s_keep = svc
            .create_session(&project.id, AgentKind::Agy, Some("keep".into()), false, None, vec![])
            .await
            .unwrap();
        let s_shared = svc
            .create_session(&project.id, AgentKind::Agy, Some("shared".into()), false, None, vec![])
            .await
            .unwrap();
        let s_multi = svc
            .create_session(&project.id, AgentKind::Agy, Some("multi".into()), false, None, vec![])
            .await
            .unwrap();
        let s_fail = svc
            .create_session(&project.id, AgentKind::Codex, Some("fail".into()), false, None, vec![])
            .await
            .unwrap();

        svc.mutate_session(&s_keep.id, |s| {
            s.record.native_session_id = Some("agy-shared".into());
        });
        svc.mutate_session(&s_shared.id, |s| {
            s.record.native_session_id = Some("agy-shared".into());
        });
        svc.mutate_session(&s_multi.id, |s| {
            s.record.native_session_id = Some("agy-exclusive".into());
        });
        svc.agent_threads
            .write()
            .unwrap()
            .entry(s_multi.id.clone())
            .or_default()
            .insert(
                AgentKind::Codex,
                crate::AgentThreadState {
                    native_session_id: Some("codex-exclusive".into()),
                    synced_timeline_len: 2,
                },
            );
        svc.mutate_session(&s_fail.id, |s| {
            s.record.native_session_id = Some("codex-fail".into());
        });

        // 1. Shared native ID is excluded from `session_native_agents` and not deleted.
        assert!(svc.session_native_agents(&s_shared.id).is_empty());
        let rep_shared = svc.remove_session(&s_shared.id, false, true).await.unwrap();
        assert_eq!(rep_shared.native_deleted, 0);
        assert!(agy_deleted.lock().unwrap().is_empty());

        // 2. Unchecked (`delete_native = false`) leaves native threads untouched.
        assert_eq!(
            svc.session_native_agents(&s_multi.id),
            vec![AgentKind::Agy, AgentKind::Codex]
        );
        // First test unchecked on s_keep (now exclusive since s_shared was removed).
        assert_eq!(svc.session_native_agents(&s_keep.id), vec![AgentKind::Agy]);
        let rep_skip = svc.remove_session(&s_keep.id, false, false).await.unwrap();
        assert_eq!(rep_skip.native_deleted, 0);
        assert!(agy_deleted.lock().unwrap().is_empty());

        // 3. Checked (`delete_native = true`) cleans BOTH Agy and Codex native threads on s_multi.
        let rep_multi = svc.remove_session(&s_multi.id, false, true).await.unwrap();
        assert_eq!(rep_multi.native_deleted, 2);
        assert!(rep_multi.native_failures.is_empty());
        assert_eq!(agy_deleted.lock().unwrap().as_slice(), ["agy-exclusive"]);
        assert_eq!(codex_deleted.lock().unwrap().as_slice(), ["codex-exclusive"]);

        // 4. Provider failure still deletes the AIO session and reports the exact failure.
        let rep_fail = svc.remove_session(&s_fail.id, false, true).await.unwrap();
        assert_eq!(rep_fail.native_deleted, 0);
        assert_eq!(rep_fail.native_failures.len(), 1);
        assert_eq!(rep_fail.native_failures[0].0, AgentKind::Codex);
        assert!(rep_fail.native_failures[0].1.contains("mock cli delete error"));
        assert!(svc.session_snapshot(&s_fail.id).is_none());
    }

    #[tokio::test]
    async fn settle_turn_pauses_queued_prompts_when_agent_awaits_interactive_choice() {
        let db = Database::open_in_memory().expect("db");
        let svc = WorkbenchService::new(
            db,
            tokio::runtime::Handle::current(),
            registry(),
        )
        .expect("svc");
        let project = svc
            .add_project("demo".into(), "/tmp/demo".into(), ExecutionEnv::Local)
            .expect("project");
        let session = svc
            .create_session(&project.id, AgentKind::Agy, Some("choice".into()), false, None, vec![])
            .await
            .unwrap();

        svc.mutate_session(&session.id, |s| {
            s.push_timeline(TimelineItem::AssistantMessage {
                id: "m-choice".into(),
                text: "你更倾向哪种方案？\n\n- [1] (Recommended) 方案 A\n- [2] 方案 B".into(),
                agent_kind: Some(AgentKind::Agy),
            });
            s.queued_prompts.push(QueuedPrompt {
                id: "q-pause".into(),
                text: "下一条排队消息".into(),
                wire_text: None,
                vault_refs: Vec::new(),
                referenced_session_ids: Vec::new(),
                authorized_creds: Vec::new(),
                image_paths: Vec::new(),
            });
        });

        let popped_choice = svc.settle_turn(&session.id, TurnSettlement::Completed);
        assert!(popped_choice.is_none(), "queue must pause on ask_question");
        assert_eq!(
            svc.session_snapshot(&session.id).unwrap().queued_prompts.len(),
            1
        );

        // Once the user answers and the assistant finishes a normal reply, the queue resumes.
        svc.mutate_session(&session.id, |s| {
            s.push_timeline(TimelineItem::UserMessage {
                id: "u-ans".into(),
                text: "1".into(),
                image_paths: Vec::new(),
                vault_refs: Vec::new(),
            });
            s.push_timeline(TimelineItem::AssistantMessage {
                id: "m-done".into(),
                text: "已按方案 A 完成：\n1. 修改了代码\n2. 通过了测试".into(),
                agent_kind: Some(AgentKind::Agy),
            });
        });
        let popped_normal = svc.settle_turn(&session.id, TurnSettlement::Completed);
        assert_eq!(popped_normal.unwrap().id, "q-pause");
        assert!(
            svc.session_snapshot(&session.id)
                .unwrap()
                .queued_prompts
                .is_empty()
        );
    }

    #[tokio::test]
    async fn credential_grants_defer_while_queued_and_revoke_on_archive_reset_and_delete() {
        let db = Database::open_in_memory().expect("db");
        let svc = WorkbenchService::new(db, tokio::runtime::Handle::current(), registry())
            .expect("svc");
        let project = svc
            .add_project("sec-demo".into(), "/tmp/sec-demo".into(), ExecutionEnv::Local)
            .expect("project");
        let s1 = svc
            .create_session(&project.id, AgentKind::Agy, Some("s1".into()), false, None, vec![])
            .await
            .unwrap();
        let s2 = svc
            .create_session(&project.id, AgentKind::Agy, Some("s2".into()), false, None, vec![])
            .await
            .unwrap();
        let cred_db = crate::remote::AuthorizedCredentialRef::Database("db-prod".into());

        // While s1 is busy, queueing a prompt carrying `authorized_creds` MUST NOT pre-authorize s1.
        svc.mutate_session(&s1.id, |s| {
            s.record.status = SessionStatus::Running;
        });
        let outcome = svc.dispatch_prompt(
            PromptRequest::text(s1.id.clone(), "查一下生产库")
                .with_authorized_credentials(vec![cred_db.clone()])
                .with_delivery(PromptDelivery::QueueIfBusy),
        );
        assert_eq!(outcome, PromptDispatchOutcome::Queued);
        assert!(
            !svc.remote.mcp_hub.is_credential_granted_for_test(
                &crate::remote::mcp_server::CredentialGrantOwner::Session(s1.id.clone()),
                &cred_db,
            ),
            "queued prompt must not grant credentials before actual dispatch"
        );
        // Removing queued prompt leaves zero grant leakage.
        let qid = svc.session_snapshot(&s1.id).unwrap().queued_prompts[0].id.clone();
        svc.remove_queued_prompt(&s1.id, &qid);
        assert!(svc.session_snapshot(&s1.id).unwrap().queued_prompts.is_empty());

        // Direct grant on s1 is revoked on archive.
        svc.authorize_session_credentials(&s1.id, std::slice::from_ref(&cred_db));
        assert!(svc.remote.mcp_hub.is_credential_granted_for_test(
            &crate::remote::mcp_server::CredentialGrantOwner::Session(s1.id.clone()),
            &cred_db,
        ));
        svc.set_session_archived(&s1.id, true).unwrap();
        assert!(!svc.remote.mcp_hub.is_credential_granted_for_test(
            &crate::remote::mcp_server::CredentialGrantOwner::Session(s1.id.clone()),
            &cred_db,
        ));

        // Grant on s2 is revoked when parent project is deleted (`evict_session_state`).
        svc.authorize_session_credentials(&s2.id, std::slice::from_ref(&cred_db));
        assert!(svc.remote.mcp_hub.is_credential_granted_for_test(
            &crate::remote::mcp_server::CredentialGrantOwner::Session(s2.id.clone()),
            &cred_db,
        ));
        svc.delete_project(&project.id).unwrap();
        assert!(!svc.remote.mcp_hub.is_credential_granted_for_test(
            &crate::remote::mcp_server::CredentialGrantOwner::Session(s2.id.clone()),
            &cred_db,
        ));

        // Bot PROD grant is revoked immediately on `reset_bot_session`.
        let bot = svc.ensure_active_bot_session().unwrap();
        svc.authorize_session_credentials(&bot.id, std::slice::from_ref(&cred_db));
        assert!(svc.remote.mcp_hub.is_credential_granted_for_test(
            &crate::remote::mcp_server::CredentialGrantOwner::BotWorkspace,
            &cred_db,
        ));
        svc.reset_bot_session(None).unwrap();
        assert!(!svc.remote.mcp_hub.is_credential_granted_for_test(
            &crate::remote::mcp_server::CredentialGrantOwner::BotWorkspace,
            &cred_db,
        ));
    }

    #[tokio::test]
    async fn disconnect_idle_sessions_respects_scope_in_flight_turns_and_project_mcp_trust() {
        struct DummyClient;
        #[aio_agent::async_trait]
        impl AgentClient for DummyClient {
            async fn start(&self, _cwd: &str, _native_id: Option<&str>) -> Result<SessionConfigState> {
                Ok(SessionConfigState::default())
            }
            async fn configure(&self, _id: &str, _k: ConfigKey, _v: &str) -> Result<()> {
                Ok(())
            }
            async fn prompt(&self, _id: &str, _input: PromptInput) -> Result<()> {
                Ok(())
            }
            fn cancel(&self, _id: &str) -> Result<()> {
                Ok(())
            }
            fn respond_permission(&self, _id: RpcId, _opt: &str) -> Result<()> {
                Ok(())
            }
            async fn shutdown(&self) {}
        }

        let db = Database::open_in_memory().expect("db");
        let svc = WorkbenchService::new(db, tokio::runtime::Handle::current(), registry())
            .expect("svc");
        let p_local = svc
            .add_project("local-p".into(), "/tmp/local-p".into(), ExecutionEnv::Local)
            .unwrap();
        let p_other = svc
            .add_project(
                "wsl-p".into(),
                "/home/dev/wsl-p".into(),
                ExecutionEnv::Wsl {
                    distro: "Ubuntu-24.04".into(),
                },
            )
            .unwrap();

        let s_idle = svc
            .create_session(&p_local.id, AgentKind::Agy, Some("idle".into()), false, None, vec![])
            .await
            .unwrap();
        let s_in_flight = svc
            .create_session(&p_local.id, AgentKind::Agy, Some("flight".into()), false, None, vec![])
            .await
            .unwrap();
        let s_wsl = svc
            .create_session(&p_other.id, AgentKind::Agy, Some("wsl".into()), false, None, vec![])
            .await
            .unwrap();

        let dummy: Arc<dyn AgentClient> = Arc::new(DummyClient);
        for sid in [&s_idle.id, &s_in_flight.id, &s_wsl.id] {
            svc.live.write().unwrap().insert(
                sid.clone(),
                LiveSession {
                    client: Arc::clone(&dummy),
                    native_session_id: format!("nat-{sid}"),
                },
            );
        }
        // Mark `s_in_flight` as having an active in-flight turn even while `record.status` is still Idle.
        svc.in_flight_turns
            .lock()
            .unwrap()
            .insert(s_in_flight.id.clone(), 1);

        // Project-scoped trust + disconnect affects only `p_local`: disconnects `s_idle`, keeps `s_in_flight` & `s_wsl`.
        assert!(!svc.is_project_mcp_trusted(&p_local.id));
        let (disconnected, active_running) = svc.trust_project_mcp(&p_local.id).unwrap();
        assert!(svc.is_project_mcp_trusted(&p_local.id));
        assert_eq!(disconnected, 1);
        assert_eq!(active_running, 1);
        assert!(!svc.live.read().unwrap().contains_key(&s_idle.id));
        assert!(svc.live.read().unwrap().contains_key(&s_in_flight.id));
        assert!(svc.live.read().unwrap().contains_key(&s_wsl.id));

        // Global Local scope does not touch WSL sessions.
        let (disc_global, active_global) = svc.disconnect_idle_sessions_for_extension_scope(
            &ExecutionEnv::Local,
            &crate::extensions::ExtensionScope::Global,
        );
        assert_eq!(disc_global, 0);
        assert_eq!(active_global, 1);
        assert!(svc.live.read().unwrap().contains_key(&s_wsl.id));
    }

    #[tokio::test]
    async fn role_binding_memory_injection_and_iteration_lifecycle_roundtrip() {
        let tmp_proj =
            std::env::temp_dir().join(format!("aio-role-iter-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&tmp_proj).unwrap();

        let db = Database::open_in_memory().expect("db");
        let svc = WorkbenchService::new(
            db.clone(),
            tokio::runtime::Handle::current(),
            registry(),
        )
        .expect("svc");
        let mut settings = svc.agent_settings();
        settings.agents.get_mut(&AgentKind::Codex).unwrap().enabled = true;
        settings.agents.get_mut(&AgentKind::Claude).unwrap().enabled = true;
        svc.save_agent_settings(settings).unwrap();

        let project = svc
            .add_project(
                "role-demo".into(),
                tmp_proj.to_string_lossy().into_owned(),
                ExecutionEnv::Local,
            )
            .expect("project");

        // Built-in roles are auto-seeded; save a project override with auto-switch config.
        let built_ins = svc.list_roles_for_project(Some(&project.id));
        assert!(built_ins.iter().any(|r| r.meta.id == "implementer"));
        assert!(built_ins.iter().any(|r| r.meta.id == "reviewer"));

        let custom_meta = crate::roles::RoleMeta {
            id: "reviewer".into(),
            name: "项目严格审阅".into(),
            description: "只读审阅".into(),
            kind: crate::roles::RoleKind::Reviewer,
            color: crate::roles::RoleColor::Purple,
            agent: Some(AgentKind::Claude),
            model: Some("claude-sonnet".into()),
            thought_level: Some("high".into()),
            mode: Some("read-only".into()),
            skills: Vec::new(),
            tags: Vec::new(),
            builtin: true,
        };
        let saved = svc
            .save_role_definition(
                Some(&project.id),
                crate::roles::RoleScope::Project,
                custom_meta,
                "# Strict Reviewer\nAlways verify edge cases.",
                Some("# Role Memory\n"),
            )
            .expect("save override");
        assert!(saved.overrides_global);

        let session = svc
            .create_session(&project.id, AgentKind::Codex, Some("iter-demo".into()), false, None, Vec::new())
            .await
            .expect("session");
        // Seed one history item so RoleSwitched divider is emitted on role switch.
        svc.mutate_session(&session.id, |s| {
            s.push_timeline(TimelineItem::UserMessage {
                id: "u1".into(),
                text: "hello".into(),
                image_paths: Vec::new(),
                vault_refs: Vec::new(),
            });
        });

        let outcome = svc
            .set_session_role(&session.id, Some("reviewer".into()))
            .expect("set role");
        assert_eq!(outcome.switched_agent, Some(AgentKind::Claude));
        assert_eq!(outcome.applied_model.as_deref(), Some("claude-sonnet"));
        assert_eq!(outcome.applied_thought.as_deref(), Some("high"));
        assert!(outcome.applied_mode.is_some());

        let snap = svc.session_snapshot(&session.id).unwrap();
        assert_eq!(snap.record.role_id.as_deref(), Some("reviewer"));
        assert!(snap
            .timeline
            .iter()
            .any(|i| matches!(i.as_ref(), TimelineItem::RoleSwitched { to_role_id: Some(id), .. } if id == "reviewer")));

        // Role memory write/read/forget + prefix invalidation.
        let (rid, _) = svc
            .save_role_memory_for_session(
                &session.id,
                Some("project"),
                "Prefer Result over unwrap in core modules",
                None,
                None,
            )
            .expect("save mem");
        assert_eq!(rid, "reviewer");
        let prefixes_1 = svc.build_role_and_iteration_prefixes(&session.id);
        assert_eq!(prefixes_1.len(), 1);
        assert!(prefixes_1[0].contains("Strict Reviewer"));
        assert!(prefixes_1[0].contains("Prefer Result over unwrap"));
        // Deduplicated on immediate second call without change.
        assert!(svc.build_role_and_iteration_prefixes(&session.id).is_empty());

        let (_, removed, _) = svc
            .forget_role_memory_for_session(&session.id, Some("project"), "unwrap", None)
            .expect("forget mem");
        assert_eq!(removed, 1);

        // Enable iteration orchestration on the session ("会话 = 迭代").
        let iter = svc
            .enable_iteration(
                &session.id,
                crate::iteration::TEMPLATE_QUICK_DEV_REVIEW,
                "Implement role system".into(),
            )
            .expect("enable iter");
        assert_eq!(iter.stages.len(), 2);

        // Resident sub-session inherits parent cwd & role.
        let sub = svc
            .ensure_iteration_stage_sub_session(&session.id, 0)
            .expect("sub session");
        assert_eq!(sub.parent_iteration_session_id.as_deref(), Some(session.id.as_str()));
        assert_eq!(sub.cwd, snap.record.cwd);
        assert_eq!(sub.role_id.as_deref(), Some("implementer"));
        // Re-ensuring reuses the same resident sub-session.
        let sub_again = svc
            .ensure_iteration_stage_sub_session(&session.id, 0)
            .expect("sub session reuse");
        assert_eq!(sub_again.id, sub.id);

        // Write artifact + advance stage 0 (AutoAdvance) -> stage 1 (ManualGate) -> WaitingManualGate -> Approve -> Completed.
        svc.write_iteration_artifact_for_session(&session.id, "01-dev-summary.md", "done", Some("0"))
            .expect("write art");
        let (_, adv0) = svc
            .advance_iteration_stage(
                &session.id,
                Some("0"),
                crate::iteration::StageVerdict::Pass,
                Some("implemented".into()),
                vec!["01-dev-summary.md".into()],
                None,
            )
            .expect("adv 0");
        assert_eq!(
            adv0,
            crate::iteration::StageAdvanceOutcome::AdvancedTo {
                next_stage_index: 1
            }
        );

        let (_, adv1) = svc
            .advance_iteration_stage(
                &session.id,
                Some("1"),
                crate::iteration::StageVerdict::Pass,
                Some("LGTM".into()),
                vec!["02-review.md".into()],
                None,
            )
            .expect("adv 1");
        assert_eq!(
            adv1,
            crate::iteration::StageAdvanceOutcome::WaitingManualGate { stage_index: 1 }
        );

        let (final_iter, final_out) = svc
            .approve_iteration_gate(&session.id, Some("ship it".into()), false)
            .expect("approve");
        assert_eq!(final_out, crate::iteration::StageAdvanceOutcome::IterationCompleted);
        assert_eq!(final_iter.status, crate::iteration::IterationStatus::Completed);

        // Reloading WorkbenchService from the same DB restores iterations & sub-session links.
        let reloaded = WorkbenchService::new(db, tokio::runtime::Handle::current(), registry())
            .expect("reloaded");
        assert_eq!(
            reloaded.get_iteration(&session.id).unwrap().status,
            crate::iteration::IterationStatus::Completed
        );
        assert_eq!(reloaded.list_iteration_sub_sessions(&session.id).len(), 1);

        reloaded.disable_iteration(&session.id).expect("disable");
        assert!(reloaded.get_iteration(&session.id).is_none());

        // Custom workflow with custom orchestrator role + explicit rework target + Loop round-trip.
        let custom_wf = crate::workflows::WorkflowMeta {
            id: "research_and_build".into(),
            name: "调研并研发".into(),
            description: "自定义流程".into(),
            orchestrator_role_id: "analyst".into(),
            stages: vec![
                crate::workflows::WorkflowStageDef {
                    id: "spec".into(),
                    title: "方案".into(),
                    role_id: "analyst".into(),
                    gate_mode: crate::iteration::GateMode::AutoAdvance,
                    max_reworks: 1,
                    default_artifact: "01-spec.md".into(),
                    rework_target_stage_id: None,
                },
                crate::workflows::WorkflowStageDef {
                    id: "dev".into(),
                    title: "实现".into(),
                    role_id: "implementer".into(),
                    gate_mode: crate::iteration::GateMode::AutoAdvance,
                    max_reworks: 2,
                    default_artifact: "02-dev.md".into(),
                    rework_target_stage_id: Some("spec".into()),
                },
            ],
            loop_enabled: true,
            next_round_entry_stage_id: Some("dev".into()),
            canvas_positions: std::collections::BTreeMap::new(),
            builtin: false,
        };
        reloaded
            .save_workflow_definition(
                Some(&project.id),
                crate::roles::RoleScope::Project,
                custom_wf,
            )
            .expect("save workflow");
        assert!(reloaded.get_project(&project.id).unwrap().default_workflow_id.is_none());
        reloaded
            .set_project_default_workflow(&project.id, Some("research_and_build".into()))
            .expect("set default wf");
        assert_eq!(
            reloaded.get_project(&project.id).unwrap().default_workflow_id.as_deref(),
            Some("research_and_build")
        );
        // Enable custom workflow on a fresh session -> auto-binds custom orchestrator_role_id ("analyst").
        let s2 = reloaded
            .create_session(&project.id, AgentKind::Codex, Some("wf-s2".into()), false, None, Vec::new())
            .await
            .expect("s2");
        let iter2 = reloaded
            .enable_iteration(&s2.id, "research_and_build", "goal v1".into())
            .expect("enable custom wf");
        assert_eq!(iter2.stages.len(), 2);
        assert_eq!(iter2.round, 1);
        assert_eq!(
            reloaded.session_snapshot(&s2.id).unwrap().record.role_id.as_deref(),
            Some("analyst")
        );
        // Stage 1 rejects -> routes explicitly back to Stage 0 ("spec").
        let (_, rework_out) = reloaded
            .advance_iteration_stage(
                &s2.id,
                Some("1"),
                crate::iteration::StageVerdict::RequestChanges,
                None,
                Vec::new(),
                Some("need clearer spec".into()),
            )
            .expect("rework");
        assert!(matches!(
            rework_out,
            crate::iteration::StageAdvanceOutcome::ReworkRouted {
                target_stage_index: 0,
                ..
            }
        ));
        // Complete round 1, then loop into Round 2 (re-entering at configured "dev" stage!).
        reloaded
            .advance_iteration_stage(
                &s2.id,
                Some("0"),
                crate::iteration::StageVerdict::Pass,
                Some("spec ok".into()),
                vec!["01-spec.md".into()],
                None,
            )
            .unwrap();
        reloaded
            .advance_iteration_stage(
                &s2.id,
                Some("1"),
                crate::iteration::StageVerdict::Pass,
                Some("v1 shipped".into()),
                vec!["02-dev.md".into()],
                None,
            )
            .unwrap();
        let (r2, entry_idx) = reloaded
            .start_next_iteration_round(
                &s2.id,
                Some("goal v2".into()),
                Some("add polish".into()),
                None,
                false,
            )
            .expect("next round");
        assert_eq!(r2.round, 2);
        assert_eq!(entry_idx, 1);
        assert_eq!(r2.round_history.len(), 1);
        assert_eq!(r2.round_history[0].round, 1);
        assert_eq!(r2.stages[0].status, crate::iteration::StageStatus::Skipped);
        assert_eq!(r2.stages[1].status, crate::iteration::StageStatus::Pending);
        assert_eq!(r2.stages[1].last_feedback.as_deref(), Some("add polish"));

        let _ = std::fs::remove_dir_all(&tmp_proj);
    }
}
