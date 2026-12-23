//! Remote IM control bridge for `WorkbenchService`, starting with WeChat official
//! ClawBot / iLink protocol (`ilinkai.weixin.qq.com`).
//!
//! Security invariants:
//! - `bot_token` is stored exclusively in `OsSecretStore` (OS keyring / DPAPI), never in SQLite.
//! - Strict single-user whitelist: only messages from the bound `ilink_user_id` are accepted.
//! - Sensitive agent operations keep interactive approval semantics (routed to WeChat for 1-digit reply).

pub mod ilink;
pub mod orchestrator;
pub mod router;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use aio_agent::{
    AgentClient, AgentEvent, AgentKind, ConfigKey, Connection, PermissionRequest, PromptInput,
    RpcId, SelectOption, SessionConfigState, Target,
};
use aio_platform::{ExecutionEnv, OsSecretStore};
use anyhow::{Context, Result, anyhow};
use serde::{Deserialize, Serialize};
use tokio::task::JoinHandle;

use crate::models::{SessionStatus, TimelineItem, WorkbenchEvent};
use crate::service::{PromptDelivery, PromptDispatchOutcome, SwitchAgentOutcome, WorkbenchService};
use crate::wiki::WIKI_PROJECT_ID;

pub use ilink::{
    DEFAULT_ILINK_BASE_URL, IlinkClient, IlinkError, QrCodeTicket, QrMatrix, QrPollStatus,
    WeixinBindingCredentials, encode_qr_matrix,
};
pub use orchestrator::{
    BotAction, BotMemoryTurn, InspectDetailLevel, MAX_BOT_MEMORY_TURNS, OrchestratorPlan,
    RemoteControlMode, WECHAT_DIRECT_REPLY_THRESHOLD,
};
pub use router::{
    PendingPickerKind, RemoteCommand, WECHAT_MAX_REPLY_CHARS, format_permission_prompt,
    format_remote_help, mask_user_id, parse_remote_command, split_wechat_chunks,
};

const WEIXIN_TOKEN_SECRET_KEY: &str = "weixin_ilink_bot_token";
const MAX_ACTIVITY_ENTRIES: usize = 24;
const MAX_BOT_CHAT_MESSAGES: usize = 80;
const PICKER_TTL: Duration = Duration::from_secs(120);
const VOICE_CONFIRM_TTL: Duration = Duration::from_secs(60);

const DEFAULT_BOT_MEMORY_MD: &str = r#"# Bot 长期记忆

> 总助默认空间中的长期记忆文件，用于记录你的工作偏好、常用约定与跨项目背景信息。
> 严禁写入明文密码、Token 或私钥。
"#;

const DEFAULT_BOT_NOTES_MD: &str = r#"# 随手记与待办

> 记录日常备忘、会议纪要、待办清单与临时整理内容。
"#;

/// Ensures the default Bot workspace directory and starter Markdown files exist without
/// overwriting any existing user or Bot content.
pub fn ensure_bot_workspace_layout(root: &Path) -> Result<()> {
    std::fs::create_dir_all(root.join("scratch"))
        .with_context(|| format!("创建 Bot 默认空间失败：{}", root.display()))?;
    for (file_name, content) in [
        ("MEMORY.md", DEFAULT_BOT_MEMORY_MD),
        ("NOTES.md", DEFAULT_BOT_NOTES_MD),
    ] {
        let path = root.join(file_name);
        if !path.exists() {
            std::fs::write(&path, content)
                .with_context(|| format!("初始化 Bot 默认文件失败：{}", path.display()))?;
        }
    }
    Ok(())
}

/// Origin channel of a message inside the shared Desktop ↔ WeChat Orchestrator Bot timeline.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum BotChatSource {
    Desktop,
    WeixinText,
    WeixinVoice,
    SystemReport,
}

impl BotChatSource {
    pub fn label_zh(self) -> &'static str {
        match self {
            Self::Desktop => "桌面",
            Self::WeixinText => "微信",
            Self::WeixinVoice => "微信语音",
            Self::SystemReport => "进度回报",
        }
    }
}

/// Persistent message rendered in the global bottom-right Orchestrator Bot panel and synced
/// bidirectionally with WeChat iLink.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BotChatMessage {
    pub id: String,
    pub timestamp: String,
    pub is_user: bool,
    pub source: BotChatSource,
    pub text: String,
}

/// Non-secret WeChat iLink binding metadata persisted in SQLite `app_kv`.
/// The bearer `bot_token` is persisted separately in [`OsSecretStore`].
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct WeixinRemoteConfig {
    pub enabled: bool,
    pub mode: RemoteControlMode,
    pub base_url: String,
    pub ilink_bot_id: String,
    pub ilink_user_id: String,
    pub get_updates_buf: String,
    pub last_context_token: Option<String>,
    pub active_project_id: Option<String>,
    pub active_session_id: Option<String>,
    /// Preferred CLI used by the global Orchestrator Bot (defaults to global default agent).
    pub bot_agent_kind: Option<AgentKind>,
    /// Preferred execution/permission mode for the global Orchestrator Bot.
    pub bot_mode_id: Option<String>,
    /// Preferred model ID for the global Orchestrator Bot.
    pub bot_model_id: Option<String>,
    /// Preferred reasoning / thought level for the global Orchestrator Bot.
    pub bot_thought_level: Option<String>,
}

impl WeixinRemoteConfig {
    pub fn is_bound(&self) -> bool {
        !self.ilink_user_id.trim().is_empty()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoteDirection {
    Inbound,
    Outbound,
    System,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteActivityEntry {
    pub timestamp: String,
    pub direction: RemoteDirection,
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemoteConnectionState {
    Unbound,
    LoadingQr,
    AwaitingQrScan {
        qrcode_url: String,
        qr_matrix: QrMatrix,
        scanned: bool,
    },
    QrExpired {
        message: String,
    },
    Connecting,
    Connected,
    Paused,
    SessionExpired {
        message: String,
    },
    Error {
        message: String,
    },
}

/// Read-only snapshot rendered by Settings → 远程控制, the status bar, and the global Bot dock.
#[derive(Debug, Clone)]
pub struct WeixinRemoteSnapshot {
    pub state: RemoteConnectionState,
    pub bound: bool,
    pub enabled: bool,
    pub mode: RemoteControlMode,
    pub busy: bool,
    pub has_full_reply: bool,
    pub bot_agent_kind: AgentKind,
    pub bot_mode_id: Option<String>,
    pub bot_model_id: Option<String>,
    pub bot_thought_level: Option<String>,
    pub bot_available_modes: Vec<SelectOption>,
    pub bot_available_models: Vec<SelectOption>,
    pub bot_available_thought_levels: Vec<SelectOption>,
    pub bot_config_loading: bool,
    pub bot_workspace_dir: String,
    pub bot_pending_permission: Option<PermissionRequest>,
    pub user_id_masked: Option<String>,
    pub bot_id: Option<String>,
    pub active_project_id: Option<String>,
    pub active_session_id: Option<String>,
    pub activities: Vec<RemoteActivityEntry>,
    pub messages: Vec<BotChatMessage>,
}

/// Tracks an in-flight remote turn so the event watcher knows which assistant reply or
/// permission request to forward back to WeChat.
#[derive(Debug, Clone)]
struct WatchedSession {
    baseline_timeline_len: usize,
    sent_permission_ids: HashSet<String>,
    context_token: String,
    to_user_id: String,
    saw_active: bool,
}

#[derive(Debug, Clone)]
struct PendingPicker {
    kind: PendingPickerKind,
    /// Ordered `(id_or_value, display_label)` choices matching the 1-based numbers sent to WeChat.
    items: Vec<(String, String)>,
    expires_at: Instant,
}

#[derive(Debug, Clone)]
enum ConfirmedSideEffect {
    ResolvePermission {
        session_id: String,
        decision: String,
    },
    StopSession {
        session_id: String,
    },
}

#[derive(Debug, Clone)]
struct PendingVoiceConfirmation {
    effect: ConfirmedSideEffect,
    expires_at: Instant,
}

pub(crate) struct RemoteBridge {
    secrets: OsSecretStore,
    config: RwLock<WeixinRemoteConfig>,
    state: RwLock<RemoteConnectionState>,
    activities: RwLock<Vec<RemoteActivityEntry>>,
    messages: RwLock<Vec<BotChatMessage>>,
    busy: AtomicBool,
    bot_config: RwLock<(Option<AgentKind>, SessionConfigState)>,
    bot_config_loading: AtomicBool,
    bot_pending_permission: Mutex<Option<(PermissionRequest, Arc<dyn AgentClient>)>>,
    watched: Mutex<HashMap<String, WatchedSession>>,
    pending_picker: Mutex<Option<PendingPicker>>,
    pending_confirm: Mutex<Option<PendingVoiceConfirmation>>,
    bot_memory: Mutex<Vec<BotMemoryTurn>>,
    last_full_reply: Mutex<Option<(String, String)>>,
    qr_task: Mutex<Option<JoinHandle<()>>>,
    worker_task: Mutex<Option<JoinHandle<()>>>,
    event_watcher_task: Mutex<Option<JoinHandle<()>>>,
}

impl RemoteBridge {
    pub fn new(
        secrets: OsSecretStore,
        config: WeixinRemoteConfig,
        initial_messages: Vec<BotChatMessage>,
    ) -> Self {
        let initial_state = if !config.is_bound() {
            RemoteConnectionState::Unbound
        } else if config.enabled {
            RemoteConnectionState::Connecting
        } else {
            RemoteConnectionState::Paused
        };
        let initial_memory: Vec<BotMemoryTurn> = initial_messages
            .iter()
            .rev()
            .take(MAX_BOT_MEMORY_TURNS)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .map(|m| BotMemoryTurn {
                is_user: m.is_user,
                text: orchestrator::compact_excerpt(&m.text, 240),
            })
            .collect();
        Self {
            secrets,
            config: RwLock::new(config),
            state: RwLock::new(initial_state),
            activities: RwLock::new(Vec::new()),
            messages: RwLock::new(initial_messages),
            busy: AtomicBool::new(false),
            bot_config: RwLock::new((None, SessionConfigState::default())),
            bot_config_loading: AtomicBool::new(false),
            bot_pending_permission: Mutex::new(None),
            watched: Mutex::new(HashMap::new()),
            pending_picker: Mutex::new(None),
            pending_confirm: Mutex::new(None),
            bot_memory: Mutex::new(initial_memory),
            last_full_reply: Mutex::new(None),
            qr_task: Mutex::new(None),
            worker_task: Mutex::new(None),
            event_watcher_task: Mutex::new(None),
        }
    }

    pub fn should_auto_start(&self) -> bool {
        let cfg = self.config.read().unwrap();
        cfg.is_bound() && cfg.enabled
    }

    pub fn snapshot(
        &self,
        resolved_agent: AgentKind,
        fallback_config: Option<SessionConfigState>,
        bot_workspace_dir: String,
    ) -> WeixinRemoteSnapshot {
        let cfg = self.config.read().unwrap().clone();
        let state = self.state.read().unwrap().clone();
        let activities = self.activities.read().unwrap().clone();
        let messages = self.messages.read().unwrap().clone();
        let cached_cfg = {
            let guard = self.bot_config.read().unwrap();
            if guard.0 == Some(resolved_agent) && !guard.1.available_models.is_empty() {
                guard.1.clone()
            } else {
                fallback_config.unwrap_or_default()
            }
        };
        let bound = cfg.is_bound();
        let user_id_masked = bound.then(|| mask_user_id(&cfg.ilink_user_id));
        let bot_mode_id = cfg
            .bot_mode_id
            .filter(|v| !v.trim().is_empty())
            .or(cached_cfg.mode);
        let bot_model_id = cfg
            .bot_model_id
            .filter(|v| !v.trim().is_empty())
            .or(cached_cfg.model);
        let bot_thought_level = cfg
            .bot_thought_level
            .filter(|v| !v.trim().is_empty())
            .or(cached_cfg.thought_level);
        WeixinRemoteSnapshot {
            state,
            bound,
            enabled: cfg.enabled,
            mode: cfg.mode,
            busy: self.busy.load(Ordering::Relaxed),
            has_full_reply: self.last_full_reply.lock().unwrap().is_some(),
            bot_agent_kind: resolved_agent,
            bot_mode_id,
            bot_model_id,
            bot_thought_level,
            bot_available_modes: cached_cfg.available_modes,
            bot_available_models: cached_cfg.available_models,
            bot_available_thought_levels: cached_cfg.available_thought_levels,
            bot_config_loading: self.bot_config_loading.load(Ordering::Relaxed),
            bot_workspace_dir,
            bot_pending_permission: self
                .bot_pending_permission
                .lock()
                .unwrap()
                .as_ref()
                .map(|(req, _)| req.clone()),
            user_id_masked,
            bot_id: (!cfg.ilink_bot_id.trim().is_empty()).then_some(cfg.ilink_bot_id),
            active_project_id: cfg.active_project_id,
            active_session_id: cfg.active_session_id,
            activities,
            messages,
        }
    }

    pub fn shutdown(&self) {
        if let Some(h) = self.qr_task.lock().unwrap().take() {
            h.abort();
        }
        if let Some(h) = self.worker_task.lock().unwrap().take() {
            h.abort();
        }
        if let Some(h) = self.event_watcher_task.lock().unwrap().take() {
            h.abort();
        }
    }

    fn set_state(&self, next: RemoteConnectionState, events_tx: &tokio::sync::broadcast::Sender<WorkbenchEvent>) {
        *self.state.write().unwrap() = next;
        let _ = events_tx.send(WorkbenchEvent::RemoteStatusChanged);
    }

    fn push_activity(
        &self,
        direction: RemoteDirection,
        summary: impl Into<String>,
        events_tx: &tokio::sync::broadcast::Sender<WorkbenchEvent>,
    ) {
        let entry = RemoteActivityEntry {
            timestamp: chrono::Local::now().format("%H:%M:%S").to_string(),
            direction,
            summary: truncate_summary(&summary.into(), 96),
        };
        let mut guard = self.activities.write().unwrap();
        guard.insert(0, entry);
        guard.truncate(MAX_ACTIVITY_ENTRIES);
        drop(guard);
        let _ = events_tx.send(WorkbenchEvent::RemoteStatusChanged);
    }
}

fn truncate_summary(text: &str, max_chars: usize) -> String {
    let single_line: String = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let mut chars = single_line.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

fn rpc_id_key(id: &RpcId) -> String {
    match id {
        RpcId::Number(n) => format!("n:{n}"),
        RpcId::String(s) => format!("s:{s}"),
    }
}

impl WorkbenchService {
    fn resolved_bot_agent_kind(&self) -> AgentKind {
        let settings = self.agent_settings();
        let preferred = self.remote.config.read().unwrap().bot_agent_kind;
        if let Some(kind) = preferred
            && settings.is_enabled(kind)
        {
            return kind;
        }
        settings.default
    }

    fn cached_session_config_for_agent(&self, kind: AgentKind) -> Option<SessionConfigState> {
        let sessions = self.sessions.read().unwrap();
        sessions
            .values()
            .filter(|s| s.record.agent_kind == kind && !s.config.available_models.is_empty())
            .max_by_key(|s| (s.connected, s.record.updated_at.clone()))
            .map(|s| s.config.clone())
    }

    /// Returns the host filesystem path of the dedicated default Bot workspace (`bot-workspace`).
    pub fn bot_workspace_host_dir(&self) -> PathBuf {
        aio_platform::profile::app_data_dir().join("bot-workspace")
    }

    /// Ensures the default Bot workspace exists on disk (creating `MEMORY.md`, `NOTES.md`,
    /// and `scratch/` on first use) and returns its host path.
    pub fn ensure_bot_workspace(&self) -> Result<PathBuf> {
        let dir = self.bot_workspace_host_dir();
        ensure_bot_workspace_layout(&dir)?;
        Ok(dir)
    }

    /// Responds to an in-flight tool permission requested by the Bot inside its default workspace.
    pub fn respond_bot_permission(&self, request_id: RpcId, option_id: &str) -> Result<()> {
        let pending = {
            let mut guard = self.remote.bot_pending_permission.lock().unwrap();
            match guard.as_ref() {
                Some((req, _)) if req.request_id == request_id => guard.take(),
                _ => None,
            }
        };
        let Some((_, client)) = pending else {
            return Err(anyhow!("该 Bot 审批请求已过期或已处理"));
        };
        let res = client.respond_permission(request_id, option_id);
        let _ = self.events_tx.send(WorkbenchEvent::RemoteStatusChanged);
        res
    }

    /// Returns the current WeChat iLink remote control state, Bot CLI/model catalog, and history.
    pub fn weixin_remote_snapshot(&self) -> WeixinRemoteSnapshot {
        let kind = self.resolved_bot_agent_kind();
        let fallback = self.cached_session_config_for_agent(kind);
        let ws_dir = self
            .bot_workspace_host_dir()
            .to_string_lossy()
            .into_owned();
        self.remote.snapshot(kind, fallback, ws_dir)
    }

    /// Switches the CLI (`Agy` / `Codex`) backing the global Orchestrator Bot and refreshes its
    /// model catalog in the background.
    pub fn set_bot_agent_kind(self: &Arc<Self>, kind: AgentKind) -> Result<()> {
        self.require_enabled(kind)?;
        let mut cfg = self.remote.config.read().unwrap().clone();
        let changed = cfg.bot_agent_kind != Some(kind);
        cfg.bot_agent_kind = Some(kind);
        if changed {
            cfg.bot_mode_id = None;
            cfg.bot_model_id = None;
            cfg.bot_thought_level = None;
        }
        self.repo.save_weixin_remote_config(&cfg)?;
        *self.remote.config.write().unwrap() = cfg;
        if changed {
            let seeded = self
                .cached_session_config_for_agent(kind)
                .unwrap_or_default();
            *self.remote.bot_config.write().unwrap() = (Some(kind), seeded);
        }
        let _ = self.events_tx.send(WorkbenchEvent::RemoteStatusChanged);
        self.ensure_bot_model_catalog();
        Ok(())
    }

    /// Persists the preferred mode, model, or reasoning effort for the global Orchestrator Bot.
    pub fn set_bot_config_option(&self, key: ConfigKey, value: String) -> Result<()> {
        let mut cfg = self.remote.config.read().unwrap().clone();
        match key {
            ConfigKey::Mode => cfg.bot_mode_id = Some(value),
            ConfigKey::Model => cfg.bot_model_id = Some(value),
            ConfigKey::ThoughtLevel => cfg.bot_thought_level = Some(value),
        }
        self.repo.save_weixin_remote_config(&cfg)?;
        *self.remote.config.write().unwrap() = cfg;
        let _ = self.events_tx.send(WorkbenchEvent::RemoteStatusChanged);
        Ok(())
    }

    /// Ensures the Bot's model & thought-level picker has options for the currently selected CLI,
    /// reusing any live session's catalog first and only probing the CLI when needed.
    pub fn ensure_bot_model_catalog(self: &Arc<Self>) {
        let kind = self.resolved_bot_agent_kind();
        {
            let guard = self.remote.bot_config.read().unwrap();
            if guard.0 == Some(kind) && !guard.1.available_models.is_empty() {
                return;
            }
        }
        if let Some(seeded) = self.cached_session_config_for_agent(kind) {
            *self.remote.bot_config.write().unwrap() = (Some(kind), seeded);
            let _ = self.events_tx.send(WorkbenchEvent::RemoteStatusChanged);
            return;
        }
        if self.remote.bot_config_loading.swap(true, Ordering::SeqCst) {
            return;
        }
        let _ = self.events_tx.send(WorkbenchEvent::RemoteStatusChanged);
        let this = Arc::clone(self);
        self.runtime.spawn(async move {
            let mut candidate_envs: Vec<(ExecutionEnv, String)> = Vec::new();
            if let Some(pid) = this.resolve_remote_project_id()
                && let Some(p) = this.get_project(&pid)
            {
                candidate_envs.push((p.env, p.root_path));
            }
            for p in this.remote_non_wiki_projects() {
                if !candidate_envs.iter().any(|(e, _)| e == &p.env) {
                    candidate_envs.push((p.env, p.root_path));
                }
            }
            if candidate_envs.is_empty() {
                let home = dirs::home_dir()
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or_else(|| ".".to_owned());
                candidate_envs.push((ExecutionEnv::Local, home));
            }

            let mut target_pair = None;
            for (env, cwd) in &candidate_envs {
                if let Ok(binary) = this.binary(kind, env).await {
                    target_pair = Some((env.clone(), cwd.clone(), binary));
                    break;
                }
            }
            if let Some((env, cwd, binary)) = target_pair
                && let Ok(Connection { client, .. }) = this
                    .provider(kind)
                    .connect(Target {
                        env: &env,
                        binary: &binary,
                        cwd: &cwd,
                    })
                    .await
            {
                if let Ok(Ok(cfg)) =
                    tokio::time::timeout(Duration::from_secs(15), client.start(&cwd, None)).await
                {
                    *this.remote.bot_config.write().unwrap() = (Some(kind), cfg);
                }
                let _ = tokio::time::timeout(Duration::from_secs(3), client.shutdown()).await;
            }
            this.remote
                .bot_config_loading
                .store(false, Ordering::SeqCst);
            let _ = this.events_tx.send(WorkbenchEvent::RemoteStatusChanged);
        });
    }

    /// Starts (or refreshes) the WeChat iLink QR code login flow in the background.
    pub fn start_weixin_qr_bind(self: &Arc<Self>) {
        // Cancel any previous QR polling or live worker while re-binding.
        self.remote.shutdown();
        self.remote
            .set_state(RemoteConnectionState::LoadingQr, &self.events_tx);

        let this = Arc::clone(self);
        let handle = self.runtime.spawn(async move {
            let client = match IlinkClient::new() {
                Ok(c) => c,
                Err(err) => {
                    this.remote.set_state(
                        RemoteConnectionState::Error {
                            message: err.to_string(),
                        },
                        &this.events_tx,
                    );
                    return;
                }
            };

            let ticket = match client.fetch_qr_code(DEFAULT_ILINK_BASE_URL).await {
                Ok(t) => t,
                Err(err) => {
                    this.remote.set_state(
                        RemoteConnectionState::Error {
                            message: err.to_string(),
                        },
                        &this.events_tx,
                    );
                    return;
                }
            };

            let qr_matrix = match encode_qr_matrix(&ticket.qrcode_img_content) {
                Ok(m) => m,
                Err(err) => {
                    this.remote.set_state(
                        RemoteConnectionState::Error {
                            message: err.to_string(),
                        },
                        &this.events_tx,
                    );
                    return;
                }
            };

            this.remote.set_state(
                RemoteConnectionState::AwaitingQrScan {
                    qrcode_url: ticket.qrcode_img_content.clone(),
                    qr_matrix: qr_matrix.clone(),
                    scanned: false,
                },
                &this.events_tx,
            );

            // Poll scan status up to ~5 minutes before letting it time out cleanly.
            for _ in 0..150 {
                tokio::time::sleep(Duration::from_secs(2)).await;
                match client
                    .poll_qr_status(DEFAULT_ILINK_BASE_URL, &ticket.qrcode)
                    .await
                {
                    Ok(QrPollStatus::Wait) => {}
                    Ok(QrPollStatus::Scanned) => {
                        this.remote.set_state(
                            RemoteConnectionState::AwaitingQrScan {
                                qrcode_url: ticket.qrcode_img_content.clone(),
                                qr_matrix: qr_matrix.clone(),
                                scanned: true,
                            },
                            &this.events_tx,
                        );
                    }
                    Ok(QrPollStatus::Expired) => {
                        this.remote.set_state(
                            RemoteConnectionState::QrExpired {
                                message: "二维码已过期，请点击刷新重新生成".to_owned(),
                            },
                            &this.events_tx,
                        );
                        return;
                    }
                    Ok(QrPollStatus::Confirmed(creds)) => {
                        if let Err(err) = this.complete_weixin_binding(creds) {
                            this.remote.set_state(
                                RemoteConnectionState::Error {
                                    message: format!("保存微信凭据失败：{err}"),
                                },
                                &this.events_tx,
                            );
                        }
                        return;
                    }
                    Err(err) => {
                        tracing::warn!(%err, "weixin qr status poll transient error");
                    }
                }
            }

            this.remote.set_state(
                RemoteConnectionState::QrExpired {
                    message: "等待扫码超时，请点击刷新重新生成".to_owned(),
                },
                &this.events_tx,
            );
        });

        *self.remote.qr_task.lock().unwrap() = Some(handle);
    }

    /// Cancels an active QR scan flow and restores the prior bound/unbound state.
    pub fn cancel_weixin_qr_bind(self: &Arc<Self>) {
        if let Some(h) = self.remote.qr_task.lock().unwrap().take() {
            h.abort();
        }
        let cfg = self.remote.config.read().unwrap().clone();
        if cfg.is_bound() {
            if cfg.enabled {
                self.ensure_weixin_remote_started();
            } else {
                self.remote
                    .set_state(RemoteConnectionState::Paused, &self.events_tx);
            }
        } else {
            self.remote
                .set_state(RemoteConnectionState::Unbound, &self.events_tx);
        }
    }

    /// Enables or pauses the background WeChat remote listener while keeping the binding intact.
    pub fn set_weixin_remote_enabled(self: &Arc<Self>, enabled: bool) -> Result<()> {
        let mut cfg = self.remote.config.read().unwrap().clone();
        if !cfg.is_bound() {
            return Err(anyhow!("尚未绑定微信账号"));
        }
        cfg.enabled = enabled;
        self.repo.save_weixin_remote_config(&cfg)?;
        *self.remote.config.write().unwrap() = cfg;

        if enabled {
            self.ensure_weixin_remote_started();
        } else {
            if let Some(h) = self.remote.worker_task.lock().unwrap().take() {
                h.abort();
            }
            self.remote.watched.lock().unwrap().clear();
            self.remote
                .set_state(RemoteConnectionState::Paused, &self.events_tx);
            self.remote.push_activity(
                RemoteDirection::System,
                "已暂停微信远程监听",
                &self.events_tx,
            );
        }
        Ok(())
    }

    /// Switches between Orchestrator Bot mode and Direct Session mode.
    /// Works both on Desktop (even before WeChat is bound) and via WeChat.
    pub fn set_weixin_remote_mode(&self, mode: RemoteControlMode) -> Result<()> {
        let mut cfg = self.remote.config.read().unwrap().clone();
        cfg.mode = mode;
        self.repo.save_weixin_remote_config(&cfg)?;
        *self.remote.config.write().unwrap() = cfg;
        self.remote.push_activity(
            RemoteDirection::System,
            format!("已切换为「{}」模式", mode.label_zh()),
            &self.events_tx,
        );
        Ok(())
    }

    /// Updates the default project/session target routed from the Bot (Desktop & WeChat).
    pub fn set_weixin_remote_target(
        &self,
        project_id: Option<String>,
        session_id: Option<String>,
    ) {
        let mut cfg = self.remote.config.read().unwrap().clone();
        cfg.active_project_id = project_id;
        cfg.active_session_id = session_id;
        let _ = self.repo.save_weixin_remote_config(&cfg);
        *self.remote.config.write().unwrap() = cfg;
        let _ = self.events_tx.send(WorkbenchEvent::RemoteStatusChanged);
    }

    /// Appends a message to the shared Desktop ↔ WeChat Bot chat history and persists it.
    fn append_bot_chat_message(&self, is_user: bool, source: BotChatSource, text: impl Into<String>) {
        let body = text.into();
        if body.trim().is_empty() {
            return;
        }
        let msg = BotChatMessage {
            id: uuid::Uuid::new_v4().to_string(),
            timestamp: chrono::Local::now().format("%H:%M").to_string(),
            is_user,
            source,
            text: body,
        };
        let snapshot = {
            let mut guard = self.remote.messages.write().unwrap();
            guard.push(msg);
            if guard.len() > MAX_BOT_CHAT_MESSAGES {
                let excess = guard.len() - MAX_BOT_CHAT_MESSAGES;
                guard.drain(0..excess);
            }
            guard.clone()
        };
        let _ = self.repo.save_remote_bot_messages(&snapshot);
        let _ = self.events_tx.send(WorkbenchEvent::RemoteStatusChanged);
    }

    /// Clears the shared Desktop ↔ WeChat Orchestrator Bot conversation history.
    pub fn clear_bot_messages(&self) {
        self.remote.messages.write().unwrap().clear();
        self.remote.bot_memory.lock().unwrap().clear();
        *self.remote.last_full_reply.lock().unwrap() = None;
        let _ = self.repo.save_remote_bot_messages(&[]);
        let _ = self.events_tx.send(WorkbenchEvent::RemoteStatusChanged);
    }

    /// Sends a message from the global desktop floating Bot panel through the exact same
    /// Orchestrator / shortcut pipeline used by WeChat, keeping both sides synced.
    pub fn spawn_desktop_bot_message(self: &Arc<Self>, raw_text: String) {
        let trimmed = raw_text.trim().to_owned();
        if trimmed.is_empty() {
            return;
        }
        if self.remote.busy.swap(true, Ordering::SeqCst) {
            return;
        }
        self.append_bot_chat_message(true, BotChatSource::Desktop, trimmed.clone());
        self.ensure_bot_event_watcher_started();

        let this = Arc::clone(self);
        self.runtime.spawn(async move {
            struct ClearBusy(Arc<WorkbenchService>);
            impl Drop for ClearBusy {
                fn drop(&mut self) {
                    self.0.remote.busy.store(false, Ordering::SeqCst);
                    let _ = self.0.events_tx.send(WorkbenchEvent::RemoteStatusChanged);
                }
            }
            let _busy_guard = ClearBusy(Arc::clone(&this));

            if let Some(reply) = this.process_bot_turn(&trimmed, false, "", "").await {
                this.append_bot_chat_message(false, BotChatSource::Desktop, reply);
            }
        });
    }

    /// Ensures the single unified child-session event watcher is running so both desktop- and
    /// WeChat-initiated tasks report permissions and final replies into the shared Bot timeline.
    fn ensure_bot_event_watcher_started(self: &Arc<Self>) {
        let mut slot = self.remote.event_watcher_task.lock().unwrap();
        if slot.as_ref().is_some_and(|h| !h.is_finished()) {
            return;
        }
        let this = Arc::clone(self);
        *slot = Some(self.runtime.spawn(async move {
            this.run_bot_event_forwarder().await;
        }));
    }

    /// Unbinds WeChat completely: stops the listener, forgets the OS keyring token, and clears config.
    pub fn unbind_weixin_remote(&self) -> Result<()> {
        self.remote.shutdown();
        self.remote.watched.lock().unwrap().clear();
        let _ = self.remote.secrets.forget(WEIXIN_TOKEN_SECRET_KEY);
        let empty = WeixinRemoteConfig::default();
        self.repo.save_weixin_remote_config(&empty)?;
        *self.remote.config.write().unwrap() = empty;
        self.remote.activities.write().unwrap().clear();
        self.remote
            .set_state(RemoteConnectionState::Unbound, &self.events_tx);
        Ok(())
    }

    fn complete_weixin_binding(self: &Arc<Self>, creds: WeixinBindingCredentials) -> Result<()> {
        self.remote
            .secrets
            .save(WEIXIN_TOKEN_SECRET_KEY, &creds.bot_token)
            .context("写入系统安全凭据库失败")?;

        let existing_project = self
            .list_projects()
            .into_iter()
            .find(|p| p.id != WIKI_PROJECT_ID)
            .map(|p| p.id);
        let existing_session = existing_project.as_deref().and_then(|pid| {
            self.list_sessions(Some(pid))
                .into_iter()
                .find(|s| !s.archived)
                .map(|s| s.id)
        });

        let prev = self.remote.config.read().unwrap().clone();
        let cfg = WeixinRemoteConfig {
            enabled: true,
            mode: RemoteControlMode::Orchestrator,
            base_url: creds.base_url,
            ilink_bot_id: creds.ilink_bot_id,
            ilink_user_id: creds.ilink_user_id.clone(),
            get_updates_buf: String::new(),
            last_context_token: None,
            active_project_id: existing_project,
            active_session_id: existing_session,
            bot_agent_kind: prev.bot_agent_kind,
            bot_mode_id: prev.bot_mode_id,
            bot_model_id: prev.bot_model_id,
            bot_thought_level: prev.bot_thought_level,
        };
        self.repo.save_weixin_remote_config(&cfg)?;
        *self.remote.config.write().unwrap() = cfg;

        self.remote.push_activity(
            RemoteDirection::System,
            format!("已绑定微信账号 {}", mask_user_id(&creds.ilink_user_id)),
            &self.events_tx,
        );
        self.ensure_weixin_remote_started();
        Ok(())
    }

    /// Starts the background iLink long-poll + event-forwarder worker if bound and enabled.
    pub fn ensure_weixin_remote_started(self: &Arc<Self>) {
        let cfg = self.remote.config.read().unwrap().clone();
        if !cfg.is_bound() || !cfg.enabled {
            return;
        }
        if let Some(prev) = self.remote.worker_task.lock().unwrap().take() {
            prev.abort();
        }
        self.remote
            .set_state(RemoteConnectionState::Connecting, &self.events_tx);

        let this = Arc::clone(self);
        let handle = self.runtime.spawn(async move {
            this.run_weixin_remote_worker().await;
        });
        *self.remote.worker_task.lock().unwrap() = Some(handle);
    }

    async fn run_weixin_remote_worker(self: Arc<Self>) {
        let token = match self.remote.secrets.load(WEIXIN_TOKEN_SECRET_KEY) {
            Ok(Some(secret)) if !secret.trim().is_empty() => secret.to_string(),
            Ok(_) => {
                self.remote.set_state(
                    RemoteConnectionState::SessionExpired {
                        message: "未在系统凭据库中找到微信 Token，请重新扫码绑定".to_owned(),
                    },
                    &self.events_tx,
                );
                return;
            }
            Err(err) => {
                self.remote.set_state(
                    RemoteConnectionState::Error {
                        message: format!("读取系统凭据失败：{err}"),
                    },
                    &self.events_tx,
                );
                return;
            }
        };

        let client = match IlinkClient::new() {
            Ok(c) => c,
            Err(err) => {
                self.remote.set_state(
                    RemoteConnectionState::Error {
                        message: err.to_string(),
                    },
                    &self.events_tx,
                );
                return;
            }
        };

        // Ensure the unified child-session event watcher is active alongside long-polling.
        self.ensure_bot_event_watcher_started();

        let mut backoff_secs = 2u64;
        let mut connected_announced = false;

        loop {
            let cfg = self.remote.config.read().unwrap().clone();
            if !cfg.is_bound() || !cfg.enabled {
                return;
            }
            let base_url = cfg.base_url.clone();
            let cursor = cfg.get_updates_buf.clone();
            let allowed_user = cfg.ilink_user_id.clone();

            match client.get_updates(&base_url, &token, &cursor).await {
                Ok(resp) => {
                    backoff_secs = 2;
                    if !connected_announced {
                        connected_announced = true;
                        self.remote
                            .set_state(RemoteConnectionState::Connected, &self.events_tx);
                        self.remote.push_activity(
                            RemoteDirection::System,
                            "微信 iLink 长轮询已连接",
                            &self.events_tx,
                        );
                    }

                    if !resp.get_updates_buf.is_empty() && resp.get_updates_buf != cursor {
                        let mut updated = self.remote.config.read().unwrap().clone();
                        updated.get_updates_buf = resp.get_updates_buf;
                        let _ = self.repo.save_weixin_remote_config(&updated);
                        *self.remote.config.write().unwrap() = updated;
                    }

                    for msg in resp.msgs {
                        // Strict single-user whitelist: reject any non-owner WeChat ID.
                        if msg.from_user_id != allowed_user {
                            tracing::warn!(
                                from = %mask_user_id(&msg.from_user_id),
                                "ignored weixin message from non-bound user"
                            );
                            continue;
                        }
                        if !msg.context_token.is_empty() {
                            let mut updated = self.remote.config.read().unwrap().clone();
                            updated.last_context_token = Some(msg.context_token.clone());
                            let _ = self.repo.save_weixin_remote_config(&updated);
                            *self.remote.config.write().unwrap() = updated;
                        }
                        self.handle_weixin_incoming_message(
                            &client,
                            &base_url,
                            &token,
                            &msg,
                        )
                        .await;
                    }
                }
                Err(IlinkError::SessionExpired(msg)) => {
                    self.remote.set_state(
                        RemoteConnectionState::SessionExpired {
                            message: msg.clone(),
                        },
                        &self.events_tx,
                    );
                    self.remote.push_activity(
                        RemoteDirection::System,
                        format!("授权已失效：{msg}"),
                        &self.events_tx,
                    );
                    return;
                }
                Err(err) => {
                    connected_announced = false;
                    self.remote.set_state(
                        RemoteConnectionState::Error {
                            message: format!("{err}（{backoff_secs}s 后自动重连）"),
                        },
                        &self.events_tx,
                    );
                    tokio::time::sleep(Duration::from_secs(backoff_secs)).await;
                    backoff_secs = (backoff_secs * 2).min(30);
                }
            }
        }
    }

    async fn handle_weixin_incoming_message(
        self: &Arc<Self>,
        client: &IlinkClient,
        base_url: &str,
        token: &str,
        msg: &ilink::IlinkIncomingMessage,
    ) {
        let from_user_id = msg.from_user_id.as_str();
        let context_token = msg.context_token.as_str();
        if msg.voice_without_text {
            self.remote.push_activity(
                RemoteDirection::Inbound,
                "🎙️ [语音消息未附带转文字]",
                &self.events_tx,
            );
            self.send_weixin_reply_chunked(
                client,
                base_url,
                token,
                from_user_id,
                context_token,
                "收到你的语音，但微信未附带转文字内容，请稍等微信语音转文字生效或改发文字。",
            )
            .await;
            return;
        }

        let text = msg.text.as_str();
        let source = if msg.is_voice {
            BotChatSource::WeixinVoice
        } else {
            BotChatSource::WeixinText
        };
        let log_label = if msg.is_voice {
            format!("🎙️ {text}")
        } else {
            text.to_owned()
        };
        self.remote
            .push_activity(RemoteDirection::Inbound, log_label, &self.events_tx);
        self.append_bot_chat_message(true, source, text.to_owned());

        self.remote.busy.store(true, Ordering::SeqCst);
        let _ = self.events_tx.send(WorkbenchEvent::RemoteStatusChanged);
        let reply = self
            .process_bot_turn(text, msg.is_voice, from_user_id, context_token)
            .await;
        self.remote.busy.store(false, Ordering::SeqCst);
        let _ = self.events_tx.send(WorkbenchEvent::RemoteStatusChanged);

        if let Some(reply_text) = reply {
            self.append_bot_chat_message(false, source, reply_text.clone());
            self.send_weixin_reply_chunked(
                client,
                base_url,
                token,
                from_user_id,
                context_token,
                &reply_text,
            )
            .await;
        }
    }

    async fn process_bot_turn(
        self: &Arc<Self>,
        text: &str,
        is_voice: bool,
        from_user_id: &str,
        context_token: &str,
    ) -> Option<String> {
        // Priority 1: Voice safety confirmation for high-risk side effects (permission allow / stop).
        if let Some(reply) = self.try_handle_voice_confirmation(text) {
            return Some(reply);
        }

        let pending_perm = self.active_remote_pending_permission();
        let has_picker = self.has_live_remote_picker();
        let command = parse_remote_command(text, pending_perm.is_some(), has_picker);

        // Any non-picker command clears a stale interactive number list so future numbers
        // aren't accidentally captured.
        if !matches!(
            command,
            RemoteCommand::PickIndex(_)
                | RemoteCommand::ListProjects
                | RemoteCommand::ListSessions
                | RemoteCommand::ListModels
        ) {
            self.clear_remote_picker();
        }

        let current_mode = self.remote.config.read().unwrap().mode;

        match command {
            RemoteCommand::Help => Some(format_remote_help()),
            RemoteCommand::ListProjects => Some(self.format_remote_projects_list()),
            RemoteCommand::UseProject(query) => Some(self.remote_select_project(&query)),
            RemoteCommand::ListSessions => Some(self.format_remote_sessions_list()),
            RemoteCommand::UseSession(query) => Some(self.remote_select_session(&query)),
            RemoteCommand::NewSession(title) => Some(self.remote_create_session(title).await),
            RemoteCommand::SwitchAgent(kind) => Some(self.remote_switch_agent(kind)),
            RemoteCommand::ListModels => Some(self.format_remote_models_list()),
            RemoteCommand::SetModel(query) => Some(self.remote_set_model(&query)),
            RemoteCommand::ShowDiff => Some(self.remote_show_diff().await),
            RemoteCommand::ShowLastReply => Some(self.remote_show_last_reply()),
            RemoteCommand::ShowFullLastReply => Some(self.remote_show_full_last_reply()),
            RemoteCommand::SetMode(mode) => Some(self.remote_set_mode_command(mode)),
            RemoteCommand::Status => Some(self.format_remote_status()),
            RemoteCommand::Stop => Some(self.remote_stop_active_turn()),
            RemoteCommand::ApproveIndex(idx) => Some(self.remote_resolve_permission_by_index(idx)),
            RemoteCommand::ApproveAllow => Some(self.remote_resolve_permission_by_kind(true)),
            RemoteCommand::ApproveDeny => Some(self.remote_resolve_permission_by_kind(false)),
            RemoteCommand::PickIndex(idx) => Some(self.remote_apply_picker_index(idx)),
            RemoteCommand::QuickProjectPrompt {
                project_query,
                prompt,
            } => {
                self.remote_quick_project_prompt(
                    &project_query,
                    prompt,
                    from_user_id,
                    context_token,
                )
                .await
            }
            RemoteCommand::Prompt(prompt_text) => match current_mode {
                RemoteControlMode::Orchestrator => {
                    self.remote_orchestrate_message(
                        prompt_text,
                        is_voice,
                        from_user_id,
                        context_token,
                    )
                    .await
                }
                RemoteControlMode::DirectSession => {
                    self.remote_dispatch_prompt(prompt_text, from_user_id, context_token)
                        .await
                }
            },
        }
    }

    async fn send_weixin_reply_chunked(
        &self,
        client: &IlinkClient,
        base_url: &str,
        token: &str,
        to_user_id: &str,
        context_token: &str,
        text: &str,
    ) {
        if context_token.trim().is_empty() {
            return;
        }
        let chunks = split_wechat_chunks(text, WECHAT_MAX_REPLY_CHARS);
        let total = chunks.len();
        for (idx, chunk) in chunks.into_iter().enumerate() {
            let body = if total > 1 {
                format!("[{}/{}]\n{chunk}", idx + 1, total)
            } else {
                chunk
            };
            match client
                .send_text_message(base_url, token, to_user_id, context_token, &body)
                .await
            {
                Ok(()) => {
                    if idx == 0 {
                        self.remote.push_activity(
                            RemoteDirection::Outbound,
                            &body,
                            &self.events_tx,
                        );
                    }
                }
                Err(IlinkError::SessionExpired(msg)) => {
                    self.remote.set_state(
                        RemoteConnectionState::SessionExpired { message: msg },
                        &self.events_tx,
                    );
                    break;
                }
                Err(err) => {
                    tracing::warn!(%err, "failed to send weixin reply");
                    self.remote.push_activity(
                        RemoteDirection::System,
                        format!("发送微信回复失败：{err}"),
                        &self.events_tx,
                    );
                    break;
                }
            }
        }
    }

    async fn run_bot_event_forwarder(self: Arc<Self>) {
        let mut rx = self.subscribe();
        let weixin_client = IlinkClient::new().ok();
        loop {
            match rx.recv().await {
                Ok(WorkbenchEvent::SessionUpdated { session_id }) => {
                    let Some(snap) = self.session_snapshot(&session_id) else {
                        continue;
                    };
                    let mut outbound: Vec<(String, String, String)> = Vec::new();
                    {
                        let mut guard = self.remote.watched.lock().unwrap();
                        let Some(watch) = guard.get_mut(&session_id) else {
                            continue;
                        };
                        if matches!(
                            snap.record.status,
                            SessionStatus::Running
                                | SessionStatus::Connecting
                                | SessionStatus::WaitingPermission
                        ) {
                            watch.saw_active = true;
                        }

                        // Forward any newly appeared permission requests immediately.
                        for req in &snap.pending_permissions {
                            let key = rpc_id_key(&req.request_id);
                            if watch.sent_permission_ids.insert(key) {
                                let msg = format_permission_prompt(&snap.record.title, req);
                                outbound.push((
                                    watch.to_user_id.clone(),
                                    watch.context_token.clone(),
                                    msg,
                                ));
                            }
                        }

                        // When the turn settles back to Idle/Error, push the final reply and stop watching.
                        let settled = watch.saw_active
                            && matches!(snap.record.status, SessionStatus::Idle | SessionStatus::Error);
                        if settled {
                            let reply = extract_turn_reply(
                                &snap.timeline,
                                watch.baseline_timeline_len,
                                snap.record.status,
                            );
                            if let Some(text) = reply {
                                outbound.push((
                                    watch.to_user_id.clone(),
                                    watch.context_token.clone(),
                                    text,
                                ));
                            }
                            guard.remove(&session_id);
                        }
                    }

                    if !outbound.is_empty() {
                        let (base_url, mode) = {
                            let cfg = self.remote.config.read().unwrap();
                            (cfg.base_url.clone(), cfg.mode)
                        };
                        let project_name = self
                            .get_project(&snap.record.project_id)
                            .map(|p| p.name)
                            .unwrap_or_else(|| "工作区".to_owned());
                        let header = format!("【{project_name} · {}】", snap.record.title);
                        let settled_session = matches!(
                            snap.record.status,
                            SessionStatus::Idle | SessionStatus::Error
                        );
                        if settled_session {
                            // Keep focus anchored on the session that just replied so immediate
                            // voice follow-ups ("让它继续改") target the right session.
                            self.set_weixin_remote_target(
                                Some(snap.record.project_id.clone()),
                                Some(session_id.clone()),
                            );
                        }
                        let weixin_token = self
                            .remote
                            .secrets
                            .load(WEIXIN_TOKEN_SECRET_KEY)
                            .ok()
                            .flatten()
                            .map(|s| s.to_string())
                            .filter(|s| !s.trim().is_empty());

                        for (to_user, ctx_token, msg) in outbound {
                            let final_msg = if settled_session && !msg.starts_with("⚠️") {
                                *self.remote.last_full_reply.lock().unwrap() =
                                    Some((header.clone(), msg.clone()));
                                if mode == RemoteControlMode::Orchestrator
                                    && msg.chars().count() > WECHAT_DIRECT_REPLY_THRESHOLD
                                {
                                    let summary = self
                                        .summarize_reply_for_mobile(
                                            &project_name,
                                            &snap.record.title,
                                            &msg,
                                        )
                                        .await;
                                    format!("{header}\n{summary}\n\n（回复「看全文」查看完整输出）")
                                } else {
                                    format!("{header}\n{msg}")
                                }
                            } else {
                                msg
                            };
                            self.append_bot_chat_message(
                                false,
                                BotChatSource::SystemReport,
                                final_msg.clone(),
                            );
                            if !to_user.is_empty()
                                && !ctx_token.is_empty()
                                && let (Some(client), Some(token)) =
                                    (weixin_client.as_ref(), weixin_token.as_deref())
                            {
                                self.send_weixin_reply_chunked(
                                    client, &base_url, token, &to_user, &ctx_token, &final_msg,
                                )
                                .await;
                            }
                        }
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                _ => {}
            }
        }
    }

    fn remote_non_wiki_projects(&self) -> Vec<crate::ProjectRecord> {
        self.list_projects()
            .into_iter()
            .filter(|p| p.id != WIKI_PROJECT_ID)
            .collect()
    }

    fn resolve_remote_project_id(&self) -> Option<String> {
        let projects = self.remote_non_wiki_projects();
        let cfg = self.remote.config.read().unwrap().clone();
        if let Some(pid) = cfg.active_project_id
            && projects.iter().any(|p| p.id == pid)
        {
            return Some(pid);
        }
        projects.first().map(|p| p.id.clone())
    }

    fn resolve_remote_session_id(&self) -> Option<String> {
        let cfg = self.remote.config.read().unwrap().clone();
        if let Some(sid) = cfg.active_session_id
            && self
                .session_snapshot(&sid)
                .is_some_and(|s| !s.record.archived)
        {
            return Some(sid);
        }
        let pid = self.resolve_remote_project_id()?;
        self.list_sessions(Some(&pid))
            .into_iter()
            .find(|s| !s.archived)
            .map(|s| s.id)
    }

    fn active_remote_pending_permission(&self) -> Option<(String, aio_agent::PermissionRequest)> {
        let sid = self.resolve_remote_session_id()?;
        let snap = self.session_snapshot(&sid)?;
        let req = snap.pending_permissions.first()?.clone();
        Some((sid, req))
    }

    fn set_remote_picker(&self, kind: PendingPickerKind, items: Vec<(String, String)>) {
        let mut guard = self.remote.pending_picker.lock().unwrap();
        if items.is_empty() {
            *guard = None;
        } else {
            *guard = Some(PendingPicker {
                kind,
                items,
                expires_at: Instant::now() + PICKER_TTL,
            });
        }
    }

    fn clear_remote_picker(&self) {
        *self.remote.pending_picker.lock().unwrap() = None;
    }

    fn has_live_remote_picker(&self) -> bool {
        let mut guard = self.remote.pending_picker.lock().unwrap();
        match guard.as_ref() {
            Some(p) if Instant::now() <= p.expires_at => true,
            Some(_) => {
                *guard = None;
                false
            }
            None => false,
        }
    }

    fn remote_apply_picker_index(self: &Arc<Self>, idx: usize) -> String {
        let picked = {
            let mut guard = self.remote.pending_picker.lock().unwrap();
            let Some(picker) = guard.as_ref() else {
                return "当前没有待选择的列表，可发送「项目」「会话」或「模型」。".to_owned();
            };
            if Instant::now() > picker.expires_at {
                *guard = None;
                return "刚才的列表已超时，请重新发送「项目」「会话」或「模型」。".to_owned();
            }
            let Some((id, _label)) = picker.items.get(idx).cloned() else {
                return format!(
                    "序号超出范围，请回复 1–{}。",
                    picker.items.len()
                );
            };
            let kind = picker.kind;
            *guard = None;
            (kind, id)
        };

        match picked.0 {
            PendingPickerKind::Project => self.remote_select_project(&picked.1),
            PendingPickerKind::Session => self.remote_select_session(&picked.1),
            PendingPickerKind::Model => self.remote_set_model(&picked.1),
        }
    }

    fn format_remote_projects_list(&self) -> String {
        let projects = self.remote_non_wiki_projects();
        if projects.is_empty() {
            self.clear_remote_picker();
            return "当前 AIO 中尚未添加任何项目，请先在桌面端添加一个工作区项目。".to_owned();
        }
        let active = self.resolve_remote_project_id();
        let mut out = String::from("项目列表（直接回复数字切换）：\n");
        let mut picker_items = Vec::with_capacity(projects.len());
        for (i, p) in projects.iter().enumerate() {
            let mark = if active.as_deref() == Some(p.id.as_str()) {
                " [当前]"
            } else {
                ""
            };
            out.push_str(&format!("{}. {} ({}){mark}\n", i + 1, p.name, p.env.label()));
            picker_items.push((p.id.clone(), p.name.clone()));
        }
        self.set_remote_picker(PendingPickerKind::Project, picker_items);
        out.trim_end().to_owned()
    }

    fn remote_select_project(&self, query: &str) -> String {
        let projects = self.remote_non_wiki_projects();
        if projects.is_empty() {
            return "暂无可切换的项目。".to_owned();
        }
        let found = if let Ok(idx) = query.parse::<usize>()
            && idx >= 1
            && idx <= projects.len()
        {
            Some(projects[idx - 1].clone())
        } else {
            let q = query.to_lowercase();
            projects
                .into_iter()
                .find(|p| p.name.to_lowercase().contains(&q) || p.id == query)
        };
        let Some(project) = found else {
            return format!("未找到匹配「{query}」的项目，可发 /projects 查看列表。");
        };
        let next_session = self
            .list_sessions(Some(&project.id))
            .into_iter()
            .find(|s| !s.archived);
        self.set_weixin_remote_target(
            Some(project.id.clone()),
            next_session.as_ref().map(|s| s.id.clone()),
        );
        match next_session {
            Some(s) => format!(
                "已切换项目：{}（会话：{} · {}）",
                project.name,
                s.title,
                s.agent_kind.name()
            ),
            None => format!(
                "已切换项目：{}（暂无会话，直接发消息将自动新建会话）",
                project.name
            ),
        }
    }

    fn format_remote_sessions_list(&self) -> String {
        let Some(pid) = self.resolve_remote_project_id() else {
            self.clear_remote_picker();
            return "尚未选择项目，请先发送「项目」查看并切换。".to_owned();
        };
        let sessions: Vec<_> = self
            .list_sessions(Some(&pid))
            .into_iter()
            .filter(|s| !s.archived)
            .take(12)
            .collect();
        if sessions.is_empty() {
            self.clear_remote_picker();
            return "当前项目暂无会话，可直接发消息或发送「新建 标题」创建。".to_owned();
        }
        let active = self.resolve_remote_session_id();
        let mut out = String::from("当前项目会话（直接回复数字切换）：\n");
        let mut picker_items = Vec::with_capacity(sessions.len());
        for (i, s) in sessions.iter().enumerate() {
            let mark = if active.as_deref() == Some(s.id.as_str()) {
                " [当前]"
            } else {
                ""
            };
            out.push_str(&format!(
                "{}. {} ({}){mark}\n",
                i + 1,
                s.title,
                s.agent_kind.name()
            ));
            picker_items.push((s.id.clone(), s.title.clone()));
        }
        self.set_remote_picker(PendingPickerKind::Session, picker_items);
        out.trim_end().to_owned()
    }

    fn remote_select_session(&self, query: &str) -> String {
        let Some(pid) = self.resolve_remote_project_id() else {
            return "尚未选择项目。".to_owned();
        };
        let sessions: Vec<_> = self
            .list_sessions(Some(&pid))
            .into_iter()
            .filter(|s| !s.archived)
            .take(12)
            .collect();
        let found = if let Ok(idx) = query.parse::<usize>()
            && idx >= 1
            && idx <= sessions.len()
        {
            Some(sessions[idx - 1].clone())
        } else {
            let q = query.to_lowercase();
            sessions
                .into_iter()
                .find(|s| s.title.to_lowercase().contains(&q) || s.id == query)
        };
        let Some(session) = found else {
            return format!("未找到匹配「{query}」的会话，可发 /sessions 查看。");
        };
        self.set_weixin_remote_target(Some(pid), Some(session.id.clone()));
        format!(
            "已切换会话：{}（{}）",
            session.title,
            session.agent_kind.name()
        )
    }

    async fn remote_create_session(self: &Arc<Self>, title: Option<String>) -> String {
        let Some(pid) = self.resolve_remote_project_id() else {
            return "当前没有可用项目，请先在桌面端 AIO 添加一个工作区项目。".to_owned();
        };
        let agent = self.agent_settings().default;
        match self
            .create_session(&pid, agent, title, false, None, Vec::new())
            .await
        {
            Ok(rec) => {
                self.set_weixin_remote_target(Some(pid), Some(rec.id.clone()));
                format!("已新建会话：{}（{}）", rec.title, rec.agent_kind.name())
            }
            Err(err) => format!("新建会话失败：{err}"),
        }
    }

    fn remote_switch_agent(self: &Arc<Self>, kind: AgentKind) -> String {
        let Some(sid) = self.resolve_remote_session_id() else {
            return "当前没有活跃会话，请先 /new 新建或 /sessions 选择。".to_owned();
        };
        match self.request_switch_session_agent(&sid, kind) {
            Ok(SwitchAgentOutcome::Switched { inherited_turns }) => {
                format!("已将当前会话切换至 {}（继承 {inherited_turns} 轮上下文）", kind.name())
            }
            Ok(SwitchAgentOutcome::SummarizingBeforeSwitch {
                from,
                to,
                unsynced_turns,
            }) => {
                format!(
                    "正在由 {} 总结最近 {unsynced_turns} 轮上下文后自动切换至 {}…",
                    from.name(),
                    to.name()
                )
            }
            Err(err) => format!("切换智能体失败：{err}"),
        }
    }

    fn format_remote_models_list(&self) -> String {
        let Some(sid) = self.resolve_remote_session_id() else {
            self.clear_remote_picker();
            return "当前没有活跃会话，请先发送「会话」选择或「新建」创建会话。".to_owned();
        };
        let Some(snap) = self.session_snapshot(&sid) else {
            return "未找到当前会话。".to_owned();
        };
        let options = if !snap.config.available_models.is_empty() {
            snap.config.available_models.clone()
        } else {
            self.provider(snap.record.agent_kind)
                .options()
                .available_models
        };
        if options.is_empty() {
            let cur = snap
                .config
                .model
                .or(snap.record.model_id)
                .unwrap_or_else(|| "默认模型".to_owned());
            return format!(
                "当前模型：{cur}\n暂未拉取到可选模型列表（可直接发「模型 <模型ID>」指定）。"
            );
        }
        let current = snap.config.model.as_deref().or(snap.record.model_id.as_deref());
        let mut out = String::from("可选模型（直接回复数字切换）：\n");
        let mut picker_items = Vec::with_capacity(options.len());
        for (i, opt) in options.iter().enumerate() {
            let mark = if current == Some(opt.value.as_str()) {
                " [当前]"
            } else {
                ""
            };
            out.push_str(&format!("{}. {}{mark}\n", i + 1, opt.name));
            picker_items.push((opt.value.clone(), opt.name.clone()));
        }
        self.set_remote_picker(PendingPickerKind::Model, picker_items);
        out.trim_end().to_owned()
    }

    fn remote_set_model(self: &Arc<Self>, query: &str) -> String {
        let Some(sid) = self.resolve_remote_session_id() else {
            return "当前没有活跃会话，请先选择或新建会话。".to_owned();
        };
        let Some(snap) = self.session_snapshot(&sid) else {
            return "未找到当前会话。".to_owned();
        };
        let options = if !snap.config.available_models.is_empty() {
            snap.config.available_models
        } else {
            self.provider(snap.record.agent_kind)
                .options()
                .available_models
        };
        let (target_value, display_name) = if let Ok(idx) = query.parse::<usize>()
            && idx >= 1
            && idx <= options.len()
        {
            let opt = &options[idx - 1];
            (opt.value.clone(), opt.name.clone())
        } else if let Some(opt) = options.iter().find(|o| {
            o.value.eq_ignore_ascii_case(query)
                || o.name.to_lowercase().contains(&query.to_lowercase())
        }) {
            (opt.value.clone(), opt.name.clone())
        } else {
            (query.to_owned(), query.to_owned())
        };
        self.spawn_set_config_option(sid, ConfigKey::Model, target_value);
        format!("已切换当前会话模型为：{display_name}")
    }

    async fn remote_show_diff(&self) -> String {
        let Some(pid) = self.resolve_remote_project_id() else {
            return "当前未选择项目。".to_owned();
        };
        let Some(project) = self.get_project(&pid) else {
            return "未找到当前项目。".to_owned();
        };
        let cwd = self
            .resolve_remote_session_id()
            .and_then(|sid| self.session_snapshot(&sid))
            .map(|s| s.record.cwd)
            .unwrap_or_else(|| project.root_path.clone());
        match aio_platform::worktree::changed_files(&project.env, &cwd).await {
            Ok(files) if files.is_empty() => format!("工作区干净，暂无未提交改动（{}）。", project.name),
            Ok(files) => {
                let total = files.len();
                let mut out = format!("工作区变更（{} · 共 {total} 个文件）：\n", project.name);
                for f in files.iter().take(25) {
                    out.push_str(&format!("[{}] {}\n", f.status, f.path));
                }
                if total > 25 {
                    out.push_str(&format!("… 其余 {} 个文件请在桌面端查看", total - 25));
                }
                out.trim_end().to_owned()
            }
            Err(err) => format!("读取工作区改动失败：{err}"),
        }
    }

    fn remote_show_last_reply(&self) -> String {
        let Some(sid) = self.resolve_remote_session_id() else {
            return "当前没有活跃会话。".to_owned();
        };
        let Some(snap) = self.session_snapshot(&sid) else {
            return "未找到当前会话。".to_owned();
        };
        let last = snap.timeline.iter().rev().find_map(|item| match item {
            TimelineItem::AssistantMessage { text, .. } if !text.trim().is_empty() => {
                Some(text.trim().to_owned())
            }
            _ => None,
        });
        match last {
            Some(reply) => format!("【{} · 最近回复】\n{reply}", snap.record.title),
            None => format!("会话「{}」暂无 AI 回复。", snap.record.title),
        }
    }

    async fn remote_quick_project_prompt(
        self: &Arc<Self>,
        project_query: &str,
        prompt: String,
        from_user_id: &str,
        context_token: &str,
    ) -> Option<String> {
        let projects = self.remote_non_wiki_projects();
        let q = project_query.to_lowercase();
        let matched = if let Ok(idx) = project_query.parse::<usize>()
            && idx >= 1
            && idx <= projects.len()
        {
            Some(projects[idx - 1].clone())
        } else {
            projects
                .into_iter()
                .find(|p| p.name.to_lowercase() == q)
                .or_else(|| {
                    self.remote_non_wiki_projects()
                        .into_iter()
                        .find(|p| p.name.to_lowercase().contains(&q))
                })
        };
        let Some(project) = matched else {
            return Some(format!(
                "未找到匹配「{project_query}」的项目，发送「项目」可查看全部项目。"
            ));
        };
        let next_session = self
            .list_sessions(Some(&project.id))
            .into_iter()
            .find(|s| !s.archived);
        self.set_weixin_remote_target(
            Some(project.id.clone()),
            next_session.as_ref().map(|s| s.id.clone()),
        );
        let ack = self
            .remote_dispatch_prompt(prompt, from_user_id, context_token)
            .await;
        ack.map(|msg| format!("[{}] {msg}", project.name))
    }

    fn format_remote_status(&self) -> String {
        let project_name = self
            .resolve_remote_project_id()
            .and_then(|pid| self.get_project(&pid))
            .map(|p| format!("{} ({})", p.name, p.env.label()))
            .unwrap_or_else(|| "未选择".to_owned());
        let session_desc = self
            .resolve_remote_session_id()
            .and_then(|sid| self.session_snapshot(&sid))
            .map(|s| {
                format!(
                    "{} · {} · {:?}",
                    s.record.title,
                    s.record.agent_kind.name(),
                    s.record.status
                )
            })
            .unwrap_or_else(|| "暂无会话".to_owned());
        format!("AIO 远程状态\n• 当前项目：{project_name}\n• 当前会话：{session_desc}\n发送「帮助」查看快捷指令")
    }

    fn remote_stop_active_turn(&self) -> String {
        let Some(sid) = self.resolve_remote_session_id() else {
            return "当前没有活跃会话。".to_owned();
        };
        match self.cancel_turn(&sid) {
            Ok(()) => "已发送中止信号。".to_owned(),
            Err(err) => format!("中止失败：{err}"),
        }
    }

    fn remote_resolve_permission_by_index(&self, idx: usize) -> String {
        let Some((sid, req)) = self.active_remote_pending_permission() else {
            return "当前没有待处理的审批请求。".to_owned();
        };
        let Some(opt) = req.options.get(idx) else {
            return format!(
                "无效选项 {}，请回复 1–{}。",
                idx + 1,
                req.options.len()
            );
        };
        match self.respond_permission(&sid, req.request_id, &opt.option_id) {
            Ok(()) => format!("已审批：{}", opt.name),
            Err(err) => format!("提交审批失败：{err}"),
        }
    }

    fn remote_resolve_permission_by_kind(&self, allow: bool) -> String {
        let Some((sid, req)) = self.active_remote_pending_permission() else {
            return "当前没有待处理的审批请求。".to_owned();
        };
        let chosen_id = if allow {
            req.select_allow_option_id()
        } else {
            req.select_reject_option_id()
        };
        let Some(opt_id) = chosen_id else {
            return "未能自动匹配审批选项，请回复对应数字选择。".to_owned();
        };
        let opt_name = req
            .options
            .iter()
            .find(|o| o.option_id == opt_id)
            .map(|o| o.name.clone())
            .unwrap_or_else(|| opt_id.clone());
        match self.respond_permission(&sid, req.request_id, &opt_id) {
            Ok(()) => format!("已审批：{opt_name}"),
            Err(err) => format!("提交审批失败：{err}"),
        }
    }

    fn remote_show_full_last_reply(&self) -> String {
        if let Some((header, full)) = self.remote.last_full_reply.lock().unwrap().clone() {
            return format!("{header}\n{full}");
        }
        self.remote_show_last_reply()
    }

    fn remote_set_mode_command(&self, mode: RemoteControlMode) -> String {
        match self.set_weixin_remote_mode(mode) {
            Ok(()) => match mode {
                RemoteControlMode::Orchestrator => {
                    "已切回「总控 Bot」模式：可直接发语音/自然语言跨项目调度、查进度与汇总。".to_owned()
                }
                RemoteControlMode::DirectSession => {
                    let focus = self
                        .resolve_remote_session_id()
                        .and_then(|sid| self.session_snapshot(&sid))
                        .map(|s| s.record.title)
                        .unwrap_or_else(|| "当前会话".to_owned());
                    format!(
                        "已切换至「直通会话」模式（焦点：{focus}）：后续消息直接透传该会话，零中转延迟。发送「回总控」可随时切回总控 Bot。"
                    )
                }
            },
            Err(err) => format!("切换模式失败：{err}"),
        }
    }

    fn push_bot_memory(&self, is_user: bool, text: &str) {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return;
        }
        let mut guard = self.remote.bot_memory.lock().unwrap();
        guard.push(BotMemoryTurn {
            is_user,
            text: orchestrator::compact_excerpt(trimmed, 240),
        });
        if guard.len() > MAX_BOT_MEMORY_TURNS {
            let excess = guard.len() - MAX_BOT_MEMORY_TURNS;
            guard.drain(0..excess);
        }
    }

    fn try_handle_voice_confirmation(self: &Arc<Self>, raw: &str) -> Option<String> {
        let trimmed = raw.trim();
        let lower = trimmed.to_ascii_lowercase();
        let is_confirm = matches!(
            trimmed,
            "确认" | "确定" | "是的" | "对" | "好" | "好的" | "允许" | "放行" | "1"
        ) || matches!(lower.as_str(), "y" | "yes" | "ok" | "confirm");
        let is_cancel = matches!(trimmed, "取消" | "算了" | "不" | "否" | "不要" | "拒绝")
            || matches!(lower.as_str(), "n" | "no" | "cancel");

        let pending = {
            let mut guard = self.remote.pending_confirm.lock().unwrap();
            let item = guard.as_ref()?;
            if Instant::now() > item.expires_at {
                *guard = None;
                return None;
            }
            if is_confirm || is_cancel {
                guard.take()
            } else {
                // User moved on to a different request; clear stale confirmation.
                *guard = None;
                return None;
            }
        }?;

        if is_cancel {
            return Some("已取消刚才的语音操作。".to_owned());
        }

        match pending.effect {
            ConfirmedSideEffect::ResolvePermission {
                session_id,
                decision,
            } => Some(self.execute_resolve_permission_on_session(&session_id, &decision)),
            ConfirmedSideEffect::StopSession { session_id } => {
                match self.cancel_turn(&session_id) {
                    Ok(()) => Some("已确认并中止该会话当前任务。".to_owned()),
                    Err(err) => Some(format!("中止失败：{err}")),
                }
            }
        }
    }

    async fn remote_orchestrate_message(
        self: &Arc<Self>,
        user_text: String,
        is_voice: bool,
        from_user_id: &str,
        context_token: &str,
    ) -> Option<String> {
        let projects = self.remote_non_wiki_projects();
        let sessions: Vec<_> = self
            .sessions
            .read()
            .expect("sessions lock")
            .values()
            .cloned()
            .collect();
        let focus_project = self.resolve_remote_project_id();
        let focus_session = self.resolve_remote_session_id();
        let l0_index = orchestrator::build_l0_workspace_index(
            &projects,
            &sessions,
            focus_project.as_deref(),
            focus_session.as_deref(),
        );
        let memory = self.remote.bot_memory.lock().unwrap().clone();
        let ws_host = self.ensure_bot_workspace().ok();
        let preferred_kind = self.resolved_bot_agent_kind();
        let ws_cwd_hint = ws_host.as_deref().map(|host| {
            let env = self.preferred_bot_env_for_agent(preferred_kind);
            env.to_env_path(host)
        });
        let prompt = orchestrator::build_orchestrator_prompt(
            &l0_index,
            &memory,
            &user_text,
            is_voice,
            ws_cwd_hint.as_deref(),
        );

        self.push_bot_memory(true, &user_text);

        let raw_plan = match self.run_ephemeral_bot_prompt(prompt, 120, true).await {
            Ok(out) => out,
            Err(err) => {
                tracing::warn!(%err, "orchestrator bot turn failed, falling back to direct dispatch");
                // If no CLI is ready for orchestrator, fall back gracefully to direct session or clear notice.
                return Some(format!(
                    "总控管家暂时无法调用本机 Agent（{err}）。\n可发送「状态」「项目」「会话」或「专注模式」直接操作。"
                ));
            }
        };

        let plan = orchestrator::parse_orchestrator_plan(&raw_plan);
        let mut responses: Vec<String> = Vec::new();
        if let Some(top_reply) = plan.reply.filter(|r| !r.trim().is_empty()) {
            responses.push(top_reply.trim().to_owned());
        }

        for action in plan.actions {
            if let Some(part) = self
                .execute_bot_action(action, is_voice, from_user_id, context_token)
                .await
            {
                let trimmed = part.trim();
                if !trimmed.is_empty() && !responses.iter().any(|r| r == trimmed) {
                    responses.push(trimmed.to_owned());
                }
            }
        }

        let final_reply = if responses.is_empty() {
            "已处理。".to_owned()
        } else {
            responses.join("\n\n")
        };
        self.push_bot_memory(false, &final_reply);
        Some(final_reply)
    }

    async fn execute_bot_action(
        self: &Arc<Self>,
        action: BotAction,
        is_voice: bool,
        from_user_id: &str,
        context_token: &str,
    ) -> Option<String> {
        match action {
            BotAction::Reply { message } => Some(message),
            BotAction::InspectSession {
                session_id,
                detail_level,
                question,
            } => {
                let Some(sid) = self.resolve_session_id_fuzzy(&session_id) else {
                    return Some(format!("未找到对应会话（{session_id}）。"));
                };
                let Some(snap) = self.session_snapshot(&sid) else {
                    return Some("该会话已不存在。".to_owned());
                };
                self.set_weixin_remote_target(Some(snap.record.project_id.clone()), Some(sid.clone()));
                let proj_name = self
                    .get_project(&snap.record.project_id)
                    .map(|p| p.name)
                    .unwrap_or_else(|| "工作区".to_owned());
                let cached = self
                    .session_ref_summaries
                    .read()
                    .expect("session_ref_summaries lock")
                    .get(&sid)
                    .cloned();
                let content = orchestrator::extract_session_content_for_bot(
                    &snap,
                    &proj_name,
                    detail_level,
                    cached.as_ref(),
                );
                if detail_level == InspectDetailLevel::FullLastReply {
                    return Some(content);
                }
                if let Some(q) = question.filter(|s| !s.trim().is_empty()) {
                    let qa_prompt = orchestrator::build_session_qa_prompt(&content, &q);
                    if let Ok(answer) = self.run_ephemeral_bot_prompt(qa_prompt, 30, false).await
                        && !answer.trim().is_empty()
                    {
                        return Some(format!("【{proj_name} · {}】\n{}", snap.record.title, answer.trim()));
                    }
                }
                Some(content)
            }
            BotAction::CheckDiff {
                project_id,
                session_id,
            } => {
                if let Some(sid) = session_id
                    .as_deref()
                    .and_then(|s| self.resolve_session_id_fuzzy(s))
                    && let Some(snap) = self.session_snapshot(&sid)
                {
                    self.set_weixin_remote_target(Some(snap.record.project_id), Some(sid));
                } else if let Some(pid) = project_id
                    .as_deref()
                    .and_then(|p| self.resolve_project_id_fuzzy(p))
                {
                    let next_sess = self
                        .list_sessions(Some(&pid))
                        .into_iter()
                        .find(|s| !s.archived)
                        .map(|s| s.id);
                    self.set_weixin_remote_target(Some(pid), next_sess);
                }
                Some(self.remote_show_diff().await)
            }
            BotAction::DispatchPrompt {
                session_id,
                prompt,
                ack,
            } => {
                let Some(sid) = self.resolve_session_id_fuzzy(&session_id) else {
                    return Some(format!("未找到要派发任务的会话（{session_id}）。"));
                };
                let Some(snap) = self.session_snapshot(&sid) else {
                    return Some("目标会话不存在。".to_owned());
                };
                let proj_name = self
                    .get_project(&snap.record.project_id)
                    .map(|p| p.name)
                    .unwrap_or_else(|| "工作区".to_owned());
                self.set_weixin_remote_target(Some(snap.record.project_id), Some(sid.clone()));
                let outcome = self
                    .dispatch_to_specific_session(sid, prompt, from_user_id, context_token);
                let default_ack = match outcome {
                    PromptDispatchOutcome::Sent => {
                        format!("已转交【{proj_name} · {}】开始执行…", snap.record.title)
                    }
                    PromptDispatchOutcome::Steered => {
                        format!("已插入【{proj_name} · {}】当前轮次执行…", snap.record.title)
                    }
                    PromptDispatchOutcome::Queued | PromptDispatchOutcome::PrioritizedInQueue => {
                        format!("【{proj_name} · {}】正忙，已加入排队队列。", snap.record.title)
                    }
                };
                Some(ack.filter(|s| !s.trim().is_empty()).unwrap_or(default_ack))
            }
            BotAction::CreateSession {
                project_id,
                agent,
                title,
                prompt,
                ack,
            } => {
                let Some(pid) = self.resolve_project_id_fuzzy(&project_id) else {
                    return Some(format!("未找到匹配的项目（{project_id}），发「项目」可查看列表。"));
                };
                let proj_name = self
                    .get_project(&pid)
                    .map(|p| p.name)
                    .unwrap_or_else(|| pid.clone());
                let kind = agent
                    .as_deref()
                    .and_then(orchestrator::parse_agent_id)
                    .unwrap_or_else(|| self.agent_settings().default);
                match self
                    .create_session(&pid, kind, title, false, None, Vec::new())
                    .await
                {
                    Ok(rec) => {
                        self.set_weixin_remote_target(Some(pid), Some(rec.id.clone()));
                        if let Some(p) = prompt.filter(|s| !s.trim().is_empty()) {
                            let _ = self.dispatch_to_specific_session(
                                rec.id,
                                p,
                                from_user_id,
                                context_token,
                            );
                            Some(ack.filter(|s| !s.trim().is_empty()).unwrap_or_else(|| {
                                format!(
                                    "已在【{proj_name}】新建 {} 会话「{}」并开始执行…",
                                    rec.agent_kind.name(),
                                    rec.title
                                )
                            }))
                        } else {
                            Some(format!(
                                "已在【{proj_name}】新建 {} 会话「{}」。",
                                rec.agent_kind.name(),
                                rec.title
                            ))
                        }
                    }
                    Err(err) => Some(format!("在【{proj_name}】新建会话失败：{err}")),
                }
            }
            BotAction::SwitchAgent { session_id, agent } => {
                let Some(sid) = self.resolve_session_id_fuzzy(&session_id) else {
                    return Some(format!("未找到对应会话（{session_id}）。"));
                };
                let Some(kind) = orchestrator::parse_agent_id(&agent) else {
                    return Some(format!("不支持的智能体：{agent}（可选 agy / codex）。"));
                };
                if let Some(snap) = self.session_snapshot(&sid) {
                    self.set_weixin_remote_target(Some(snap.record.project_id), Some(sid.clone()));
                }
                Some(self.remote_switch_agent(kind))
            }
            BotAction::ResolvePermission {
                session_id,
                decision,
            } => {
                let Some(sid) = self.resolve_session_id_fuzzy(&session_id) else {
                    return Some("未找到对应的待审批会话。".to_owned());
                };
                let Some(snap) = self.session_snapshot(&sid) else {
                    return Some("目标会话不存在。".to_owned());
                };
                let Some(req) = snap.pending_permissions.first() else {
                    return Some(format!("会话「{}」当前没有待处理审批。", snap.record.title));
                };
                let is_deny = matches!(
                    decision.trim().to_ascii_lowercase().as_str(),
                    "deny" | "reject" | "no" | "拒绝"
                );
                // Voice safety guard: require explicit 1-step confirmation before approving via voice.
                if is_voice && !is_deny {
                    let tool_title = req
                        .tool_call
                        .title
                        .as_deref()
                        .unwrap_or(req.tool_call.name.as_str());
                    *self.remote.pending_confirm.lock().unwrap() = Some(PendingVoiceConfirmation {
                        effect: ConfirmedSideEffect::ResolvePermission {
                            session_id: sid,
                            decision,
                        },
                        expires_at: Instant::now() + VOICE_CONFIRM_TTL,
                    });
                    return Some(format!(
                        "🎙️ 语音防误触确认：即将放行「{}」的审批（{}）。\n请回复「确认」或 1 执行，回复「取消」放弃。",
                        snap.record.title, tool_title
                    ));
                }
                Some(self.execute_resolve_permission_on_session(&sid, &decision))
            }
            BotAction::StopSession { session_id } => {
                let Some(sid) = self.resolve_session_id_fuzzy(&session_id) else {
                    return Some("未找到要中止的会话。".to_owned());
                };
                let title = self
                    .session_snapshot(&sid)
                    .map(|s| s.record.title)
                    .unwrap_or_else(|| sid.clone());
                if is_voice {
                    *self.remote.pending_confirm.lock().unwrap() = Some(PendingVoiceConfirmation {
                        effect: ConfirmedSideEffect::StopSession { session_id: sid },
                        expires_at: Instant::now() + VOICE_CONFIRM_TTL,
                    });
                    return Some(format!(
                        "🎙️ 语音防误触确认：即将中止会话「{title}」的当前任务。\n请回复「确认」执行，回复「取消」放弃。"
                    ));
                }
                match self.cancel_turn(&sid) {
                    Ok(()) => Some(format!("已发送中止信号给会话「{title}」。")),
                    Err(err) => Some(format!("中止失败：{err}")),
                }
            }
            BotAction::SetMode { mode, session_id } => {
                if let Some(sid) = session_id
                    .as_deref()
                    .and_then(|s| self.resolve_session_id_fuzzy(s))
                    && let Some(snap) = self.session_snapshot(&sid)
                {
                    self.set_weixin_remote_target(Some(snap.record.project_id), Some(sid));
                }
                Some(self.remote_set_mode_command(mode))
            }
        }
    }

    fn resolve_project_id_fuzzy(&self, query: &str) -> Option<String> {
        let projects = self.remote_non_wiki_projects();
        let trimmed = query.trim();
        if let Some(exact) = projects.iter().find(|p| p.id == trimmed) {
            return Some(exact.id.clone());
        }
        let lower = trimmed.to_lowercase();
        projects
            .iter()
            .find(|p| p.name.to_lowercase() == lower)
            .or_else(|| {
                projects
                    .iter()
                    .find(|p| p.name.to_lowercase().contains(&lower) || p.id.starts_with(trimmed))
            })
            .map(|p| p.id.clone())
    }

    fn resolve_session_id_fuzzy(&self, query: &str) -> Option<String> {
        let trimmed = query.trim();
        if self.session_snapshot(trimmed).is_some() {
            return Some(trimmed.to_owned());
        }
        let lower = trimmed.to_lowercase();
        let sessions = self.sessions.read().expect("sessions lock");
        sessions
            .values()
            .find(|s| {
                !s.record.archived
                    && (s.record.id.starts_with(trimmed)
                        || s.record.title.to_lowercase().contains(&lower))
            })
            .map(|s| s.record.id.clone())
    }

    fn execute_resolve_permission_on_session(&self, sid: &str, decision: &str) -> String {
        let Some(snap) = self.session_snapshot(sid) else {
            return "目标会话不存在。".to_owned();
        };
        let Some(req) = snap.pending_permissions.first().cloned() else {
            return format!("会话「{}」当前没有待处理审批。", snap.record.title);
        };
        let trimmed = decision.trim();
        let lower = trimmed.to_ascii_lowercase();
        let chosen_id = if let Ok(num) = trimmed.parse::<usize>()
            && num >= 1
            && num <= req.options.len()
        {
            Some(req.options[num - 1].option_id.clone())
        } else if matches!(lower.as_str(), "deny" | "reject" | "no" | "拒绝") {
            req.select_reject_option_id()
        } else {
            req.select_allow_option_id()
        };
        let Some(opt_id) = chosen_id else {
            return "未能匹配对应审批选项，请直接回复选项数字。".to_owned();
        };
        let opt_name = req
            .options
            .iter()
            .find(|o| o.option_id == opt_id)
            .map(|o| o.name.clone())
            .unwrap_or_else(|| opt_id.clone());
        match self.respond_permission(sid, req.request_id, &opt_id) {
            Ok(()) => format!("已审批【{}】：{opt_name}", snap.record.title),
            Err(err) => format!("提交审批失败：{err}"),
        }
    }

    async fn summarize_reply_for_mobile(
        self: &Arc<Self>,
        project_name: &str,
        session_title: &str,
        raw_reply: &str,
    ) -> String {
        let prompt =
            orchestrator::build_mobile_summary_prompt(project_name, session_title, raw_reply);
        match self.run_ephemeral_bot_prompt(prompt, 25, false).await {
            Ok(summary) if !summary.trim().is_empty() => summary.trim().to_owned(),
            _ => {
                let mut chars = raw_reply.trim().chars();
                let preview: String = chars.by_ref().take(520).collect();
                if chars.next().is_some() {
                    format!("{preview}…")
                } else {
                    preview
                }
            }
        }
    }

    fn preferred_bot_env_for_agent(&self, kind: AgentKind) -> ExecutionEnv {
        let settings = self.agent_settings();
        if let Some(cfg) = settings.agents.get(&kind) {
            if cfg.local_path.is_some() {
                return ExecutionEnv::Local;
            }
            if let Some(distro) = cfg.wsl_paths.keys().next() {
                return ExecutionEnv::Wsl {
                    distro: distro.clone(),
                };
            }
        }
        if let Some(pid) = self.resolve_remote_project_id()
            && let Some(p) = self.get_project(&pid)
        {
            return p.env;
        }
        for p in self.remote_non_wiki_projects() {
            if matches!(p.env, ExecutionEnv::Wsl { .. }) {
                return p.env;
            }
        }
        ExecutionEnv::Local
    }

    /// Runs an Orchestrator Bot prompt inside the dedicated default Bot workspace (`bot-workspace`).
    /// When `allow_workspace_tools` is true, tool permissions follow the user's configured
    /// `bot_mode_id` (auto / accept-edits / default interactive approval / plan).
    async fn run_ephemeral_bot_prompt(
        self: &Arc<Self>,
        prompt_text: String,
        timeout_secs: u64,
        allow_workspace_tools: bool,
    ) -> Result<String> {
        let settings = self.agent_settings();
        let bot_ws_host = self.ensure_bot_workspace()?;
        let preferred_kind = self.resolved_bot_agent_kind();

        let mut candidate_envs: Vec<ExecutionEnv> =
            vec![self.preferred_bot_env_for_agent(preferred_kind)];
        if !candidate_envs.contains(&ExecutionEnv::Local) {
            candidate_envs.push(ExecutionEnv::Local);
        }
        for p in self.remote_non_wiki_projects() {
            if !candidate_envs.contains(&p.env) {
                candidate_envs.push(p.env);
            }
        }

        let (preferred_mode, preferred_model, preferred_thought) = {
            let cfg = self.remote.config.read().unwrap();
            (
                cfg.bot_mode_id.clone(),
                cfg.bot_model_id.clone(),
                cfg.bot_thought_level.clone(),
            )
        };
        let mut agent_order = vec![preferred_kind];
        if !agent_order.contains(&settings.default) {
            agent_order.push(settings.default);
        }
        for kind in settings.enabled() {
            if !agent_order.contains(&kind) {
                agent_order.push(kind);
            }
        }

        let mut chosen: Option<(AgentKind, ExecutionEnv, String, String)> = None;
        for env in &candidate_envs {
            for &kind in &agent_order {
                if let Ok(binary) = self.binary(kind, env).await {
                    let cwd = env.to_env_path(&bot_ws_host);
                    chosen = Some((kind, env.clone(), cwd, binary));
                    break;
                }
            }
            if chosen.is_some() {
                break;
            }
        }
        let (kind, env, cwd, binary) =
            chosen.ok_or_else(|| anyhow!("未检测到已启用的可用智能体 CLI"))?;

        let provider_full_access = self.provider(kind).full_access_mode().map(str::to_owned);
        let Connection { client, mut events } = self
            .provider(kind)
            .connect(Target {
                env: &env,
                binary: &binary,
                cwd: &cwd,
            })
            .await?;

        let this_for_events = Arc::clone(self);
        let effective_mode = if kind == preferred_kind {
            preferred_mode
                .as_deref()
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(str::to_owned)
        } else {
            None
        };

        let run_result: Result<String> = tokio::time::timeout(
            Duration::from_secs(timeout_secs),
            async {
                let started_config = client.start(&cwd, None).await?;
                if !started_config.available_models.is_empty() {
                    *self.remote.bot_config.write().unwrap() = (Some(kind), started_config.clone());
                    let _ = self.events_tx.send(WorkbenchEvent::RemoteStatusChanged);
                }
                let mut native_id = None;
                while let Ok(ev) = events.try_recv() {
                    if let AgentEvent::SessionInitialized { session_id, .. } = ev {
                        native_id = Some(session_id);
                    }
                }
                let native_id = native_id.context("总控临时会话未返回会话 ID")?;

                // Apply the user's chosen Bot permission mode when matching the selected CLI.
                let active_mode = effective_mode
                    .clone()
                    .or_else(|| started_config.mode.clone());
                if let Some(mode_val) = effective_mode.as_deref()
                    && started_config.mode.as_deref() != Some(mode_val)
                {
                    let _ = client
                        .configure(&native_id, ConfigKey::Mode, mode_val)
                        .await;
                }

                // Apply the user's chosen Bot model (when matching the selected CLI), and
                // defensively pick the first valid model if the CLI returned an unset/empty model.
                let desired_model = if kind == preferred_kind {
                    preferred_model
                        .as_deref()
                        .map(str::trim)
                        .filter(|v| !v.is_empty())
                } else {
                    None
                };
                let model_to_apply: Option<String> = match desired_model {
                    Some(m) if started_config.model.as_deref() != Some(m) => Some(m.to_owned()),
                    None if started_config
                        .model
                        .as_deref()
                        .is_none_or(|m| m.trim().is_empty()) =>
                    {
                        started_config
                            .available_models
                            .first()
                            .map(|opt| opt.value.clone())
                    }
                    _ => None,
                };
                if let Some(model_val) = model_to_apply {
                    let _ = client
                        .configure(&native_id, ConfigKey::Model, &model_val)
                        .await;
                }

                // Apply user's preferred reasoning effort (defaulting to `low` for snappy
                // orchestration responses when supported by the active model).
                let desired_thought = if kind == preferred_kind {
                    preferred_thought
                        .as_deref()
                        .map(str::trim)
                        .filter(|v| !v.is_empty())
                        .unwrap_or("low")
                } else {
                    "low"
                };
                let thought_supported = started_config.available_thought_levels.is_empty()
                    || started_config
                        .available_thought_levels
                        .iter()
                        .any(|o| o.value == desired_thought);
                if thought_supported {
                    let _ = client
                        .configure(&native_id, ConfigKey::ThoughtLevel, desired_thought)
                        .await;
                }

                let client_for_events = Arc::clone(&client);
                let collector = tokio::spawn(async move {
                    let mut buf = String::new();
                    while let Some(ev) = events.recv().await {
                        match ev {
                            AgentEvent::MessageDelta { text, .. } => buf.push_str(&text),
                            AgentEvent::PermissionRequested { request } => {
                                if !allow_workspace_tools
                                    || active_mode.as_deref() == Some("plan")
                                {
                                    if let Some(reject) = request.select_reject_option_id() {
                                        let _ = client_for_events
                                            .respond_permission(request.request_id, &reject);
                                    }
                                } else if active_mode.as_deref() == provider_full_access.as_deref()
                                    || (active_mode.as_deref() == Some("accept-edits")
                                        && is_bot_file_tool_request(&request))
                                {
                                    if let Some(allow) = request.select_allow_option_id() {
                                        let _ = client_for_events
                                            .respond_permission(request.request_id, &allow);
                                    }
                                } else {
                                    *this_for_events
                                        .remote
                                        .bot_pending_permission
                                        .lock()
                                        .unwrap() = Some((request, Arc::clone(&client_for_events)));
                                    let _ = this_for_events
                                        .events_tx
                                        .send(WorkbenchEvent::RemoteStatusChanged);
                                }
                            }
                            AgentEvent::PermissionResolved { request_id, .. } => {
                                let mut guard = this_for_events
                                    .remote
                                    .bot_pending_permission
                                    .lock()
                                    .unwrap();
                                if guard
                                    .as_ref()
                                    .is_some_and(|(req, _)| req.request_id == request_id)
                                {
                                    *guard = None;
                                    let _ = this_for_events
                                        .events_tx
                                        .send(WorkbenchEvent::RemoteStatusChanged);
                                }
                            }
                            AgentEvent::TurnFinished { .. } | AgentEvent::ProcessExited { .. } => {
                                break;
                            }
                            _ => {}
                        }
                    }
                    buf
                });
                client
                    .prompt(
                        &native_id,
                        PromptInput {
                            text: prompt_text,
                            images: Vec::new(),
                        },
                    )
                    .await?;
                let collected = collector.await.unwrap_or_default();
                Ok(collected.trim().to_owned())
            },
        )
        .await
        .context("总控管家响应超时")
        .and_then(|res| res);

        if self.remote.bot_pending_permission.lock().unwrap().take().is_some() {
            let _ = self.events_tx.send(WorkbenchEvent::RemoteStatusChanged);
        }
        let _ = tokio::time::timeout(Duration::from_secs(3), client.shutdown()).await;
        run_result
    }

    fn dispatch_to_specific_session(
        self: &Arc<Self>,
        sid: String,
        prompt_text: String,
        from_user_id: &str,
        context_token: &str,
    ) -> PromptDispatchOutcome {
        let baseline_len = self
            .session_snapshot(&sid)
            .map(|s| s.timeline.len())
            .unwrap_or(0);

        {
            let mut guard = self.remote.watched.lock().unwrap();
            guard.insert(
                sid.clone(),
                WatchedSession {
                    baseline_timeline_len: baseline_len,
                    sent_permission_ids: HashSet::new(),
                    context_token: context_token.to_owned(),
                    to_user_id: from_user_id.to_owned(),
                    saw_active: false,
                },
            );
        }

        self.ensure_bot_event_watcher_started();
        self.spawn_send_prompt_with_sessions(
            sid,
            prompt_text.clone(),
            prompt_text,
            Vec::new(),
            Vec::new(),
            Vec::new(),
            PromptDelivery::QueueIfBusy,
        )
    }

    async fn remote_dispatch_prompt(
        self: &Arc<Self>,
        prompt_text: String,
        from_user_id: &str,
        context_token: &str,
    ) -> Option<String> {
        let sid = match self.resolve_remote_session_id() {
            Some(id) => id,
            None => {
                let Some(pid) = self.resolve_remote_project_id() else {
                    return Some(
                        "当前 AIO 中还没有工作区项目，请先在电脑端添加一个项目后再发消息。"
                            .to_owned(),
                    );
                };
                let agent = self.agent_settings().default;
                match self
                    .create_session(&pid, agent, None, false, None, Vec::new())
                    .await
                {
                    Ok(rec) => {
                        self.set_weixin_remote_target(Some(pid), Some(rec.id.clone()));
                        rec.id
                    }
                    Err(err) => return Some(format!("自动新建会话失败：{err}")),
                }
            }
        };

        let outcome =
            self.dispatch_to_specific_session(sid, prompt_text, from_user_id, context_token);

        match outcome {
            PromptDispatchOutcome::Sent => Some("已收到，正在执行…".to_owned()),
            PromptDispatchOutcome::Steered => Some("已插入当前任务执行…".to_owned()),
            PromptDispatchOutcome::Queued | PromptDispatchOutcome::PrioritizedInQueue => {
                Some("当前会话正忙，已加入排队队列。".to_owned())
            }
        }
    }
}

fn is_bot_file_tool_request(request: &PermissionRequest) -> bool {
    let kind = request
        .tool_call
        .kind
        .as_deref()
        .unwrap_or_default()
        .to_ascii_lowercase();
    let name = request.tool_call.name.to_ascii_lowercase();
    let is_shell = kind.contains("exec")
        || kind.contains("command")
        || kind.contains("shell")
        || kind.contains("terminal")
        || name.contains("command")
        || name.contains("shell")
        || name.contains("bash");
    !is_shell
        && (kind.contains("edit")
            || kind.contains("write")
            || kind.contains("read")
            || kind.contains("file")
            || name.contains("file")
            || name.contains("edit")
            || name.contains("write")
            || name.contains("read"))
}

fn extract_turn_reply(
    timeline: &[TimelineItem],
    baseline_len: usize,
    status: SessionStatus,
) -> Option<String> {
    let start = baseline_len.min(timeline.len());
    let slice = &timeline[start..];

    let mut assistant_parts = Vec::new();
    let mut error_parts = Vec::new();
    for item in slice {
        match item {
            TimelineItem::AssistantMessage { text, .. } if !text.trim().is_empty() => {
                assistant_parts.push(text.trim().to_owned());
            }
            TimelineItem::SystemNotice { level, message }
                if matches!(level, crate::models::NoticeLevel::Error)
                    && !message.trim().is_empty() =>
            {
                error_parts.push(message.trim().to_owned());
            }
            _ => {}
        }
    }

    if !assistant_parts.is_empty() {
        Some(assistant_parts.join("\n\n"))
    } else if !error_parts.is_empty() {
        Some(format!("执行异常：{}", error_parts.join("\n")))
    } else if status == SessionStatus::Error {
        Some("本轮执行发生异常，请在电脑端 AIO 查看详情。".to_owned())
    } else {
        None
    }
}

#[cfg(test)]
mod bot_workspace_tests {
    use super::*;

    #[test]
    fn ensure_bot_workspace_layout_creates_starters_without_overwriting_existing_notes() {
        let dir = std::env::temp_dir().join(format!(
            "aio-bot-ws-test-{}",
            uuid::Uuid::new_v4()
        ));
        ensure_bot_workspace_layout(&dir).expect("initial layout should succeed");
        assert!(dir.join("MEMORY.md").is_file());
        assert!(dir.join("NOTES.md").is_file());
        assert!(dir.join("scratch").is_dir());

        let custom = "# 自定义记录\n- 保留我的笔记\n";
        std::fs::write(dir.join("NOTES.md"), custom).expect("write custom notes");
        ensure_bot_workspace_layout(&dir).expect("idempotent layout should succeed");
        assert_eq!(
            std::fs::read_to_string(dir.join("NOTES.md")).expect("read notes"),
            custom
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
