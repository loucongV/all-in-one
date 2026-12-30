//! AIO Bot Persistent Workspace & Pure WeChat iLink I/O Bridge.
//!
//! Architecture:
//! - Bot runs as a first-class persistent AIO session inside the hidden internal project
//!   [`BOT_PROJECT_ID`] backed by `<app_data_dir>/bot-workspace` (`AGENTS.md`, `MEMORY.md`,
//!   `NOTES.md`, `scratch/`).
//! - Cross-project orchestration, Knowledge Base (Wiki) search, and zero-plaintext credential
//!   broker tools are exposed to `BOT_PROJECT_ID` via the in-process authenticated MCP server
//!   ([`mcp_server::WorkbenchMcpHub`]). Regular coding & Wiki sessions mount a strictly scoped
//!   per-session `aio_workbench` MCP server (wiki capture, `@`-authorized credential broker, and
//!   optional `aio_todo_*`).
//! - Personal WeChat (ClawBot / iLink) acts purely as a mobile voice/text I/O transport adapter
//!   connected to the active Bot session (plus forwarding child-session replies & approvals).

mod approvals;
pub mod ilink;
pub mod mcp_server;
pub mod orchestrator;
pub mod router;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use aio_agent::{AgentKind, RpcId};
use aio_platform::{ExecutionEnv, OsSecretStore};
use anyhow::{Context, Result, anyhow};
use serde::{Deserialize, Serialize};
use tokio::task::JoinHandle;

use crate::models::{
    ProjectRecord, SessionRecord, SessionStatus, TimelineItem, WorkbenchEvent,
};
use crate::service::{PromptDelivery, PromptDispatchOutcome, WorkbenchService};
use crate::wiki::WIKI_PROJECT_ID;

pub use ilink::{
    DEFAULT_ILINK_BASE_URL, IlinkClient, IlinkError, QrCodeTicket, QrMatrix, QrPollStatus,
    WeixinBindingCredentials, encode_qr_matrix,
};
pub use mcp_server::{
    AuthorizedCredentialRef, CredentialBindingRef, TOOL_DB_QUERY, TOOL_EXEC_WITH_SECRETS,
    TOOL_SSH_EXEC,
};
pub use orchestrator::{
    InspectDetailLevel, WECHAT_DIRECT_REPLY_THRESHOLD, build_l0_workspace_index, compact_excerpt,
    extract_session_content_for_bot,
};
pub use router::{
    WECHAT_MAX_REPLY_CHARS, format_permission_prompt_with_code, mask_user_id, split_wechat_chunks,
};

/// Reserved internal project ID for the persistent global Bot workspace (`bot-workspace`).
/// Hidden from `list_projects()` and regular coding session lists (same pattern as `WIKI_PROJECT_ID`).
pub const BOT_PROJECT_ID: &str = "__aio_bot_workspace__";

/// Returns `true` for internal AIO projects (`WIKI_PROJECT_ID`, `BOT_PROJECT_ID`) that should
/// remain hidden from regular user coding project lists.
pub fn is_internal_project_id(project_id: &str) -> bool {
    matches!(project_id, WIKI_PROJECT_ID | BOT_PROJECT_ID)
}

const WEIXIN_TOKEN_SECRET_KEY: &str = "weixin_ilink_bot_token";
const MAX_ACTIVITY_ENTRIES: usize = 24;

const LEGACY_DEFAULT_BOT_AGENTS_MDS: &[&str] = &[
    // v1 (initial Bot workspace default, prior to WeChat image tool)
    r#"# AIO 全局总助 Bot 运行规范

你是 **All-in-One (AIO)** 的全局总助 Bot，同时服务桌面端右侧 Bot 面板与绑定的个人微信（语音/文字）。

## 1. 你的专属默认空间（当前工作目录）
- `MEMORY.md`：记录用户的长期偏好、常用约定与跨项目背景信息。
- `NOTES.md`：记录日常随手记、会议纪要、待办清单与整理内容。
- `scratch/`：存放临时草稿、整理报告与对比文档。
- 当用户让你「记一下 / 写备忘 / 建待办 / 写文档 / 查之前记了什么」时，可直接读写当前目录下的 Markdown 文件，完成后简洁告知写入或读取的文件位置。

## 2. 跨项目调度、知识库与凭据（专属 `aio_orchestrator` MCP 工具）
你独占接入了 AIO 内置 MCP 服务，优先调用以下工具协作，**切勿直接修改其他代码项目的源码**：
- **项目与会话**：`aio_list_workspaces`、`aio_inspect_session`、`aio_dispatch_task`、`aio_create_session`、`aio_check_diff`、`aio_resolve_permission`、`aio_stop_session`、`aio_switch_agent`。
- **知识库（LLM Wiki）**：`aio_wiki_list`、`aio_wiki_search`、`aio_wiki_read`、`aio_wiki_save_raw`。
- **常用片段 / 主机 / 数据库**：`aio_vault_search`、`aio_list_hosts_and_databases`、`aio_get_secret`（仅限非生产环境，生产凭据由系统硬拦截）。

## 3. 安全红线
- **严禁泄露密钥**：通过 `aio_get_secret` 获取的任何明文密码、Token 或私钥，严禁写入 `MEMORY.md`、`NOTES.md`、知识库或源码文件，也严禁在回复中明文回发到微信。
- 回复保持精炼清晰、重点前置，同时兼顾桌面阅读与手机微信扫读体验。
"#,
    // v2 (with WeChat image tool, prior to session-reuse-first scheduling rule)
    r#"# AIO 全局总助 Bot 运行规范

你是 **All-in-One (AIO)** 的全局总助 Bot，同时服务桌面端右侧 Bot 面板与绑定的个人微信（语音/文字）。

## 1. 你的专属默认空间（当前工作目录）
- `MEMORY.md`：记录用户的长期偏好、常用约定与跨项目背景信息。
- `NOTES.md`：记录日常随手记、会议纪要、待办清单与整理内容。
- `scratch/`：存放临时草稿、整理报告与对比文档。
- 当用户让你「记一下 / 写备忘 / 建待办 / 写文档 / 查之前记了什么」时，可直接读写当前目录下的 Markdown 文件，完成后简洁告知写入或读取的文件位置。

## 2. 跨项目调度、知识库与凭据（专属 `aio_orchestrator` MCP 工具）
你独占接入了 AIO 内置 MCP 服务，优先调用以下工具协作，**切勿直接修改其他代码项目的源码**：
- **项目与会话**：`aio_list_workspaces`、`aio_inspect_session`、`aio_dispatch_task`、`aio_create_session`、`aio_check_diff`、`aio_resolve_permission`、`aio_stop_session`、`aio_switch_agent`。
- **微信发图**：`aio_send_weixin_image`（将本机截图、图表或生成的图片直接发送到已绑定的微信；回复中以 Markdown `![](路径)` 或本地图片路径引用存在的文件时也会自动附带发图）。
- **知识库（LLM Wiki）**：`aio_wiki_list`、`aio_wiki_search`、`aio_wiki_read`、`aio_wiki_save_raw`。
- **常用片段 / 主机 / 数据库**：`aio_vault_search`、`aio_list_hosts_and_databases`、`aio_get_secret`（仅限非生产环境，生产凭据由系统硬拦截）。

## 3. 安全红线
- **严禁泄露密钥**：通过 `aio_get_secret` 获取的任何明文密码、Token 或私钥，严禁写入 `MEMORY.md`、`NOTES.md`、知识库或源码文件，也严禁在回复中明文回发到微信。
- 回复保持精炼清晰、重点前置，同时兼顾桌面阅读与手机微信扫读体验。
"#,
    // v3 (with session-reuse-first scheduling rule, prior to retiring plaintext aio_get_secret)
    r#"# AIO 全局总助 Bot 运行规范

你是 **All-in-One (AIO)** 的全局总助 Bot，同时服务桌面端右侧 Bot 面板与绑定的个人微信（语音/文字）。

## 1. 你的专属默认空间（当前工作目录）
- `MEMORY.md`：记录用户的长期偏好、常用约定与跨项目背景信息。
- `NOTES.md`：记录日常随手记、会议纪要、待办清单与整理内容。
- `scratch/`：存放临时草稿、整理报告与对比文档。
- 当用户让你「记一下 / 写备忘 / 建待办 / 写文档 / 查之前记了什么」时，可直接读写当前目录下的 Markdown 文件，完成后简洁告知写入或读取的文件位置。

## 2. 跨项目调度、知识库与凭据（专属 `aio_orchestrator` MCP 工具）
你独占接入了 AIO 内置 MCP 服务，优先调用以下工具协作，**切勿直接修改其他代码项目的源码**：
- **项目与会话**：`aio_list_workspaces`、`aio_inspect_session`、`aio_dispatch_task`、`aio_create_session`、`aio_check_diff`、`aio_resolve_permission`、`aio_stop_session`、`aio_switch_agent`。
- **会话复用优先原则（重要）**：
  1. 跨项目派发任务前，**必须先调用 `aio_list_workspaces`** 查看目标项目下现有的活跃会话（标题、状态与最近问答）。
  2. **默认优先复用现存会话（调用 `aio_dispatch_task`）**：只要目标项目存在主题相关、最近活跃或唯一的活跃会话，就直接向该会话派发/追问，保留既有上下文，不要随手拉起新会话。
  3. **仅在以下情况才调用 `aio_create_session` 新建会话**：目标项目目前没有任何活跃会话；用户明确要求「新开/新建会话」或指定新 CLI 且不想切换原会话；或新任务与现有会话主题完全无关、需要隔离上下文。
- **微信发图**：`aio_send_weixin_image`（将本机截图、图表或生成的图片直接发送到已绑定的微信；回复中以 Markdown `![](路径)` 或本地图片路径引用存在的文件时也会自动附带发图）。
- **知识库（LLM Wiki）**：`aio_wiki_list`、`aio_wiki_search`、`aio_wiki_read`、`aio_wiki_save_raw`。
- **常用片段 / 主机 / 数据库**：`aio_vault_search`、`aio_list_hosts_and_databases`、`aio_get_secret`（仅限非生产环境，生产凭据由系统硬拦截）。

## 3. 安全红线
- **严禁泄露密钥**：通过 `aio_get_secret` 获取的任何明文密码、Token 或私钥，严禁写入 `MEMORY.md`、`NOTES.md`、知识库或源码文件，也严禁在回复中明文回发到微信。
- 回复保持精炼清晰、重点前置，同时兼顾桌面阅读与手机微信扫读体验。
"#,
];

const DEFAULT_BOT_AGENTS_MD: &str = r#"# AIO 全局总助 Bot 运行规范

你是 **All-in-One (AIO)** 的全局总助 Bot，同时服务桌面端右侧 Bot 面板与绑定的个人微信（语音/文字）。

## 1. 你的专属默认空间（当前工作目录）
- `MEMORY.md`：记录用户的长期偏好、常用约定与跨项目背景信息。
- `NOTES.md`：记录日常随手记、会议纪要、待办清单与整理内容。
- `scratch/`：存放临时草稿、整理报告与对比文档。
- 当用户让你「记一下 / 写备忘 / 建待办 / 写文档 / 查之前记了什么」时，可直接读写当前目录下的 Markdown 文件，完成后简洁告知写入或读取的文件位置。

## 2. 跨项目调度、知识库与零明文托管执行（专属 `aio_orchestrator` MCP 工具）
你独占接入了 AIO 内置 MCP 服务，优先调用以下工具协作，**切勿直接修改其他代码项目的源码**：
- **项目与会话**：`aio_list_workspaces`、`aio_inspect_session`、`aio_dispatch_task`、`aio_create_session`、`aio_check_diff`、`aio_resolve_permission`、`aio_stop_session`、`aio_switch_agent`。
- **会话复用优先原则（重要）**：
  1. 跨项目派发任务前，**必须先调用 `aio_list_workspaces`** 查看目标项目下现有的活跃会话（标题、状态与最近问答）。
  2. **默认优先复用现存会话（调用 `aio_dispatch_task`）**：只要目标项目存在主题相关、最近活跃或唯一的活跃会话，就直接向该会话派发/追问，保留既有上下文，不要随手拉起新会话。
  3. **仅在以下情况才调用 `aio_create_session` 新建会话**：目标项目目前没有任何活跃会话；用户明确要求「新开/新建会话」或指定新 CLI 且不想切换原会话；或新任务与现有会话主题完全无关、需要隔离上下文。
- **微信发图**：`aio_send_weixin_image`（将本机截图、图表或生成的图片直接发送到已绑定的微信；回复中以 Markdown `![](路径)` 或本地图片路径引用存在的文件时也会自动附带发图）。
- **知识库（LLM Wiki）**：`aio_wiki_list`、`aio_wiki_search`、`aio_wiki_read`、`aio_wiki_save_raw`。
- **常用片段 / 主机 / 数据库（零明文托管）**：
  - 元数据检索：`aio_vault_search`、`aio_list_hosts_and_databases`（不返回明文密码）。
  - 远端命令：`aio_ssh_exec(host_id, command)`（使用 AIO 本地托管凭据直连执行）。
  - 查库/Redis：`aio_db_query(db_id, query)`（原生执行并遵守只读保护）。
  - 本地脚本注入：`aio_exec_with_secrets(command, env_bindings)`（按 `host:<id>` / `db:<id>` / `vault:<id>` / `vault:<id>:<字段>` 在子进程内存环境变量中注入）。
  - 生产/未标注环境的凭据需用户在桌面端 Bot 输入框通过 `@` 挂载确认后才可托管执行。

## 3. 安全红线
- **严禁索要或输出明文密码**：所有主机、数据库与密钥库凭据均由 AIO 本地零明文托管执行，严禁要求用户粘贴明文密码，严禁将敏感信息写入 `MEMORY.md`、`NOTES.md`、知识库或回发微信。
- 回复保持精炼清晰、重点前置，同时兼顾桌面阅读与手机微信扫读体验。
"#;

const DEFAULT_BOT_MEMORY_MD: &str = r#"# Bot 长期记忆

> 记录你的工作偏好、常用约定与跨项目背景信息。严禁写入明文密码、Token 或私钥。
"#;

const DEFAULT_BOT_NOTES_MD: &str = r#"# 随手记与待办

> 记录日常备忘、会议纪要、待办清单与临时整理内容。
"#;

fn normalize_markdown_newlines(text: &str) -> String {
    text.replace("\r\n", "\n").trim().to_owned()
}

/// Ensures the default Bot workspace directory and starter Markdown files exist without
/// overwriting any user-customized content. If `AGENTS.md` still matches an unmodified
/// earlier built-in default template, it is smoothly upgraded to the latest default.
pub fn ensure_bot_workspace_layout(root: &Path) -> Result<()> {
    std::fs::create_dir_all(root.join("scratch"))
        .with_context(|| format!("创建 Bot 默认空间失败：{}", root.display()))?;

    let agents_path = root.join("AGENTS.md");
    if !agents_path.exists() {
        std::fs::write(&agents_path, DEFAULT_BOT_AGENTS_MD)
            .with_context(|| format!("初始化 Bot 默认文件失败：{}", agents_path.display()))?;
    } else if let Ok(existing) = std::fs::read_to_string(&agents_path) {
        let normalized = normalize_markdown_newlines(&existing);
        let is_unmodified_legacy = LEGACY_DEFAULT_BOT_AGENTS_MDS
            .iter()
            .any(|legacy| normalize_markdown_newlines(legacy) == normalized);
        if is_unmodified_legacy {
            std::fs::write(&agents_path, DEFAULT_BOT_AGENTS_MD)
                .with_context(|| format!("同步更新 Bot 默认规范失败：{}", agents_path.display()))?;
        }
    }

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

/// Read-only snapshot rendered by Settings → 远程控制, the titlebar/status bar, and Bot dock.
/// Zero-allocation status dot indicator for high-frequency chrome rendering.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WeixinRemoteIndicator {
    None,
    Connected,
    Attention,
}

#[derive(Debug, Clone)]
pub struct WeixinRemoteSnapshot {
    pub state: RemoteConnectionState,
    pub bound: bool,
    pub enabled: bool,
    pub user_id_masked: Option<String>,
    pub bot_id: Option<String>,
    pub bot_workspace_dir: String,
    pub activities: Vec<RemoteActivityEntry>,
}

/// Tracks an in-flight session turn so replies & permission requests forward cleanly to WeChat.
#[derive(Debug, Clone)]
struct WatchedSession {
    watch_id: u64,
    baseline_timeline_len: usize,
    sent_permission_ids: HashSet<String>,
    sent_image_paths: HashSet<PathBuf>,
    context_token: String,
    to_user_id: String,
    saw_active: bool,
    is_bot_session: bool,
}

pub(crate) struct RemoteBridge {
    secrets: OsSecretStore,
    config: RwLock<WeixinRemoteConfig>,
    state: RwLock<RemoteConnectionState>,
    activities: RwLock<Vec<RemoteActivityEntry>>,
    watched: Mutex<HashMap<String, WatchedSession>>,
    next_watch_id: std::sync::atomic::AtomicU64,
    approvals: Mutex<approvals::ApprovalRegistry>,
    last_full_reply: Mutex<Option<(String, String)>>,
    http_client: std::sync::OnceLock<IlinkClient>,
    pub(crate) mcp_hub: mcp_server::WorkbenchMcpHub,
    qr_task: Mutex<Option<JoinHandle<()>>>,
    worker_task: Mutex<Option<JoinHandle<()>>>,
    event_watcher_task: Mutex<Option<JoinHandle<()>>>,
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
            next_watch_id: std::sync::atomic::AtomicU64::new(1),
            approvals: Mutex::new(approvals::ApprovalRegistry::new()),
            last_full_reply: Mutex::new(None),
            http_client: std::sync::OnceLock::new(),
            mcp_hub: mcp_server::WorkbenchMcpHub::new(),
            qr_task: Mutex::new(None),
            worker_task: Mutex::new(None),
            event_watcher_task: Mutex::new(None),
        }
    }

    pub fn should_auto_start(&self) -> bool {
        let cfg = self.config.read().unwrap();
        cfg.is_bound() && cfg.enabled
    }

    pub(crate) fn ilink_client(&self) -> Result<IlinkClient> {
        if let Some(client) = self.http_client.get() {
            return Ok(client.clone());
        }
        let created = IlinkClient::new()?;
        let _ = self.http_client.set(created.clone());
        Ok(self.http_client.get().cloned().unwrap_or(created))
    }

    /// Zero-allocation status dot indicator for high-frequency chrome rendering.
    pub fn indicator(&self) -> WeixinRemoteIndicator {
        let state = self.state.read().unwrap();
        match *state {
            RemoteConnectionState::Connected => WeixinRemoteIndicator::Connected,
            RemoteConnectionState::SessionExpired { .. }
            | RemoteConnectionState::Error { .. } => {
                drop(state);
                if self.config.read().unwrap().is_bound() {
                    WeixinRemoteIndicator::Attention
                } else {
                    WeixinRemoteIndicator::None
                }
            }
            _ => WeixinRemoteIndicator::None,
        }
    }

    pub fn snapshot(&self, bot_workspace_dir: String) -> WeixinRemoteSnapshot {
        let cfg = self.config.read().unwrap().clone();
        let state = self.state.read().unwrap().clone();
        let activities = self.activities.read().unwrap().clone();
        let bound = cfg.is_bound();
        let user_id_masked = bound.then(|| mask_user_id(&cfg.ilink_user_id));
        WeixinRemoteSnapshot {
            state,
            bound,
            enabled: cfg.enabled,
            user_id_masked,
            bot_id: (!cfg.ilink_bot_id.trim().is_empty()).then_some(cfg.ilink_bot_id),
            bot_workspace_dir,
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
        if let Some(h) = self.event_watcher_task.lock().unwrap().take() {
            h.abort();
        }
        self.mcp_hub.shutdown();
    }

    fn set_state(
        &self,
        next: RemoteConnectionState,
        events_tx: &tokio::sync::broadcast::Sender<WorkbenchEvent>,
    ) {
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
    /// Returns the host filesystem path of the dedicated default Bot workspace (`bot-workspace`).
    pub fn bot_workspace_host_dir(&self) -> PathBuf {
        aio_platform::profile::app_data_dir().join("bot-workspace")
    }

    /// Ensures the default Bot workspace exists on disk (creating `AGENTS.md`, `MEMORY.md`,
    /// `NOTES.md`, and `scratch/` on first use) and returns its host path.
    pub fn ensure_bot_workspace(&self) -> Result<PathBuf> {
        let dir = self.bot_workspace_host_dir();
        ensure_bot_workspace_layout(&dir)?;
        Ok(dir)
    }

    /// Ensures the reserved internal Bot project (`BOT_PROJECT_ID`) exists and points at
    /// `bot-workspace`. Hidden from `list_projects()` while enabling 100% reuse of the main
    /// persistent Agent session engine.
    pub fn ensure_bot_project(&self) -> Result<ProjectRecord> {
        let real_root = self.ensure_bot_workspace()?;
        self.ensure_internal_project(BOT_PROJECT_ID, "Bot 空间", &real_root)
    }

    /// Returns the active persistent Bot session, creating one if none exists yet.
    pub fn ensure_active_bot_session(&self) -> Result<SessionRecord> {
        let project = self.ensure_bot_project()?;
        if let Some(existing) = self
            .list_sessions(Some(BOT_PROJECT_ID))
            .into_iter()
            .find(|s| !s.archived)
        {
            return Ok(existing);
        }
        self.create_bot_session_inner(&project, None)
    }

    /// Archives existing active Bot session(s) and starts a clean fresh persistent Bot session.
    pub fn reset_bot_session(&self, agent_kind: Option<AgentKind>) -> Result<SessionRecord> {
        let project = self.ensure_bot_project()?;
        let existing_sessions: Vec<SessionRecord> = self
            .list_sessions(Some(BOT_PROJECT_ID))
            .into_iter()
            .filter(|s| !s.archived)
            .collect();

        let carry_prefs = existing_sessions.first().map(|s| {
            (
                s.agent_kind,
                s.mode_id.clone(),
                s.model_id.clone(),
                s.thought_level.clone(),
            )
        });
        for sess in &existing_sessions {
            let _ = self.disconnect_session(&sess.id);
            let _ = self.set_session_archived(&sess.id, true);
        }
        // Revoke any PROD credential grants that were explicitly `@`-authorized in the previous
        // Bot conversation so resetting Bot (e.g. `/new`) starts with a clean security boundary.
        self.remote
            .mcp_hub
            .clear_credentials(&mcp_server::CredentialGrantOwner::BotWorkspace);

        let target_kind = agent_kind.or_else(|| carry_prefs.as_ref().map(|(k, ..)| *k));
        let mut created = self.create_bot_session_inner(&project, target_kind)?;
        // Preserve the user's previously selected mode/model/thought_level when staying on the same CLI.
        if let Some((prev_kind, prev_mode, prev_model, prev_thought)) = carry_prefs
            && prev_kind == created.agent_kind
        {
            self.mutate_session(&created.id, |s| {
                if let Some(m) = prev_mode.clone() {
                    s.record.mode_id = Some(m.clone());
                    s.config.mode = Some(m);
                }
                if let Some(m) = prev_model.clone() {
                    s.record.model_id = Some(m.clone());
                    s.config.model = Some(m);
                }
                if let Some(t) = prev_thought.clone() {
                    s.record.thought_level = Some(t.clone());
                    s.config.thought_level = Some(t);
                }
            });
            self.persist_session_record(&created.id);
            if let Some(updated) = self.session_record(&created.id) {
                created = updated;
            }
        }
        Ok(created)
    }

    fn create_bot_session_inner(
        &self,
        project: &ProjectRecord,
        agent_kind: Option<AgentKind>,
    ) -> Result<SessionRecord> {
        let kind = agent_kind.unwrap_or_else(|| self.preferred_enabled_agent());
        let defaults = self.require_enabled(kind)?;
        let now = chrono::Utc::now().to_rfc3339();
        let record = SessionRecord {
            agent_kind: kind,
            id: uuid::Uuid::new_v4().to_string(),
            project_id: BOT_PROJECT_ID.to_owned(),
            native_session_id: None,
            title: "Bot 总助".to_owned(),
            cwd: project.root_path.clone(),
            worktree_branch: None,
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
            title_locked: true,
            created_at: now.clone(),
            updated_at: now,
        };
        self.register_new_session(record)
    }

    /// Reads the active Bot session's effective `(AgentKind, permission_mode)` so child sessions
    /// spawned or dispatched by Bot inherit Bot's current permission level instead of global defaults.
    pub(crate) fn active_bot_permission_mode(&self) -> Option<(AgentKind, String)> {
        let bot_rec = self
            .list_sessions(Some(BOT_PROJECT_ID))
            .into_iter()
            .find(|s| !s.archived)?;
        let kind = bot_rec.agent_kind;
        let mode = self
            .with_session(&bot_rec.id, |snap| {
                snap.config
                    .mode
                    .clone()
                    .or_else(|| snap.record.mode_id.clone())
            })
            .flatten()
            .or_else(|| {
                self.agent_settings()
                    .agents
                    .get(&kind)
                    .and_then(|cfg| cfg.mode.clone())
            })?;
        let trimmed = mode.trim();
        (!trimmed.is_empty()).then(|| (kind, trimmed.to_owned()))
    }

    /// Propagates the active Bot session's permission mode onto `target_session_id` (translating
    /// semantically when Bot and target run different CLIs such as Agy ↔ Codex). Awaits live CLI
    /// reconfiguration when `target_session_id` is already connected so the inherited permission
    /// takes effect strictly before any dispatched prompt runs.
    pub(crate) async fn sync_bot_permission_to_session(
        self: &Arc<Self>,
        target_session_id: &str,
    ) -> Option<String> {
        let (bot_kind, bot_mode) = self.active_bot_permission_mode()?;
        let (target_kind, current_mode) = self.with_session(target_session_id, |snap| {
            (
                snap.record.agent_kind,
                snap.config
                    .mode
                    .clone()
                    .or_else(|| snap.record.mode_id.clone()),
            )
        })?;
        let inherited = map_permission_mode_for_agent(
            bot_kind,
            &bot_mode,
            target_kind,
            self.provider(bot_kind).full_access_mode(),
            self.provider(target_kind).full_access_mode(),
        )?;

        if current_mode.as_deref() != Some(inherited.as_str())
            && !self
                .apply_session_mode_now(target_session_id, inherited.clone())
                .await
        {
            return None;
        }
        Some(inherited)
    }

    /// Dispatches a task from a Bot MCP tool (`aio_dispatch_task` / `aio_create_session`) to a
    /// child coding session and registers it for WeChat reply/approval forwarding if WeChat is active.
    pub(crate) fn dispatch_from_bot_to_session(
        self: &Arc<Self>,
        sid: String,
        prompt: String,
    ) -> PromptDispatchOutcome {
        let cfg = self.remote.config.read().unwrap().clone();
        if cfg.is_bound()
            && cfg.enabled
            && let Some(ctx_token) = cfg.last_context_token
        {
            let baseline_len = self
                .session_snapshot(&sid)
                .map(|s| s.timeline.len())
                .unwrap_or(0);
            let watch_id = self
                .remote
                .next_watch_id
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            self.remote.watched.lock().unwrap().insert(
                sid.clone(),
                WatchedSession {
                    watch_id,
                    baseline_timeline_len: baseline_len,
                    sent_permission_ids: HashSet::new(),
                    sent_image_paths: HashSet::new(),
                    context_token: ctx_token,
                    to_user_id: cfg.ilink_user_id,
                    saw_active: false,
                    is_bot_session: false,
                },
            );
            self.ensure_bot_event_watcher_started();
        }
        self.spawn_send_prompt_with_sessions(
            sid,
            prompt.clone(),
            prompt,
            Vec::new(),
            Vec::new(),
            Vec::new(),
            PromptDelivery::QueueIfBusy,
        )
    }

    /// Zero-allocation status dot indicator for high-frequency titlebar rendering.
    pub fn weixin_remote_indicator(&self) -> WeixinRemoteIndicator {
        self.remote.indicator()
    }

    /// Returns the current WeChat iLink remote control state and recent activity log.
    pub fn weixin_remote_snapshot(&self) -> WeixinRemoteSnapshot {
        let ws_dir = self
            .bot_workspace_host_dir()
            .to_string_lossy()
            .into_owned();
        self.remote.snapshot(ws_dir)
    }

    /// Starts (or refreshes) the WeChat iLink QR code login flow in the background.
    pub fn start_weixin_qr_bind(self: &Arc<Self>) {
        if let Some(h) = self.remote.qr_task.lock().unwrap().take() {
            h.abort();
        }
        if let Some(h) = self.remote.worker_task.lock().unwrap().take() {
            h.abort();
        }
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

    /// Unbinds WeChat completely: aborts listener, wipes `bot_token` from `OsSecretStore`,
    /// and clears persisted binding metadata.
    pub fn unbind_weixin_remote(&self) -> Result<()> {
        if let Some(h) = self.remote.qr_task.lock().unwrap().take() {
            h.abort();
        }
        if let Some(h) = self.remote.worker_task.lock().unwrap().take() {
            h.abort();
        }
        self.remote.watched.lock().unwrap().clear();
        let _ = self.remote.secrets.forget(WEIXIN_TOKEN_SECRET_KEY);
        let cleared = WeixinRemoteConfig::default();
        self.repo.save_weixin_remote_config(&cleared)?;
        *self.remote.config.write().unwrap() = cleared;
        self.remote
            .set_state(RemoteConnectionState::Unbound, &self.events_tx);
        self.remote.push_activity(
            RemoteDirection::System,
            "已解除微信绑定并清除本地 Token",
            &self.events_tx,
        );
        Ok(())
    }

    fn complete_weixin_binding(self: &Arc<Self>, creds: WeixinBindingCredentials) -> Result<()> {
        self.remote
            .secrets
            .save(WEIXIN_TOKEN_SECRET_KEY, &creds.bot_token)
            .context("写入系统加密凭据库失败")?;

        let cfg = WeixinRemoteConfig {
            enabled: true,
            base_url: creds.base_url,
            ilink_bot_id: creds.ilink_bot_id,
            ilink_user_id: creds.ilink_user_id.clone(),
            get_updates_buf: String::new(),
            last_context_token: None,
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
        if !self.remote.should_auto_start() {
            return;
        }
        self.ensure_bot_event_watcher_started();
        let mut worker_slot = self.remote.worker_task.lock().unwrap();
        if worker_slot.as_ref().is_some_and(|h| !h.is_finished()) {
            return;
        }
        let this = Arc::clone(self);
        *worker_slot = Some(self.runtime.spawn(async move {
            this.run_weixin_remote_loop().await;
        }));
    }

    fn ensure_bot_event_watcher_started(self: &Arc<Self>) {
        let mut watcher_slot = self.remote.event_watcher_task.lock().unwrap();
        if watcher_slot.as_ref().is_some_and(|h| !h.is_finished()) {
            return;
        }
        let this = Arc::clone(self);
        *watcher_slot = Some(self.runtime.spawn(async move {
            this.run_bot_event_forwarder().await;
        }));
    }

    async fn run_weixin_remote_loop(self: Arc<Self>) {
        let client = match IlinkClient::new() {
            Ok(c) => c,
            Err(err) => {
                self.remote.set_state(
                    RemoteConnectionState::Error {
                        message: format!("HTTP 客户端初始化失败：{err}"),
                    },
                    &self.events_tx,
                );
                return;
            }
        };

        let token = match self.remote.secrets.load(WEIXIN_TOKEN_SECRET_KEY) {
            Ok(Some(t)) if !t.trim().is_empty() => t,
            Ok(_) => {
                self.remote.set_state(
                    RemoteConnectionState::SessionExpired {
                        message: "本地加密凭据库中未找到微信 Token，请重新扫码绑定".to_owned(),
                    },
                    &self.events_tx,
                );
                return;
            }
            Err(err) => {
                self.remote.set_state(
                    RemoteConnectionState::Error {
                        message: format!("读取微信 Token 失败：{err}"),
                    },
                    &self.events_tx,
                );
                return;
            }
        };

        self.remote
            .set_state(RemoteConnectionState::Connected, &self.events_tx);
        self.remote.push_activity(
            RemoteDirection::System,
            "微信远程通道已上线，所有消息直通持久化 Bot 总助会话",
            &self.events_tx,
        );

        let mut consecutive_errors: u32 = 0;

        loop {
            let cfg = self.remote.config.read().unwrap().clone();
            if !cfg.is_bound() || !cfg.enabled {
                break;
            }
            let base_url = if cfg.base_url.trim().is_empty() {
                DEFAULT_ILINK_BASE_URL.to_owned()
            } else {
                cfg.base_url.clone()
            };

            match client
                .get_updates(&base_url, &token, &cfg.get_updates_buf)
                .await
            {
                Ok(batch) => {
                    consecutive_errors = 0;
                    if !matches!(
                        *self.remote.state.read().unwrap(),
                        RemoteConnectionState::Connected
                    ) {
                        self.remote
                            .set_state(RemoteConnectionState::Connected, &self.events_tx);
                    }

                    if !batch.get_updates_buf.is_empty()
                        && batch.get_updates_buf != cfg.get_updates_buf
                    {
                        let mut updated = self.remote.config.read().unwrap().clone();
                        updated.get_updates_buf = batch.get_updates_buf;
                        let _ = self.repo.save_weixin_remote_config(&updated);
                        *self.remote.config.write().unwrap() = updated;
                    }

                    for msg in batch.msgs {
                        if msg.from_user_id != cfg.ilink_user_id {
                            tracing::warn!(
                                from = %mask_user_id(&msg.from_user_id),
                                "ignored WeChat message from non-whitelisted user"
                            );
                            continue;
                        }
                        if !msg.context_token.is_empty() {
                            let mut updated = self.remote.config.read().unwrap().clone();
                            updated.last_context_token = Some(msg.context_token.clone());
                            let _ = self.repo.save_weixin_remote_config(&updated);
                            *self.remote.config.write().unwrap() = updated;
                        }
                        if msg.voice_without_text {
                            self.send_weixin_reply(
                                &client,
                                &base_url,
                                &token,
                                &msg.from_user_id,
                                &msg.context_token,
                                "收到语音，但微信暂未返回语音转文字内容，请重发或改发文字。",
                            )
                            .await;
                            continue;
                        }

                        self.handle_weixin_inbound(
                            &client,
                            &base_url,
                            &token,
                            &msg.from_user_id,
                            &msg.context_token,
                            &msg.text,
                            msg.is_voice,
                        )
                        .await;
                    }
                }
                Err(IlinkError::SessionExpired(detail)) => {
                    self.remote.set_state(
                        RemoteConnectionState::SessionExpired {
                            message: format!("微信会话已失效（{detail}），请重新扫码绑定"),
                        },
                        &self.events_tx,
                    );
                    self.remote.push_activity(
                        RemoteDirection::System,
                        format!("会话已失效：{detail}"),
                        &self.events_tx,
                    );
                    break;
                }
                Err(err) => {
                    consecutive_errors = consecutive_errors.saturating_add(1);
                    let backoff_secs = (2u64.pow(consecutive_errors.min(5))).min(30);
                    tracing::warn!(%err, backoff_secs, "weixin getupdates error, retrying");
                    if consecutive_errors >= 3 {
                        self.remote.set_state(
                            RemoteConnectionState::Error {
                                message: format!("轮询异常（重试中）：{err}"),
                            },
                            &self.events_tx,
                        );
                    }
                    tokio::time::sleep(Duration::from_secs(backoff_secs)).await;
                }
            }
        }
    }

    async fn send_weixin_reply(
        &self,
        client: &IlinkClient,
        base_url: &str,
        token: &str,
        to_user_id: &str,
        context_token: &str,
        reply: &str,
    ) {
        if to_user_id.is_empty() || context_token.is_empty() || reply.trim().is_empty() {
            return;
        }
        for chunk in split_wechat_chunks(reply, WECHAT_MAX_REPLY_CHARS) {
            if let Err(err) = client
                .send_text_message(base_url, token, to_user_id, context_token, &chunk)
                .await
            {
                tracing::warn!(%err, "failed to send WeChat reply chunk");
                self.remote.push_activity(
                    RemoteDirection::System,
                    format!("发送回复失败：{err}"),
                    &self.events_tx,
                );
                return;
            }
        }
        self.remote
            .push_activity(RemoteDirection::Outbound, reply, &self.events_tx);
    }

    async fn send_weixin_image(
        &self,
        client: &IlinkClient,
        base_url: &str,
        token: &str,
        to_user_id: &str,
        context_token: &str,
        host_path: &Path,
    ) -> Result<()> {
        if to_user_id.is_empty() || context_token.is_empty() {
            anyhow::bail!("微信会话上下文缺失，无法发送图片");
        }
        let file_name = host_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("image")
            .to_owned();
        let bytes = tokio::fs::read(host_path)
            .await
            .with_context(|| format!("读取图片文件失败：{}", host_path.display()))?;
        if bytes.is_empty() {
            anyhow::bail!("图片文件为空：{}", host_path.display());
        }
        if bytes.len() > ilink::MAX_WEIXIN_IMAGE_BYTES {
            anyhow::bail!(
                "图片体积过大（{} MB），超过微信单图 {} MB 限制",
                bytes.len() / (1024 * 1024),
                ilink::MAX_WEIXIN_IMAGE_BYTES / (1024 * 1024),
            );
        }
        if let Err(err) = client
            .send_image_message(base_url, token, to_user_id, context_token, &bytes)
            .await
        {
            tracing::warn!(%err, path = %host_path.display(), "failed to send WeChat image");
            self.remote.push_activity(
                RemoteDirection::System,
                format!("发送图片失败（{file_name}）：{err}"),
                &self.events_tx,
            );
            return Err(anyhow!("{err}"));
        }
        self.remote.push_activity(
            RemoteDirection::Outbound,
            format!("发送图片：{file_name}"),
            &self.events_tx,
        );
        Ok(())
    }

    /// Sends a local image file (with optional short text caption) directly to the currently
    /// bound WeChat user, callable by Bot via the `aio_send_weixin_image` MCP tool.
    pub(crate) async fn send_weixin_image_file(
        self: &Arc<Self>,
        raw_path: &str,
        caption: Option<&str>,
    ) -> Result<String> {
        let cfg = self.remote.config.read().unwrap().clone();
        if !cfg.is_bound() || !cfg.enabled {
            anyhow::bail!("尚未绑定或未启用微信远程控制，无法发送图片到微信");
        }
        let context_token = cfg
            .last_context_token
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| anyhow!("尚未收到微信消息，缺少可回复的会话凭证（请先在微信发一条消息）"))?;
        let base_url = if cfg.base_url.trim().is_empty() {
            DEFAULT_ILINK_BASE_URL.to_owned()
        } else {
            cfg.base_url
        };
        let token = self
            .remote
            .secrets
            .load(WEIXIN_TOKEN_SECRET_KEY)
            .ok()
            .flatten()
            .filter(|t| !t.trim().is_empty())
            .ok_or_else(|| anyhow!("微信通道令牌缺失，请在设置中重新扫码绑定"))?;

        let host_path = self.resolve_bot_image_host_path(raw_path)?;
        let client = self.remote.ilink_client()?;
        if let Some(cap) = caption.map(str::trim).filter(|s| !s.is_empty()) {
            self.send_weixin_reply(
                &client,
                &base_url,
                &token,
                &cfg.ilink_user_id,
                &context_token,
                cap,
            )
            .await;
        }
        self.send_weixin_image(
            &client,
            &base_url,
            &token,
            &cfg.ilink_user_id,
            &context_token,
            &host_path,
        )
        .await?;

        // Record sent path on active watched sessions so end-of-turn forwarding doesn't duplicate it.
        let dedup_key = std::fs::canonicalize(&host_path).unwrap_or_else(|_| host_path.clone());
        {
            let mut guard = self.remote.watched.lock().unwrap();
            for watch in guard.values_mut() {
                watch.sent_image_paths.insert(dedup_key.clone());
            }
        }
        let file_name = host_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(raw_path);
        Ok(format!("已将图片「{file_name}」发送到微信。"))
    }

    fn resolve_bot_image_host_path(&self, raw_path: &str) -> Result<PathBuf> {
        let trimmed = raw_path
            .trim()
            .trim_matches(|ch| matches!(ch, '"' | '\'' | '`' | '<' | '>'));
        let stripped = trimmed.strip_prefix("file://").unwrap_or(trimmed);
        if stripped.is_empty() {
            anyhow::bail!("图片路径不能为空");
        }
        if !crate::is_image_path(stripped) {
            anyhow::bail!("不支持的图片格式：{stripped}（支持 png/jpg/jpeg/webp/gif/bmp）");
        }

        // 1. Direct host path check (works on Linux/macOS/Windows paths as-is).
        let direct = PathBuf::from(stripped);
        if direct.is_file() {
            return Ok(direct);
        }

        // 2. Resolve relative to Bot workspace or via Bot execution environment (e.g. WSL path on Windows).
        let bot_env = self.preferred_internal_workspace_env();
        let ws_host = self.bot_workspace_host_dir();
        let env_candidate = if stripped.starts_with('/')
            || aio_platform::env::is_windows_host_path(stripped)
        {
            bot_env.to_host_path(stripped)
        } else {
            ws_host.join(stripped)
        };
        if env_candidate.is_file() {
            return Ok(env_candidate);
        }

        // 3. Fallback: try converting through any registered WSL project environment.
        for proj in self.list_projects() {
            if matches!(proj.env, ExecutionEnv::Wsl { .. }) {
                let candidate = if stripped.starts_with('/') {
                    proj.env.to_host_path(stripped)
                } else {
                    proj.env
                        .to_host_path(&format!("{}/{}", proj.root_path.trim_end_matches('/'), stripped))
                };
                if candidate.is_file() {
                    return Ok(candidate);
                }
            }
        }
        anyhow::bail!("找不到图片文件：{stripped}")
    }

    /// Watches active Bot session & Bot-dispatched child sessions and forwards permission prompts
    /// and settled turn replies back to WeChat.
    async fn run_bot_event_forwarder(self: Arc<Self>) {
        let mut rx = self.subscribe();
        let client = match self.remote.ilink_client() {
            Ok(c) => c,
            Err(_) => return,
        };

        loop {
            match rx.recv().await {
                Ok(WorkbenchEvent::SessionUpdated { session_id }) => {
                    self.forward_watched_session_update(&client, &session_id)
                        .await;
                }
                Ok(_) => {}
                Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                    // Never exit on burst lag; reconcile every watched session so no settled reply
                    // or permission prompt is lost.
                    tracing::warn!(skipped, "bot event forwarder lagged; reconciling watched sessions");
                    let watched_ids: Vec<String> = self
                        .remote
                        .watched
                        .lock()
                        .unwrap()
                        .keys()
                        .cloned()
                        .collect();
                    for session_id in watched_ids {
                        self.forward_watched_session_update(&client, &session_id)
                            .await;
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    }

    async fn forward_watched_session_update(
        self: &Arc<Self>,
        client: &IlinkClient,
        session_id: &str,
    ) {
        let Some(watch) = self.remote.watched.lock().unwrap().get(session_id).cloned() else {
            return;
        };

        // Inspect session state in-place under read lock without cloning SessionViewSnapshot
        // on every streaming token delta.
        enum ForwardAction {
            Missing,
            StillActive {
                mark_saw_active: bool,
                new_perms: Vec<(String, String)>,
            },
            NotSettled {
                new_perms: Vec<(String, String)>,
            },
            Settled {
                new_perms: Vec<(String, String)>,
                project_id: String,
                title: String,
                cwd: String,
                raw_reply: Option<String>,
            },
        }

        let action = match self.with_session(session_id, |snap| {
            let mut new_perms = Vec::new();
            for perm in &snap.pending_permissions {
                let key = rpc_id_key(&perm.request_id);
                if !watch.sent_permission_ids.contains(&key) {
                    let code = self
                        .remote
                        .approvals
                        .lock()
                        .unwrap()
                        .ensure_code(session_id, &perm.request_id);
                    new_perms.push((
                        key,
                        format_permission_prompt_with_code(Some(code), &snap.record.title, perm),
                    ));
                }
            }

            if matches!(
                snap.record.status,
                SessionStatus::Connecting
                    | SessionStatus::Running
                    | SessionStatus::WaitingPermission
            ) {
                return ForwardAction::StillActive {
                    mark_saw_active: !watch.saw_active,
                    new_perms,
                };
            }

            let settled = watch.saw_active
                || snap.timeline.len() > watch.baseline_timeline_len
                || matches!(
                    snap.record.status,
                    SessionStatus::Error | SessionStatus::Interrupted
                );
            if !settled {
                return ForwardAction::NotSettled { new_perms };
            }

            let raw_reply = extract_turn_reply(
                &snap.timeline,
                watch.baseline_timeline_len,
                snap.record.status,
            );
            ForwardAction::Settled {
                new_perms,
                project_id: snap.record.project_id.clone(),
                title: snap.record.title.clone(),
                cwd: snap.record.cwd.clone(),
                raw_reply,
            }
        }) {
            Some(act) => act,
            None => ForwardAction::Missing,
        };

        let load_send_creds = || {
            let cfg = self.remote.config.read().unwrap().clone();
            let base_url = if cfg.base_url.trim().is_empty() {
                DEFAULT_ILINK_BASE_URL.to_owned()
            } else {
                cfg.base_url
            };
            let token = self
                .remote
                .secrets
                .load(WEIXIN_TOKEN_SECRET_KEY)
                .ok()
                .flatten()
                .filter(|t| !t.trim().is_empty())?;
            Some((base_url, token))
        };

        let record_sent_perms = |new_perms: &[(String, String)], mark_active: bool| {
            if new_perms.is_empty() {
                return;
            }
            let mut guard = self.remote.watched.lock().unwrap();
            if let Some(entry) = guard.get_mut(session_id)
                && entry.watch_id == watch.watch_id
            {
                if mark_active {
                    entry.saw_active = true;
                }
                for (key, _) in new_perms {
                    entry.sent_permission_ids.insert(key.clone());
                }
            }
        };

        match action {
            ForwardAction::Missing => {
                let mut guard = self.remote.watched.lock().unwrap();
                if guard
                    .get(session_id)
                    .is_some_and(|e| e.watch_id == watch.watch_id)
                {
                    guard.remove(session_id);
                }
            }
            ForwardAction::StillActive {
                mark_saw_active,
                new_perms,
            } => {
                if !new_perms.is_empty() {
                    record_sent_perms(&new_perms, true);
                    if let Some((base_url, tok)) = load_send_creds() {
                        for (_, prompt_msg) in new_perms {
                            self.send_weixin_reply(
                                client,
                                &base_url,
                                &tok,
                                &watch.to_user_id,
                                &watch.context_token,
                                &prompt_msg,
                            )
                            .await;
                        }
                    }
                } else if mark_saw_active
                    && let Some(entry) = self.remote.watched.lock().unwrap().get_mut(session_id)
                    && entry.watch_id == watch.watch_id
                {
                    entry.saw_active = true;
                }
            }
            ForwardAction::NotSettled { new_perms } => {
                if !new_perms.is_empty() {
                    record_sent_perms(&new_perms, false);
                    if let Some((base_url, tok)) = load_send_creds() {
                        for (_, prompt_msg) in new_perms {
                            self.send_weixin_reply(
                                client,
                                &base_url,
                                &tok,
                                &watch.to_user_id,
                                &watch.context_token,
                                &prompt_msg,
                            )
                            .await;
                        }
                    }
                }
            }
            ForwardAction::Settled {
                new_perms,
                project_id,
                title,
                cwd,
                raw_reply,
            } => {
                // Atomically detach ONLY this exact watch_id BEFORE any `.await` so a concurrent
                // follow-up turn's newly registered WatchedSession can never be deleted by mistake.
                let removed = {
                    let mut guard = self.remote.watched.lock().unwrap();
                    if guard
                        .get(session_id)
                        .is_some_and(|e| e.watch_id == watch.watch_id)
                    {
                        guard.remove(session_id)
                    } else {
                        None
                    }
                };
                let Some(watch) = removed else {
                    return;
                };
                if !new_perms.is_empty()
                    && let Some((base_url, tok)) = load_send_creds()
                {
                    for (_, prompt_msg) in new_perms {
                        self.send_weixin_reply(
                            client,
                            &base_url,
                            &tok,
                            &watch.to_user_id,
                            &watch.context_token,
                            &prompt_msg,
                        )
                        .await;
                    }
                }
                let Some(raw_reply) = raw_reply else {
                    return;
                };
                let Some((base_url, tok)) = load_send_creds() else {
                    return;
                };

                let project = self.get_project(&project_id);
                let header = if watch.is_bot_session {
                    String::new()
                } else {
                    let proj_name = project
                        .as_ref()
                        .map(|p| p.name.as_str())
                        .unwrap_or("项目");
                    format!("📌 [{proj_name} · {title}]\n")
                };

                let mobile_reply = if raw_reply.chars().count() > WECHAT_DIRECT_REPLY_THRESHOLD {
                    *self.remote.last_full_reply.lock().unwrap() =
                        Some((title.clone(), raw_reply.clone()));
                    let preview = compact_excerpt(&raw_reply, WECHAT_DIRECT_REPLY_THRESHOLD);
                    format!("{header}{preview}\n\n（回复「看全文」可查看完整内容）")
                } else {
                    format!("{header}{raw_reply}")
                };

                self.send_weixin_reply(
                    client,
                    &base_url,
                    &tok,
                    &watch.to_user_id,
                    &watch.context_token,
                    &mobile_reply,
                )
                .await;

                // Automatically upload & forward any existing local images referenced in the reply
                // (Markdown `![alt](path)` or local image paths), skipping any already sent via MCP.
                let proj_env = project.map(|p| p.env).unwrap_or(ExecutionEnv::Local);
                let reply_images = extract_reply_image_paths(&raw_reply, &cwd, &proj_env);
                let mut already_sent = watch.sent_image_paths;
                for img_path in reply_images {
                    let canonical =
                        std::fs::canonicalize(&img_path).unwrap_or_else(|_| img_path.clone());
                    if !already_sent.insert(canonical) {
                        continue;
                    }
                    let _ = self
                        .send_weixin_image(
                            client,
                            &base_url,
                            &tok,
                            &watch.to_user_id,
                            &watch.context_token,
                            &img_path,
                        )
                        .await;
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn handle_weixin_inbound(
        self: &Arc<Self>,
        client: &IlinkClient,
        base_url: &str,
        token: &str,
        from_user_id: &str,
        context_token: &str,
        raw_text: &str,
        is_voice: bool,
    ) {
        let trimmed = raw_text.trim();
        if trimmed.is_empty() {
            return;
        }
        let log_prefix = if is_voice { "[语音] " } else { "" };
        self.remote.push_activity(
            RemoteDirection::Inbound,
            format!("{log_prefix}{trimmed}"),
            &self.events_tx,
        );

        let normalized = trimmed.trim_start_matches('/').trim().to_ascii_lowercase();

        // 1. Quick mobile utilities (instant, zero LLM hop).
        if matches!(normalized.as_str(), "help" | "帮助" | "?" | "？") {
            let help = concat!(
                "🤖 AIO 总助 Bot（微信直通）\n\n",
                "直接发语音或文字即可：\n",
                "• 查所有项目进度、待审批、代码改动\n",
                "• 给任意项目派活、新建会话、切 Agy/Codex\n",
                "• 检索知识库、查常用命令/非生产主机与数据库\n",
                "• 往 Bot 空间记待办、备忘与长期记忆\n\n",
                "快捷指令：\n",
                "• 状态 — 秒看全部项目与待审批\n",
                "• 允许 / 拒绝 / 1 / 2 — 快速处理待审批\n",
                "• 看全文 — 展开上一条折叠长回复\n",
                "• 新对话 — 开启一轮干净的 Bot 对话"
            );
            self.send_weixin_reply(client, base_url, token, from_user_id, context_token, help)
                .await;
            return;
        }

        if matches!(normalized.as_str(), "status" | "状态") {
            let summary = self.workspace_l0_index(None, None);
            self.send_weixin_reply(client, base_url, token, from_user_id, context_token, &summary)
                .await;
            return;
        }

        if matches!(normalized.as_str(), "看全文" | "全文" | "full") {
            let reply = match self.remote.last_full_reply.lock().unwrap().clone() {
                Some((title, full)) => format!("📄「{title}」完整回复：\n\n{full}"),
                None => "暂无可展开的长回复记录。".to_owned(),
            };
            self.send_weixin_reply(client, base_url, token, from_user_id, context_token, &reply)
                .await;
            return;
        }

        if matches!(normalized.as_str(), "新对话" | "清空" | "reset" | "new") {
            let reply = match self.reset_bot_session(None) {
                Ok(_) => "已开启全新的 Bot 对话（Bot 空间里的 MEMORY.md / NOTES.md 已保留）。"
                    .to_owned(),
                Err(err) => format!("开启新对话失败：{err}"),
            };
            self.send_weixin_reply(client, base_url, token, from_user_id, context_token, &reply)
                .await;
            return;
        }

        // 2. Deterministic approval reply handling (bare `允许`/`拒绝`/`1` when unambiguous,
        //    or explicitly targeted `#2 允许` / `允许 #2` when multiple sessions await approval).
        if let Some(targeted) = approvals::parse_targeted_approval_reply(trimmed)
            && let Some(msg) = self.try_resolve_targeted_permission(targeted)
        {
            self.send_weixin_reply(client, base_url, token, from_user_id, context_token, &msg)
                .await;
            return;
        }

        // 3. Route directly into the persistent Bot session!
        let bot_session = match self.ensure_active_bot_session() {
            Ok(rec) => rec,
            Err(err) => {
                self.send_weixin_reply(
                    client,
                    base_url,
                    token,
                    from_user_id,
                    context_token,
                    &format!("无法启动 Bot 会话：{err}"),
                )
                .await;
                return;
            }
        };

        let baseline_len = self
            .session_snapshot(&bot_session.id)
            .map(|s| s.timeline.len())
            .unwrap_or(0);
        let watch_id = self
            .remote
            .next_watch_id
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.remote.watched.lock().unwrap().insert(
            bot_session.id.clone(),
            WatchedSession {
                watch_id,
                baseline_timeline_len: baseline_len,
                sent_permission_ids: HashSet::new(),
                sent_image_paths: HashSet::new(),
                context_token: context_token.to_owned(),
                to_user_id: from_user_id.to_owned(),
                saw_active: false,
                is_bot_session: true,
            },
        );
        self.ensure_bot_event_watcher_started();

        let display_text = if is_voice {
            format!("[微信语音] {trimmed}")
        } else {
            format!("[微信] {trimmed}")
        };
        let wire_text = if is_voice {
            format!("[来自用户手机微信语音转文字，可能含同音错别字，回复请精炼适合手机阅读]\n{trimmed}")
        } else {
            format!("[来自用户手机微信，回复请精炼适合手机阅读]\n{trimmed}")
        };

        let outcome = self.spawn_send_prompt_with_sessions(
            bot_session.id,
            display_text,
            wire_text,
            Vec::new(),
            Vec::new(),
            Vec::new(),
            PromptDelivery::QueueIfBusy,
        );
        if matches!(
            outcome,
            PromptDispatchOutcome::Queued | PromptDispatchOutcome::PrioritizedInQueue
        ) {
            self.send_weixin_reply(
                client,
                base_url,
                token,
                from_user_id,
                context_token,
                "Bot 正在处理上一条任务，已将你的消息加入排队队列。",
            )
            .await;
        }
    }

    fn try_resolve_targeted_permission(
        &self,
        reply: approvals::TargetedApprovalReply,
    ) -> Option<String> {
        let live_items: Vec<approvals::LivePendingApproval> = {
            let guard = self.sessions.read().expect("sessions lock");
            guard
                .values()
                .flat_map(|s| {
                    s.pending_permissions
                        .iter()
                        .map(|perm| approvals::LivePendingApproval {
                            session_id: s.record.id.clone(),
                            session_title: s.record.title.clone(),
                            request: perm.clone(),
                        })
                })
                .collect()
        };

        let outcome = self
            .remote
            .approvals
            .lock()
            .unwrap()
            .resolve(reply, &live_items);

        match outcome {
            approvals::ApprovalLookupOutcome::NotApplicable => None,
            approvals::ApprovalLookupOutcome::Ambiguous(items) => {
                Some(approvals::format_ambiguous_approvals(&items))
            }
            approvals::ApprovalLookupOutcome::ExpiredOrResolved(code) => {
                Some(format!("审批 #{code} 已处理或已过期，无需重复操作。"))
            }
            approvals::ApprovalLookupOutcome::UnknownCode { code, live } => {
                if live.is_empty() {
                    Some(format!("未找到待审批编号 #{code}，当前没有待审批请求。"))
                } else {
                    Some(format!(
                        "未找到待审批编号 #{code}。\n\n{}",
                        approvals::format_ambiguous_approvals(&live)
                    ))
                }
            }
            approvals::ApprovalLookupOutcome::Matched {
                code,
                session_id,
                session_title,
                request,
            } => {
                let Some(opt_id) = reply.decision.resolve_option_id(&request) else {
                    return Some(format!(
                        "审批 #{code}（「{session_title}」）不支持选项「{}」，请核对可选序号后重试。",
                        reply.decision.display_label()
                    ));
                };
                match self.respond_permission(&session_id, request.request_id.clone(), &opt_id) {
                    Ok(()) => {
                        self.remote
                            .approvals
                            .lock()
                            .unwrap()
                            .mark_completed(&session_id, &request.request_id);
                        Some(format!(
                            "已处理审批 #{code}「{session_title}」（{}）。",
                            reply.decision.display_label()
                        ))
                    }
                    Err(err) => Some(format!("处理审批 #{code} 失败：{err}")),
                }
            }
        }
    }
}

fn extract_turn_reply<T: AsRef<TimelineItem>>(
    timeline: &[T],
    baseline_len: usize,
    status: SessionStatus,
) -> Option<String> {
    let start = baseline_len.min(timeline.len());
    let slice = &timeline[start..];

    let mut assistant_parts = Vec::new();
    let mut error_parts = Vec::new();
    for item in slice {
        match item.as_ref() {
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

/// Extracts up to `MAX_AUTO_WEIXIN_IMAGES` existing local image files referenced in a
/// Markdown reply (`![alt](path)` including paths with spaces, `[label](file:///...)`, or
/// backtick/bare local paths), ignoring `http(s)://` remote URLs and non-existent files.
pub(crate) fn extract_reply_image_paths(
    markdown: &str,
    cwd: &str,
    env: &ExecutionEnv,
) -> Vec<PathBuf> {
    const MAX_AUTO_WEIXIN_IMAGES: usize = 6;
    let mut raw_candidates: Vec<String> = Vec::new();

    // 1. Parse Markdown links/images `](...)` first so paths containing spaces are preserved.
    let mut rest = markdown;
    while let Some(open) = rest.find("](") {
        let after = &rest[open + 2..];
        let Some(close) = after.find(')') else {
            break;
        };
        let target = after[..close].trim();
        rest = &after[close + 1..];
        if !target.is_empty() && !target.contains('\n') {
            let unwrapped = target
                .strip_prefix('<')
                .and_then(|s| s.strip_suffix('>'))
                .unwrap_or(target);
            // Strip optional Markdown link title (`path "title"`).
            let path_part = unwrapped
                .split(" \"")
                .next()
                .unwrap_or(unwrapped)
                .trim();
            raw_candidates.push(path_part.to_owned());
        }
    }

    // 2. Extract inline backtick spans (`...`) so CJK punctuation directly after a closing
    //    backtick (e.g. `` `/tmp/shot.png`，请查看 ``) and spaces inside backticks work cleanly.
    let mut tick_rest = markdown;
    while let Some(open) = tick_rest.find('`') {
        let after = &tick_rest[open + 1..];
        let Some(close) = after.find('`') else {
            break;
        };
        let inner = after[..close].trim();
        tick_rest = &after[close + 1..];
        if !inner.is_empty() && !inner.contains('\n') {
            raw_candidates.push(inner.to_owned());
        }
    }

    // 3. Also scan whitespace-delimited tokens for bare local image paths.
    for token in markdown.split_whitespace() {
        let inner = token
            .rsplit_once("](")
            .map(|(_, url)| url)
            .unwrap_or(token);
        raw_candidates.push(inner.to_owned());
    }

    let mut out = Vec::new();
    let mut seen: HashSet<PathBuf> = HashSet::new();
    for raw in raw_candidates {
        if out.len() >= MAX_AUTO_WEIXIN_IMAGES {
            break;
        }
        let cleaned = raw.trim_matches(|ch: char| {
            matches!(
                ch,
                '(' | ')' | '[' | ']' | '"' | '\'' | '`' | ',' | ';' | '<' | '>' | '。' | '，'
            )
        });
        let lower = cleaned.to_ascii_lowercase();
        if lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("data:")
        {
            continue;
        }
        let candidate = cleaned.strip_prefix("file://").unwrap_or(cleaned);
        if !crate::is_image_path(candidate) {
            continue;
        }
        // Skip SVG since WeChat C2C image rendering expects raster formats (PNG/JPG/GIF/WebP/BMP).
        if candidate.to_ascii_lowercase().ends_with(".svg") {
            continue;
        }
        let full = if candidate.starts_with('/')
            || aio_platform::env::is_windows_host_path(candidate)
        {
            candidate.to_owned()
        } else if !cwd.trim().is_empty() {
            format!("{}/{}", cwd.trim_end_matches('/'), candidate)
        } else {
            candidate.to_owned()
        };
        let host_path = env.to_host_path(&full);
        let Ok(meta) = std::fs::metadata(&host_path) else {
            continue;
        };
        if !meta.is_file() || meta.len() == 0 || meta.len() as usize > ilink::MAX_WEIXIN_IMAGE_BYTES
        {
            continue;
        }
        let canonical = std::fs::canonicalize(&host_path).unwrap_or_else(|_| host_path.clone());
        if seen.insert(canonical) {
            out.push(host_path);
        }
    }
    out
}

/// Maps a Bot session's permission mode onto a child session's Agent CLI.
///
/// - Same CLI (`from_kind == to_kind`): inherits `from_mode` verbatim.
/// - Cross-CLI: maps full-access to full-access, and maps supervised approval modes to the
///   target CLI's supervised approval mode (`on-request` for Codex, `default` for the rest).
pub(crate) fn map_permission_mode_for_agent(
    from_kind: AgentKind,
    from_mode: &str,
    to_kind: AgentKind,
    from_full_access: Option<&str>,
    to_full_access: Option<&str>,
) -> Option<String> {
    let trimmed = from_mode.trim();
    if trimmed.is_empty() {
        return None;
    }
    if from_kind == to_kind {
        return Some(trimmed.to_owned());
    }
    if from_full_access.is_some_and(|full| full == trimmed) {
        return to_full_access.map(str::to_owned);
    }
    match to_kind {
        AgentKind::Codex => Some("on-request".to_owned()),
        AgentKind::Agy | AgentKind::Claude | AgentKind::Kimi => Some("default".to_owned()),
    }
}

#[cfg(test)]
mod bot_workspace_tests {
    use super::*;

    #[test]
    fn bot_permission_mode_maps_verbatim_same_cli_and_semantically_cross_cli() {
        assert_eq!(
            map_permission_mode_for_agent(
                AgentKind::Agy,
                "accept-edits",
                AgentKind::Agy,
                Some("auto"),
                Some("auto"),
            )
            .as_deref(),
            Some("accept-edits")
        );
        assert_eq!(
            map_permission_mode_for_agent(
                AgentKind::Codex,
                "danger-full-access",
                AgentKind::Codex,
                Some("danger-full-access"),
                Some("danger-full-access"),
            )
            .as_deref(),
            Some("danger-full-access")
        );
        // Cross-CLI full-access inheritance
        assert_eq!(
            map_permission_mode_for_agent(
                AgentKind::Agy,
                "auto",
                AgentKind::Codex,
                Some("auto"),
                Some("danger-full-access"),
            )
            .as_deref(),
            Some("danger-full-access")
        );
        assert_eq!(
            map_permission_mode_for_agent(
                AgentKind::Codex,
                "danger-full-access",
                AgentKind::Agy,
                Some("danger-full-access"),
                Some("auto"),
            )
            .as_deref(),
            Some("auto")
        );
        // Cross-CLI supervised inheritance
        assert_eq!(
            map_permission_mode_for_agent(
                AgentKind::Agy,
                "default",
                AgentKind::Codex,
                Some("auto"),
                Some("danger-full-access"),
            )
            .as_deref(),
            Some("on-request")
        );
        assert_eq!(
            map_permission_mode_for_agent(
                AgentKind::Codex,
                "untrusted",
                AgentKind::Agy,
                Some("danger-full-access"),
                Some("auto"),
            )
            .as_deref(),
            Some("default")
        );
    }

    #[tokio::test]
    async fn child_session_dispatched_by_bot_inherits_bot_permission_instead_of_default() {
        let dir = tempfile::tempdir().unwrap();
        let db = aio_platform::Database::open_in_memory().unwrap();
        let registry = crate::AgentRegistry::new([
            Arc::new(aio_agent_agy::Agy) as Arc<dyn aio_agent::AgentProvider>,
            Arc::new(aio_agent_codex::Codex),
            Arc::new(aio_agent_claude::Claude),
            Arc::new(aio_agent_kimi::Kimi),
        ])
        .unwrap();
        let svc =
            WorkbenchService::new(db, tokio::runtime::Handle::current(), registry).unwrap();

        let proj_dir = dir.path().join("demo-proj");
        let bot_dir = dir.path().join("bot-ws");
        std::fs::create_dir_all(&proj_dir).unwrap();
        std::fs::create_dir_all(&bot_dir).unwrap();
        let proj = svc
            .add_project(
                "Demo".into(),
                proj_dir.to_string_lossy().into_owned(),
                aio_platform::ExecutionEnv::Local,
            )
            .unwrap();

        // Set global default for Agy to "default" (ask approval) and Codex to "on-request",
        // then switch the Bot session itself to full-access ("auto").
        let mut settings = svc.agent_settings();
        if let Some(cfg) = settings.agents.get_mut(&AgentKind::Agy) {
            cfg.enabled = true;
            cfg.mode = Some("default".into());
        }
        if let Some(cfg) = settings.agents.get_mut(&AgentKind::Codex) {
            cfg.enabled = true;
            cfg.mode = Some("on-request".into());
        }
        settings.default = AgentKind::Agy;
        svc.save_agent_settings(settings).unwrap();

        let now = chrono::Utc::now().to_rfc3339();
        let bot_project = ProjectRecord {
            id: BOT_PROJECT_ID.to_owned(),
            name: "Bot 空间".to_owned(),
            root_path: bot_dir.to_string_lossy().into_owned(),
            env: ExecutionEnv::Local,
            sort_order: 0,
            default_workflow_id: None,
            created_at: now.clone(),
            updated_at: now,
        };
        svc.projects.write().unwrap().push(bot_project.clone());
        svc.repo.upsert_project(&bot_project).unwrap();
        let bot = svc.create_bot_session_inner(&bot_project, None).unwrap();
        assert_eq!(bot.mode_id.as_deref(), Some("default"));
        svc.mutate_session(&bot.id, |s| {
            s.record.mode_id = Some("auto".into());
            s.config.mode = Some("auto".into());
        });
        svc.persist_session_record(&bot.id);

        // Same CLI child session inherits Bot's "auto" instead of global default "default".
        let agy_child = svc
            .create_session(
                &proj.id,
                AgentKind::Agy,
                Some("子任务 A".into()),
                false,
                None,
                vec![],
            )
            .await
            .unwrap();
        assert_eq!(agy_child.mode_id.as_deref(), Some("default"));
        let inherited_agy = svc.sync_bot_permission_to_session(&agy_child.id).await;
        assert_eq!(inherited_agy.as_deref(), Some("auto"));
        let updated_agy = svc.session_record(&agy_child.id).unwrap();
        assert_eq!(updated_agy.mode_id.as_deref(), Some("auto"));
        assert!(svc.is_session_full_access(&agy_child.id));

        // Cross-CLI child session (Codex) inherits Bot's full-access semantically as "danger-full-access".
        let codex_child = svc
            .create_session(
                &proj.id,
                AgentKind::Codex,
                Some("子任务 B".into()),
                false,
                None,
                vec![],
            )
            .await
            .unwrap();
        assert_eq!(codex_child.mode_id.as_deref(), Some("on-request"));
        let inherited_codex = svc.sync_bot_permission_to_session(&codex_child.id).await;
        assert_eq!(inherited_codex.as_deref(), Some("danger-full-access"));
        let updated_codex = svc.session_record(&codex_child.id).unwrap();
        assert_eq!(updated_codex.mode_id.as_deref(), Some("danger-full-access"));
        assert!(svc.is_session_full_access(&codex_child.id));
    }

    #[test]
    fn ensure_bot_workspace_layout_creates_starters_without_overwriting_existing_notes() {
        let dir = std::env::temp_dir().join(format!(
            "aio-bot-ws-test-{}",
            uuid::Uuid::new_v4()
        ));
        ensure_bot_workspace_layout(&dir).expect("initial layout should succeed");
        assert!(dir.join("AGENTS.md").is_file());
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

        // Smooth upgrade: unmodified legacy built-in AGENTS.md (including CRLF) upgrades to latest.
        let legacy_crlf = LEGACY_DEFAULT_BOT_AGENTS_MDS[1].replace('\n', "\r\n");
        std::fs::write(dir.join("AGENTS.md"), legacy_crlf).expect("write legacy agents");
        ensure_bot_workspace_layout(&dir).expect("legacy upgrade should succeed");
        let upgraded = std::fs::read_to_string(dir.join("AGENTS.md")).expect("read upgraded");
        assert!(upgraded.contains("会话复用优先原则"));
        assert!(upgraded.contains("默认优先复用现存会话"));

        // Custom user AGENTS.md must never be overwritten.
        let custom_agents = "# 我的专属 Bot 规范\n- 不要覆盖我\n";
        std::fs::write(dir.join("AGENTS.md"), custom_agents).expect("write custom agents");
        ensure_bot_workspace_layout(&dir).expect("custom preserve should succeed");
        assert_eq!(
            std::fs::read_to_string(dir.join("AGENTS.md")).expect("read custom agents"),
            custom_agents
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn extract_reply_image_paths_finds_markdown_and_bare_local_images_and_skips_urls() {
        let dir = tempfile::tempdir().unwrap();
        let img1 = dir.path().join("chart 1.png");
        let img2 = dir.path().join("shot.jpg");
        let svg = dir.path().join("icon.svg");
        std::fs::write(&img1, b"\x89PNG\r\n\x1a\nfake").unwrap();
        std::fs::write(&img2, b"\xff\xd8\xff\xe0fake").unwrap();
        std::fs::write(&svg, b"<svg/>").unwrap();

        let md = format!(
            "结果如下：\n![图表](<{}>)\n以及截图 `{}`，忽略外链 ![web](https://example.com/a.png) 和不存在的 `/tmp/nope-99999.png` 与 `{}`。",
            img1.display(),
            img2.display(),
            svg.display(),
        );
        let found = extract_reply_image_paths(
            &md,
            &dir.path().to_string_lossy(),
            &ExecutionEnv::Local,
        );
        assert_eq!(found, vec![img1, img2]);
    }
}
