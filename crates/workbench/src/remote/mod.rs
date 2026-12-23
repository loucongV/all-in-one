//! Remote IM control bridge for `WorkbenchService`, starting with WeChat official
//! ClawBot / iLink protocol (`ilinkai.weixin.qq.com`).
//!
//! Security invariants:
//! - `bot_token` is stored exclusively in `OsSecretStore` (OS keyring / DPAPI), never in SQLite.
//! - Strict single-user whitelist: only messages from the bound `ilink_user_id` are accepted.
//! - Sensitive agent operations keep interactive approval semantics (routed to WeChat for 1-digit reply).

pub mod ilink;
pub mod router;

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use aio_agent::{AgentKind, ConfigKey, RpcId};
use aio_platform::OsSecretStore;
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
pub use router::{
    PendingPickerKind, RemoteCommand, WECHAT_MAX_REPLY_CHARS, format_permission_prompt,
    format_remote_help, mask_user_id, parse_remote_command, split_wechat_chunks,
};

const WEIXIN_TOKEN_SECRET_KEY: &str = "weixin_ilink_bot_token";
const MAX_ACTIVITY_ENTRIES: usize = 24;
const PICKER_TTL: Duration = Duration::from_secs(120);

/// Non-secret WeChat iLink binding metadata persisted in SQLite `app_kv`.
/// The bearer `bot_token` is persisted separately in [`OsSecretStore`].
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct WeixinRemoteConfig {
    pub enabled: bool,
    pub base_url: String,
    pub ilink_bot_id: String,
    pub ilink_user_id: String,
    pub get_updates_buf: String,
    pub last_context_token: Option<String>,
    pub active_project_id: Option<String>,
    pub active_session_id: Option<String>,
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

/// Read-only snapshot rendered by Settings → 远程控制 and the global status bar.
#[derive(Debug, Clone)]
pub struct WeixinRemoteSnapshot {
    pub state: RemoteConnectionState,
    pub bound: bool,
    pub enabled: bool,
    pub user_id_masked: Option<String>,
    pub bot_id: Option<String>,
    pub active_project_id: Option<String>,
    pub active_session_id: Option<String>,
    pub activities: Vec<RemoteActivityEntry>,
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

pub(crate) struct RemoteBridge {
    secrets: OsSecretStore,
    config: RwLock<WeixinRemoteConfig>,
    state: RwLock<RemoteConnectionState>,
    activities: RwLock<Vec<RemoteActivityEntry>>,
    watched: Mutex<HashMap<String, WatchedSession>>,
    pending_picker: Mutex<Option<PendingPicker>>,
    qr_task: Mutex<Option<JoinHandle<()>>>,
    worker_task: Mutex<Option<JoinHandle<()>>>,
}

impl RemoteBridge {
    pub fn new(secrets: OsSecretStore, config: WeixinRemoteConfig) -> Self {
        let initial_state = if !config.is_bound() {
            RemoteConnectionState::Unbound
        } else if config.enabled {
            RemoteConnectionState::Connecting
        } else {
            RemoteConnectionState::Paused
        };
        Self {
            secrets,
            config: RwLock::new(config),
            state: RwLock::new(initial_state),
            activities: RwLock::new(Vec::new()),
            watched: Mutex::new(HashMap::new()),
            pending_picker: Mutex::new(None),
            qr_task: Mutex::new(None),
            worker_task: Mutex::new(None),
        }
    }

    pub fn should_auto_start(&self) -> bool {
        let cfg = self.config.read().unwrap();
        cfg.is_bound() && cfg.enabled
    }

    pub fn snapshot(&self) -> WeixinRemoteSnapshot {
        let cfg = self.config.read().unwrap().clone();
        let state = self.state.read().unwrap().clone();
        let activities = self.activities.read().unwrap().clone();
        WeixinRemoteSnapshot {
            state,
            bound: cfg.is_bound(),
            enabled: cfg.enabled,
            user_id_masked: cfg
                .is_bound()
                .then(|| mask_user_id(&cfg.ilink_user_id)),
            bot_id: (!cfg.ilink_bot_id.trim().is_empty()).then_some(cfg.ilink_bot_id),
            active_project_id: cfg.active_project_id,
            active_session_id: cfg.active_session_id,
            activities,
        }
    }

    pub fn shutdown(&self) {
        if let Some(h) = self.qr_task.lock().unwrap().take() {
            h.abort();
        }
        if let Some(h) = self.worker_task.lock().unwrap().take() {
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
    /// Returns the current WeChat iLink remote control state and recent activity log.
    pub fn weixin_remote_snapshot(&self) -> WeixinRemoteSnapshot {
        self.remote.snapshot()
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

    /// Updates the default project/session target routed from WeChat messages.
    pub fn set_weixin_remote_target(
        &self,
        project_id: Option<String>,
        session_id: Option<String>,
    ) {
        let mut cfg = self.remote.config.read().unwrap().clone();
        if !cfg.is_bound() {
            return;
        }
        cfg.active_project_id = project_id;
        cfg.active_session_id = session_id;
        let _ = self.repo.save_weixin_remote_config(&cfg);
        *self.remote.config.write().unwrap() = cfg;
        let _ = self.events_tx.send(WorkbenchEvent::RemoteStatusChanged);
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

        let cfg = WeixinRemoteConfig {
            enabled: true,
            base_url: creds.base_url,
            ilink_bot_id: creds.ilink_bot_id,
            ilink_user_id: creds.ilink_user_id.clone(),
            get_updates_buf: String::new(),
            last_context_token: None,
            active_project_id: existing_project,
            active_session_id: existing_session,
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

        // Spawn event-bridge subtask to forward pending permissions and final assistant replies.
        let event_svc = Arc::clone(&self);
        let event_client = client.clone();
        let event_token = token.clone();
        let event_task = tokio::spawn(async move {
            event_svc
                .run_weixin_event_forwarder(event_client, event_token)
                .await;
        });
        struct AbortOnDrop(JoinHandle<()>);
        impl Drop for AbortOnDrop {
            fn drop(&mut self) {
                self.0.abort();
            }
        }
        let _event_guard = AbortOnDrop(event_task);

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
                            &msg.from_user_id,
                            &msg.context_token,
                            &msg.text,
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
        from_user_id: &str,
        context_token: &str,
        text: &str,
    ) {
        self.remote
            .push_activity(RemoteDirection::Inbound, text, &self.events_tx);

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

        let reply: Option<String> = match command {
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
            RemoteCommand::Status => Some(self.format_remote_status()),
            RemoteCommand::Stop => Some(self.remote_stop_active_turn()),
            RemoteCommand::ApproveIndex(idx) => {
                Some(self.remote_resolve_permission_by_index(idx))
            }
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
            RemoteCommand::Prompt(prompt_text) => {
                self.remote_dispatch_prompt(prompt_text, from_user_id, context_token)
                    .await
            }
        };

        if let Some(reply_text) = reply {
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

    async fn run_weixin_event_forwarder(
        self: Arc<Self>,
        client: IlinkClient,
        token: String,
    ) {
        let mut rx = self.subscribe();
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
                        let base_url = self.remote.config.read().unwrap().base_url.clone();
                        for (to_user, ctx_token, msg) in outbound {
                            self.send_weixin_reply_chunked(
                                &client, &base_url, &token, &to_user, &ctx_token, &msg,
                            )
                            .await;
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

        let outcome = self.spawn_send_prompt_with_sessions(
            sid,
            prompt_text.clone(),
            prompt_text,
            Vec::new(),
            Vec::new(),
            Vec::new(),
            PromptDelivery::QueueIfBusy,
        );

        match outcome {
            PromptDispatchOutcome::Sent => Some("已收到，正在执行…".to_owned()),
            PromptDispatchOutcome::Steered => Some("已插入当前任务执行…".to_owned()),
            PromptDispatchOutcome::Queued | PromptDispatchOutcome::PrioritizedInQueue => {
                Some("当前会话正忙，已加入排队队列。".to_owned())
            }
        }
    }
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
