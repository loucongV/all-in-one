//! DataGrip-style SQL Database Workbench (`DomainTab::Sql`).
//!
//! Powered by `aio-db` (OpenIDEA's `ide-db` + `ide-ssh`), supporting MySQL, TiDB, PostgreSQL,
//! ClickHouse, SQLite, SQL Server, and Oracle with virtual-scrolling results, schema-aware
//! completion, production write guards, and one-click AIO SSH Host tunnel reuse.

mod grid;
mod highlight;
mod redis;
mod render;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use aio_db::ide_core::{CancellationToken, IpcPath};
use aio_db::ide_db::{
    DataSource, Databases, DbColor, DbSsh, DbSshAuth, HistoryEntry, PlanNode, QueryResult, SortKey,
    TableDetails, TableInfo,
};
use aio_db::{
    ConnectionType, DbKernel, DbPreset, RedisDeployMode, RedisSource, SavedConsoleTab, SqlRisk,
    SqlWorkbenchStoreState, classify_sql_risk, export, map_aio_host_to_ssh,
};
use aio_platform::Database;
use aio_platform::ssh::Host as SshHost;
use aio_workbench::WorkbenchService;
use gpui::{
    App, AppContext as _, ClipboardItem, Context, Entity, EntityInputHandler as _, ScrollHandle,
    Subscription, Window,
};
use gpui_base::input::{EditorState, InputHighlighter, InputHighlighterFactory};
use gpui_component::input::{InputEvent, InputState};
use gpui_component::table::{ColumnSort, TableEvent, TableState};
use uuid::Uuid;

use self::grid::{RemoteSortHandler, SqlResultTableDelegate};
use self::highlight::{SharedSqlCompletion, SqlCompletionProvider, SqlInputHighlighter};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SqlKeyOutcome {
    Handled,
    Ignored,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BottomPaneTab {
    Result,
    Plan,
    Message,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SshTunnelMode {
    Disabled,
    AioHost,
    Custom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectionFormTab {
    General,
    SshTunnel,
}

#[derive(Debug, Clone)]
pub struct ConnectionFormState {
    pub editing_id: Option<String>,
    pub editing_is_redis: bool,
    pub preset: DbPreset,
    pub active_tab: ConnectionFormTab,
    pub connection_type: ConnectionType,
    pub redis_mode: RedisDeployMode,
    pub redis_tls: bool,
    pub save_password: bool,
    pub has_saved_password: bool,
    pub forget_password: bool,
    pub read_only: bool,
    pub tags: Vec<String>,
    pub ssh_mode: SshTunnelMode,
    pub selected_aio_host_id: Option<Uuid>,
    pub ssh_auth: DbSshAuth,
    pub ssh_save_secret: bool,
    pub testing: bool,
    pub test_feedback: Option<Result<String, String>>,
}

#[derive(Debug, Clone)]
pub enum SqlOverlay {
    ConnectionForm(ConnectionFormState),
    ConfirmDangerousSql {
        tab_id: String,
        target_id: String,
        source_name: String,
        risk: SqlRisk,
        statements: Vec<String>,
    },
    History {
        source_name: String,
        entries: Vec<HistoryEntry>,
    },
    ConfirmDeleteSource {
        source_id: String,
        source_name: String,
        is_redis: bool,
    },
}

pub enum SqlTabKind {
    Console {
        editor: Entity<EditorState>,
        completion: SharedSqlCompletion,
        table: Entity<TableState<SqlResultTableDelegate>>,
        last_result: Option<QueryResult>,
        last_plan: Vec<PlanNode>,
        last_message: Option<String>,
        last_error: Option<String>,
        bottom_tab: BottomPaneTab,
        selected_cell: Option<(usize, usize)>,
        _table_sub: Subscription,
    },
    TableData {
        source_id: String,
        database: Option<String>,
        schema: String,
        table_name: String,
        filter_input: Entity<InputState>,
        sort: Option<(String, bool)>,
        offset: u64,
        limit: u64,
        table: Entity<TableState<SqlResultTableDelegate>>,
        last_result: Option<QueryResult>,
        details: Option<Box<TableDetails>>,
        last_error: Option<String>,
        selected_cell: Option<(usize, usize)>,
        _subs: Vec<Subscription>,
    },
    Ddl {
        editor: Entity<EditorState>,
    },
    RedisBrowser(Box<redis::RedisBrowserState>),
}

pub struct SqlTab {
    pub id: String,
    pub title: String,
    pub source_id: Option<String>,
    pub database: Option<String>,
    pub running: bool,
    pub cancel: Option<CancellationToken>,
    pub kind: SqlTabKind,
}

pub struct SqlWorkbenchView {
    db: Database,
    service: Arc<WorkbenchService>,
    runtime: tokio::runtime::Handle,
    kernel: Arc<DbKernel>,
    pub(super) store: SqlWorkbenchStoreState,

    pub(super) sources: Vec<DataSource>,
    pub(super) aio_hosts: Vec<SshHost>,
    pub(super) connected_sources: HashSet<String>,
    pub(super) manual_tx_sources: HashSet<String>,
    pub(super) expanded_sources: HashSet<String>,
    pub(super) expanded_databases: HashSet<(String, String)>,
    pub(super) expanded_schemas: HashSet<(String, String, String)>,
    pub(super) expanded_tables: HashSet<(String, String, String, String)>,
    pub(super) databases_by_source: HashMap<String, Databases>,
    pub(super) schemas_by_db: HashMap<(String, String), Vec<String>>,
    pub(super) tables_by_schema: HashMap<(String, String, String), Vec<TableInfo>>,
    pub(super) details_by_table: HashMap<(String, String, String, String), TableDetails>,
    pub(super) loading_nodes: HashSet<String>,
    pub(super) source_errors: HashMap<String, String>,

    pub(super) tree_scroll: ScrollHandle,
    pub(super) tree_filter_input: Entity<InputState>,

    pub(super) tabs: Vec<SqlTab>,
    pub(super) active_tab_id: Option<String>,
    next_console_num: usize,

    pub(super) overlay: Option<SqlOverlay>,
    // Connection modal inputs (created once and reused cleanly across modal opens).
    pub(super) f_name: Entity<InputState>,
    pub(super) f_host: Entity<InputState>,
    pub(super) f_port: Entity<InputState>,
    pub(super) f_database: Entity<InputState>,
    pub(super) f_user: Entity<InputState>,
    pub(super) f_password: Entity<InputState>,
    pub(super) f_file: Entity<InputState>,
    pub(super) f_url: Entity<InputState>,
    pub(super) f_socket: Entity<InputState>,
    pub(super) f_cluster_nodes: Entity<InputState>,
    pub(super) f_tag_input: Entity<InputState>,
    pub(super) f_ssh_host: Entity<InputState>,
    pub(super) f_ssh_port: Entity<InputState>,
    pub(super) f_ssh_user: Entity<InputState>,
    pub(super) f_ssh_key: Entity<InputState>,
    pub(super) f_ssh_secret: Entity<InputState>,

    pub(super) notice: Option<(String, bool)>,
    notice_seq: u64,
    _subscriptions: Vec<Subscription>,
}

impl SqlWorkbenchView {
    pub fn new(
        db: Database,
        service: Arc<WorkbenchService>,
        runtime: tokio::runtime::Handle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let kernel = Arc::new(DbKernel::new(DbKernel::default_data_dir()));
        let store = SqlWorkbenchStoreState::load(&db);
        let sources = kernel.manager().sources().unwrap_or_default();
        let aio_hosts = service.load_hosts().unwrap_or_default();

        let tree_filter_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("过滤数据源 / 表名..."));
        let sub_filter = cx.subscribe_in(
            &tree_filter_input,
            window,
            |_this, _, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::Change) {
                    cx.notify();
                }
            },
        );

        let f_name = cx.new(|cx| InputState::new(window, cx).placeholder("例如：生产订单库 MySQL"));
        let f_host = cx.new(|cx| InputState::new(window, cx).placeholder("127.0.0.1"));
        let f_port = cx.new(|cx| InputState::new(window, cx).placeholder("3306"));
        let f_database = cx.new(|cx| InputState::new(window, cx).placeholder("可选，默认库名"));
        let f_user = cx.new(|cx| InputState::new(window, cx).placeholder("root"));
        let f_password = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("留空表示保持原密码或免密")
                .masked(true)
        });
        let f_file =
            cx.new(|cx| InputState::new(window, cx).placeholder("/path/to/database.sqlite"));
        let f_url = cx.new(|cx| {
            InputState::new(window, cx).placeholder("例如 mysql://root@127.0.0.1:3306/db 或 redis://127.0.0.1:6379/0")
        });
        let f_socket = cx.new(|cx| {
            InputState::new(window, cx).placeholder("/var/run/postgresql 或 /var/run/redis/redis-server.sock")
        });
        let f_cluster_nodes = cx.new(|cx| {
            InputState::new(window, cx).placeholder("多个节点用逗号分隔，例如 10.0.0.1:7001, 10.0.0.2:7002")
        });
        let f_tag_input = cx.new(|cx| InputState::new(window, cx).placeholder("输入标签后按回车"));
        let sub_tag = cx.subscribe_in(
            &f_tag_input,
            window,
            |this, _, ev: &InputEvent, window, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    this.commit_form_tags(window, cx);
                }
            },
        );
        let f_ssh_host = cx.new(|cx| InputState::new(window, cx).placeholder("跳板机地址"));
        let f_ssh_port = cx.new(|cx| InputState::new(window, cx).placeholder("22"));
        let f_ssh_user = cx.new(|cx| InputState::new(window, cx).placeholder("SSH 用户名"));
        let f_ssh_key = cx.new(|cx| InputState::new(window, cx).placeholder("~/.ssh/id_ed25519"));
        let f_ssh_secret = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("SSH 密码或私钥口令（可选）")
                .masked(true)
        });

        let mut view = Self {
            db,
            service,
            runtime,
            kernel,
            store,
            sources,
            aio_hosts,
            connected_sources: HashSet::new(),
            manual_tx_sources: HashSet::new(),
            expanded_sources: HashSet::new(),
            expanded_databases: HashSet::new(),
            expanded_schemas: HashSet::new(),
            expanded_tables: HashSet::new(),
            databases_by_source: HashMap::new(),
            schemas_by_db: HashMap::new(),
            tables_by_schema: HashMap::new(),
            details_by_table: HashMap::new(),
            loading_nodes: HashSet::new(),
            source_errors: HashMap::new(),
            tree_scroll: ScrollHandle::new(),
            tree_filter_input,
            tabs: Vec::new(),
            active_tab_id: None,
            next_console_num: 1,
            overlay: None,
            f_name,
            f_host,
            f_port,
            f_database,
            f_user,
            f_password,
            f_file,
            f_url,
            f_socket,
            f_cluster_nodes,
            f_tag_input,
            f_ssh_host,
            f_ssh_port,
            f_ssh_user,
            f_ssh_key,
            f_ssh_secret,
            notice: None,
            notice_seq: 0,
            _subscriptions: vec![sub_filter, sub_tag],
        };

        // Restore saved SQL console tabs when present.
        let saved_tabs = view.store.console_tabs.clone();
        let saved_active = view.store.active_tab_id.clone();
        for saved in saved_tabs {
            view.next_console_num += 1;
            view.spawn_console_tab(
                saved.id,
                saved.title,
                saved.source_id,
                saved.database,
                saved.sql,
                window,
                cx,
            );
        }
        if let Some(active) = saved_active
            && view.tabs.iter().any(|t| t.id == active)
        {
            view.active_tab_id = Some(active);
        } else {
            view.active_tab_id = view.tabs.first().map(|t| t.id.clone());
        }

        view
    }

    pub fn has_overlay(&self) -> bool {
        self.overlay.is_some()
    }

    pub(super) fn set_notice(&mut self, msg: impl Into<String>, is_error: bool) {
        self.notice_seq = self.notice_seq.wrapping_add(1);
        self.notice = Some((msg.into(), is_error));
    }

    pub(super) fn set_transient_notice(
        &mut self,
        msg: impl Into<String>,
        secs: u64,
        cx: &mut Context<Self>,
    ) {
        self.notice_seq = self.notice_seq.wrapping_add(1);
        let seq = self.notice_seq;
        self.notice = Some((msg.into(), false));
        let runtime = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let _ = runtime
                .spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_secs(secs)).await;
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                if view.notice_seq == seq {
                    view.notice = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn persist_state(&mut self, cx: &App) {
        self.store.console_tabs = self
            .tabs
            .iter()
            .filter_map(|tab| match &tab.kind {
                SqlTabKind::Console { editor, .. } => Some(SavedConsoleTab {
                    id: tab.id.clone(),
                    title: tab.title.clone(),
                    source_id: tab.source_id.clone(),
                    database: tab.database.clone(),
                    sql: editor.read(cx).value().to_string(),
                }),
                _ => None,
            })
            .collect();
        self.store.active_tab_id = self.active_tab_id.clone();
        let _ = self.store.save(&self.db);
    }

    pub(super) fn active_tab(&self) -> Option<&SqlTab> {
        let id = self.active_tab_id.as_deref()?;
        self.tabs.iter().find(|t| t.id == id)
    }

    pub(super) fn active_tab_mut(&mut self) -> Option<&mut SqlTab> {
        let id = self.active_tab_id.clone()?;
        self.tabs.iter_mut().find(|t| t.id == id)
    }

    pub(super) fn source_by_id(&self, id: &str) -> Option<&DataSource> {
        self.sources.iter().find(|s| s.id == id)
    }

    pub(super) fn redis_source_by_id(&self, id: &str) -> Option<&RedisSource> {
        self.store.redis_sources.iter().find(|s| s.id == id)
    }

    pub(super) fn tags_for_sql_source(&self, id: &str) -> Vec<String> {
        self.store
            .tags_by_source
            .get(id)
            .cloned()
            .unwrap_or_default()
    }

    pub(super) fn is_prod_tagged(tags: &[String]) -> bool {
        tags.iter().any(|t| {
            let lower = t.to_ascii_lowercase();
            lower.contains("生产") || lower == "prod" || lower == "production" || lower == "prd"
        })
    }

    pub(super) fn has_saved_password(&self, source_id: &str) -> bool {
        self.store.saved_password_ids.contains(source_id)
            || self.kernel.secrets().has_saved(source_id)
    }

    pub(super) fn commit_form_tags(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let raw = self.f_tag_input.read(cx).value().to_string();
        if let Some(SqlOverlay::ConnectionForm(form)) = &mut self.overlay {
            append_tags(&mut form.tags, &raw);
        }
        self.f_tag_input
            .update(cx, |st, cx| st.set_value("", window, cx));
        cx.notify();
    }

    pub(super) fn refresh_aio_hosts(&mut self) {
        if let Ok(hosts) = self.service.load_hosts() {
            self.aio_hosts = hosts;
        }
    }

    fn resolve_aio_ssh_secret(&self, source_id: &str) -> Option<String> {
        let host_id = self.store.ssh_host_links.get(source_id)?;
        let host = self.aio_hosts.iter().find(|h| &h.id == host_id)?;
        map_aio_host_to_ssh(host).secret
    }

    /// Hydrates both AIO's WSL-safe saved DB password and any linked AIO SSH Host secret
    /// strictly in-memory into `DbManager` before connecting or querying.
    async fn sync_linked_ssh_secret(
        kernel: &DbKernel,
        source_id: &str,
        ssh_secret: Option<String>,
    ) {
        if let Ok(Some(pw)) = kernel.secrets().load(source_id) {
            let _ = kernel
                .manager()
                .set_password(source_id, Some(pw.to_string()), false)
                .await;
        }
        if let Some(secret) = ssh_secret {
            let _ = kernel
                .manager()
                .set_ssh_secret(source_id, Some(secret), false)
                .await;
        }
    }

    // -------------------------------------------------------------------------
    // Console / Table / DDL Tab Management
    // -------------------------------------------------------------------------

    pub fn open_new_console(
        &mut self,
        source_id: Option<String>,
        database: Option<String>,
        initial_sql: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let chosen_source = source_id.or_else(|| self.sources.first().map(|s| s.id.clone()));
        let chosen_db = database.or_else(|| {
            chosen_source
                .as_deref()
                .and_then(|id| self.source_by_id(id))
                .map(|s| s.database.clone())
                .filter(|d| !d.is_empty())
        });
        let id = Uuid::new_v4().to_string();
        let title = format!("console-{}.sql", self.next_console_num);
        self.next_console_num += 1;

        self.spawn_console_tab(
            id.clone(),
            title,
            chosen_source.clone(),
            chosen_db.clone(),
            initial_sql,
            window,
            cx,
        );
        self.active_tab_id = Some(id.clone());
        if let Some(src_id) = chosen_source {
            self.load_completion_for_tab(id, src_id, chosen_db, window, cx);
        }
        self.persist_state(cx);
        cx.notify();
    }

    #[allow(clippy::too_many_arguments)]
    fn spawn_console_tab(
        &mut self,
        id: String,
        title: String,
        source_id: Option<String>,
        database: Option<String>,
        initial_sql: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let completion: SharedSqlCompletion = Arc::new(Mutex::new(None));
        let completion_provider = Rc::new(SqlCompletionProvider::new(Arc::clone(&completion)));
        let factory: InputHighlighterFactory =
            Rc::new(|_| Some(Box::new(SqlInputHighlighter::new()) as Box<dyn InputHighlighter>));
        let editor = cx.new(|cx| {
            let mut st = EditorState::new(window, cx)
                .line_number(true)
                .searchable(true)
                .indent_guides(true)
                .soft_wrap(false)
                .default_value(initial_sql);
            st.set_highlighter_factory(factory, cx);
            st.set_highlighter("sql", cx);
            st.lsp_mut().completion_provider = Some(completion_provider);
            st
        });

        let tab_id_for_sub = id.clone();
        let table = cx.new(|cx| {
            TableState::new(SqlResultTableDelegate::empty(), window, cx)
                .cell_selectable(true)
                .row_selectable(true)
        });
        let table_sub = cx.subscribe(&table, move |this, _, ev: &TableEvent, cx| match ev {
            TableEvent::SelectCell(r, c) => {
                if let Some(tab) = this.tabs.iter_mut().find(|t| t.id == tab_id_for_sub)
                    && let SqlTabKind::Console { selected_cell, .. } = &mut tab.kind
                {
                    *selected_cell = Some((*r, *c));
                    cx.notify();
                }
            }
            TableEvent::SelectRow(r) => {
                if let Some(tab) = this.tabs.iter_mut().find(|t| t.id == tab_id_for_sub)
                    && let SqlTabKind::Console { selected_cell, .. } = &mut tab.kind
                {
                    *selected_cell = Some((*r, 1));
                    cx.notify();
                }
            }
            _ => {}
        });

        self.tabs.push(SqlTab {
            id,
            title,
            source_id,
            database,
            running: false,
            cancel: None,
            kind: SqlTabKind::Console {
                editor,
                completion,
                table,
                last_result: None,
                last_plan: Vec::new(),
                last_message: None,
                last_error: None,
                bottom_tab: BottomPaneTab::Result,
                selected_cell: None,
                _table_sub: table_sub,
            },
        });
    }

    pub fn close_tab(&mut self, tab_id: &str, cx: &mut Context<Self>) {
        if let Some(idx) = self.tabs.iter().position(|t| t.id == tab_id) {
            if let Some(cancel) = &self.tabs[idx].cancel {
                cancel.cancel();
            }
            self.tabs.remove(idx);
            if self.active_tab_id.as_deref() == Some(tab_id) {
                let next_idx = idx.min(self.tabs.len().saturating_sub(1));
                self.active_tab_id = self.tabs.get(next_idx).map(|t| t.id.clone());
            }
            self.persist_state(cx);
            cx.notify();
        }
    }

    pub fn select_tab(&mut self, tab_id: String, cx: &mut Context<Self>) {
        self.active_tab_id = Some(tab_id);
        self.persist_state(cx);
        cx.notify();
    }

    pub fn set_active_tab_source(
        &mut self,
        source_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let default_db = self
            .source_by_id(&source_id)
            .map(|s| s.database.clone())
            .filter(|d| !d.is_empty());
        let tab_id = if let Some(tab) = self.active_tab_mut() {
            tab.source_id = Some(source_id.clone());
            tab.database = default_db.clone();
            Some(tab.id.clone())
        } else {
            None
        };
        if let Some(tid) = tab_id {
            self.load_completion_for_tab(tid, source_id, default_db, window, cx);
        }
        self.persist_state(cx);
        cx.notify();
    }

    pub fn set_active_tab_database(
        &mut self,
        database: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pair = if let Some(tab) = self.active_tab_mut() {
            tab.database = Some(database.clone());
            tab.source_id.clone().map(|s| (tab.id.clone(), s))
        } else {
            None
        };
        if let Some((tid, sid)) = pair {
            self.load_completion_for_tab(tid, sid, Some(database), window, cx);
        }
        self.persist_state(cx);
        cx.notify();
    }

    fn load_completion_for_tab(
        &mut self,
        tab_id: String,
        source_id: String,
        database: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(completion_slot) = self.tabs.iter().find_map(|t| {
            if t.id == tab_id
                && let SqlTabKind::Console { completion, .. } = &t.kind
            {
                Some(Arc::clone(completion))
            } else {
                None
            }
        }) else {
            return;
        };

        let kernel = Arc::clone(&self.kernel);
        let runtime = self.runtime.clone();
        let target = DbKernel::target_id(&source_id, database.as_deref());
        let ssh_secret = self.resolve_aio_ssh_secret(&source_id);

        cx.spawn_in(window, async move |_this, _cx| {
            let model = runtime
                .spawn(async move {
                    Self::sync_linked_ssh_secret(&kernel, &source_id, ssh_secret).await;
                    kernel.manager().completion(&target).await
                })
                .await
                .ok()
                .and_then(|r| r.ok());
            if let Some(model) = model {
                *completion_slot.lock().expect("completion lock") = Some(Arc::new(model));
            }
        })
        .detach();
    }

    // -------------------------------------------------------------------------
    // Connection Modal (Add / Edit / Test / Save / Delete)
    // -------------------------------------------------------------------------

    pub fn open_new_connection_modal(
        &mut self,
        preset: DbPreset,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.refresh_aio_hosts();
        self.f_name.update(cx, |s, cx| s.set_value("", window, cx));
        self.f_host
            .update(cx, |s, cx| s.set_value("127.0.0.1", window, cx));
        self.f_port.update(cx, |s, cx| {
            s.set_value(
                preset
                    .default_port()
                    .map(|p| p.to_string())
                    .unwrap_or_default(),
                window,
                cx,
            )
        });
        self.f_database.update(cx, |s, cx| {
            s.set_value(if preset.is_redis() { "0" } else { "" }, window, cx)
        });
        self.f_user.update(cx, |s, cx| {
            let def = match preset {
                DbPreset::Mysql | DbPreset::Tidb => "root",
                DbPreset::Postgres => "postgres",
                DbPreset::Clickhouse => "default",
                _ => "",
            };
            s.set_value(def, window, cx);
        });
        self.f_password.update(cx, |s, cx| {
            s.set_value("", window, cx);
            s.set_placeholder("留空表示免密", window, cx);
        });
        self.f_file.update(cx, |s, cx| s.set_value("", window, cx));
        self.f_url.update(cx, |s, cx| s.set_value("", window, cx));
        self.f_socket.update(cx, |s, cx| s.set_value("", window, cx));
        self.f_cluster_nodes
            .update(cx, |s, cx| s.set_value("", window, cx));
        self.f_tag_input
            .update(cx, |s, cx| s.set_value("", window, cx));
        self.f_ssh_host.update(cx, |s, cx| s.set_value("", window, cx));
        self.f_ssh_port.update(cx, |s, cx| s.set_value("22", window, cx));
        self.f_ssh_user.update(cx, |s, cx| s.set_value("", window, cx));
        self.f_ssh_key
            .update(cx, |s, cx| s.set_value("~/.ssh/id_ed25519", window, cx));
        self.f_ssh_secret.update(cx, |s, cx| s.set_value("", window, cx));

        let default_aio_host = self.aio_hosts.first().map(|h| h.id);
        self.overlay = Some(SqlOverlay::ConnectionForm(ConnectionFormState {
            editing_id: None,
            editing_is_redis: false,
            preset,
            active_tab: ConnectionFormTab::General,
            connection_type: ConnectionType::Default,
            redis_mode: RedisDeployMode::Standalone,
            redis_tls: false,
            save_password: true,
            has_saved_password: false,
            forget_password: false,
            read_only: false,
            tags: Vec::new(),
            ssh_mode: SshTunnelMode::Disabled,
            selected_aio_host_id: default_aio_host,
            ssh_auth: DbSshAuth::KeyPair,
            ssh_save_secret: false,
            testing: false,
            test_feedback: None,
        }));
        self.f_name.update(cx, |s, cx| s.focus(window, cx));
        cx.notify();
    }

    pub fn open_edit_connection_modal(
        &mut self,
        source_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(src) = self.source_by_id(source_id).cloned() else {
            return;
        };
        self.refresh_aio_hosts();
        let preset = DbPreset::from_source(&src).unwrap_or(DbPreset::Mysql);
        let linked_host = self.store.ssh_host_links.get(&src.id).copied();
        let has_saved_pw = self.has_saved_password(&src.id);
        let tags = self.tags_for_sql_source(&src.id);
        let conn_type = if src.url_only {
            ConnectionType::UrlOnly
        } else if src.host.starts_with('/') {
            ConnectionType::UnixSocket
        } else {
            ConnectionType::Default
        };

        self.f_name
            .update(cx, |s, cx| s.set_value(src.name.clone(), window, cx));
        self.f_host.update(cx, |s, cx| {
            s.set_value(
                if conn_type == ConnectionType::UnixSocket {
                    "127.0.0.1".to_owned()
                } else {
                    src.host.clone()
                },
                window,
                cx,
            )
        });
        self.f_socket.update(cx, |s, cx| {
            s.set_value(
                if conn_type == ConnectionType::UnixSocket {
                    src.host.clone()
                } else {
                    String::new()
                },
                window,
                cx,
            )
        });
        self.f_url
            .update(cx, |s, cx| s.set_value(src.url.clone(), window, cx));
        self.f_cluster_nodes
            .update(cx, |s, cx| s.set_value("", window, cx));
        self.f_tag_input
            .update(cx, |s, cx| s.set_value("", window, cx));
        self.f_port.update(cx, |s, cx| {
            let p = src
                .port
                .or_else(|| preset.default_port())
                .map(|v| v.to_string())
                .unwrap_or_default();
            s.set_value(p, window, cx);
        });
        self.f_database
            .update(cx, |s, cx| s.set_value(src.database.clone(), window, cx));
        self.f_user
            .update(cx, |s, cx| s.set_value(src.user.clone(), window, cx));
        self.f_password.update(cx, |s, cx| {
            s.set_value("", window, cx);
            s.set_placeholder(
                if has_saved_pw {
                    "已保存密码（留空保持不变）"
                } else {
                    "输入新密码（留空保持不变）"
                },
                window,
                cx,
            );
        });
        self.f_file.update(cx, |s, cx| {
            let f = src
                .file
                .as_ref()
                .map(|p| p.to_path_buf().to_string_lossy().into_owned())
                .unwrap_or_default();
            s.set_value(f, window, cx);
        });

        let (ssh_mode, selected_aio_host_id, ssh_auth, ssh_save_secret) =
            if let Some(host_id) = linked_host {
                self.f_ssh_host.update(cx, |s, cx| s.set_value("", window, cx));
                self.f_ssh_port.update(cx, |s, cx| s.set_value("22", window, cx));
                self.f_ssh_user.update(cx, |s, cx| s.set_value("", window, cx));
                self.f_ssh_key
                    .update(cx, |s, cx| s.set_value("~/.ssh/id_ed25519", window, cx));
                self.f_ssh_secret
                    .update(cx, |s, cx| s.set_value("", window, cx));
                (
                    SshTunnelMode::AioHost,
                    Some(host_id),
                    DbSshAuth::KeyPair,
                    false,
                )
            } else if let Some(ssh) = &src.ssh
                && ssh.enabled
            {
                self.f_ssh_host
                    .update(cx, |s, cx| s.set_value(ssh.host.clone(), window, cx));
                self.f_ssh_port.update(cx, |s, cx| {
                    s.set_value(ssh.port.unwrap_or(22).to_string(), window, cx)
                });
                self.f_ssh_user
                    .update(cx, |s, cx| s.set_value(ssh.user.clone(), window, cx));
                self.f_ssh_key
                    .update(cx, |s, cx| s.set_value(ssh.key_file.clone(), window, cx));
                self.f_ssh_secret
                    .update(cx, |s, cx| s.set_value("", window, cx));
                (
                    SshTunnelMode::Custom,
                    self.aio_hosts.first().map(|h| h.id),
                    ssh.auth,
                    ssh.save_secret,
                )
            } else {
                self.f_ssh_host.update(cx, |s, cx| s.set_value("", window, cx));
                self.f_ssh_port.update(cx, |s, cx| s.set_value("22", window, cx));
                self.f_ssh_user.update(cx, |s, cx| s.set_value("", window, cx));
                self.f_ssh_key
                    .update(cx, |s, cx| s.set_value("~/.ssh/id_ed25519", window, cx));
                self.f_ssh_secret
                    .update(cx, |s, cx| s.set_value("", window, cx));
                (
                    SshTunnelMode::Disabled,
                    self.aio_hosts.first().map(|h| h.id),
                    DbSshAuth::KeyPair,
                    false,
                )
            };

        self.overlay = Some(SqlOverlay::ConnectionForm(ConnectionFormState {
            editing_id: Some(src.id),
            editing_is_redis: false,
            preset,
            active_tab: ConnectionFormTab::General,
            connection_type: conn_type,
            redis_mode: RedisDeployMode::Standalone,
            redis_tls: false,
            save_password: src.save_password,
            has_saved_password: has_saved_pw,
            forget_password: false,
            read_only: src.read_only,
            tags,
            ssh_mode,
            selected_aio_host_id,
            ssh_auth,
            ssh_save_secret,
            testing: false,
            test_feedback: None,
        }));
        cx.notify();
    }

    pub fn open_edit_redis_connection_modal(
        &mut self,
        source_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(src) = self.redis_source_by_id(source_id).cloned() else {
            return;
        };
        self.refresh_aio_hosts();
        let has_saved_pw = self.has_saved_password(&src.id);

        self.f_name
            .update(cx, |s, cx| s.set_value(src.name.clone(), window, cx));
        self.f_host
            .update(cx, |s, cx| s.set_value(src.host.clone(), window, cx));
        self.f_port
            .update(cx, |s, cx| s.set_value(src.port.to_string(), window, cx));
        self.f_database
            .update(cx, |s, cx| s.set_value(src.db.to_string(), window, cx));
        self.f_user
            .update(cx, |s, cx| s.set_value(src.username.clone(), window, cx));
        self.f_password.update(cx, |s, cx| {
            s.set_value("", window, cx);
            s.set_placeholder(
                if has_saved_pw {
                    "已保存密码（留空保持不变）"
                } else {
                    "留空表示免密"
                },
                window,
                cx,
            );
        });
        self.f_url
            .update(cx, |s, cx| s.set_value(src.url.clone(), window, cx));
        self.f_socket
            .update(cx, |s, cx| s.set_value(src.socket_path.clone(), window, cx));
        self.f_cluster_nodes.update(cx, |s, cx| {
            s.set_value(src.cluster_nodes.clone(), window, cx)
        });
        self.f_tag_input
            .update(cx, |s, cx| s.set_value("", window, cx));

        let (ssh_mode, selected_aio_host_id) = match src.aio_ssh_host_id {
            Some(hid) => (SshTunnelMode::AioHost, Some(hid)),
            None => (SshTunnelMode::Disabled, self.aio_hosts.first().map(|h| h.id)),
        };

        self.overlay = Some(SqlOverlay::ConnectionForm(ConnectionFormState {
            editing_id: Some(src.id),
            editing_is_redis: true,
            preset: DbPreset::Redis,
            active_tab: ConnectionFormTab::General,
            connection_type: src.connection_type,
            redis_mode: src.mode,
            redis_tls: src.tls,
            save_password: src.save_password,
            has_saved_password: has_saved_pw,
            forget_password: false,
            read_only: src.read_only,
            tags: src.tags,
            ssh_mode,
            selected_aio_host_id,
            ssh_auth: DbSshAuth::KeyPair,
            ssh_save_secret: false,
            testing: false,
            test_feedback: None,
        }));
        cx.notify();
    }

    pub(super) fn switch_form_preset(
        &mut self,
        preset: DbPreset,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(SqlOverlay::ConnectionForm(form)) = &mut self.overlay {
            let prev_default_port = form.preset.default_port().map(|p| p.to_string());
            let prev_was_redis = form.preset.is_redis();
            form.preset = preset;
            form.test_feedback = None;
            let cur_port = self.f_port.read(cx).value().trim().to_owned();
            if cur_port.is_empty() || prev_default_port.as_deref() == Some(cur_port.as_str()) {
                self.f_port.update(cx, |s, cx| {
                    s.set_value(
                        preset
                            .default_port()
                            .map(|p| p.to_string())
                            .unwrap_or_default(),
                        window,
                        cx,
                    )
                });
            }
            if preset.is_redis() && !prev_was_redis {
                let cur_db = self.f_database.read(cx).value().trim().to_owned();
                if cur_db.is_empty() {
                    self.f_database
                        .update(cx, |s, cx| s.set_value("0", window, cx));
                }
            } else if !preset.is_redis() && prev_was_redis {
                let cur_db = self.f_database.read(cx).value().trim().to_owned();
                if cur_db == "0" {
                    self.f_database
                        .update(cx, |s, cx| s.set_value("", window, cx));
                }
            }
            cx.notify();
        }
    }

    fn collect_form_tags(&self, form: &ConnectionFormState, cx: &App) -> Vec<String> {
        let mut tags = form.tags.clone();
        let pending = self.f_tag_input.read(cx).value().to_string();
        append_tags(&mut tags, &pending);
        tags
    }

    fn build_redis_from_form(
        &self,
        form: &ConnectionFormState,
        cx: &App,
    ) -> Result<BuiltRedisForm, String> {
        let id = form
            .editing_id
            .clone()
            .unwrap_or_else(|| Uuid::new_v4().to_string());
        let raw_name = self.f_name.read(cx).value().trim().to_owned();
        let host = self.f_host.read(cx).value().trim().to_owned();
        let port_raw = self.f_port.read(cx).value().trim().to_owned();
        let port = if port_raw.is_empty() {
            6379
        } else {
            port_raw
                .parse::<u16>()
                .map_err(|_| "端口必须是 1-65535 的数字".to_owned())?
        };
        let db_raw = self.f_database.read(cx).value().trim().to_owned();
        let db = if db_raw.is_empty() {
            0
        } else {
            db_raw
                .parse::<u8>()
                .map_err(|_| "Redis DB 索引必须是 0-15 的数字".to_owned())?
        };
        let cluster_nodes = self.f_cluster_nodes.read(cx).value().trim().to_owned();
        let socket_path = self.f_socket.read(cx).value().trim().to_owned();
        let url = self.f_url.read(cx).value().trim().to_owned();
        let username = self.f_user.read(cx).value().trim().to_owned();
        let password_raw = self.f_password.read(cx).value().to_string();
        let tags = self.collect_form_tags(form, cx);

        match form.connection_type {
            ConnectionType::UrlOnly if url.is_empty() => {
                return Err("请填写 Redis 连接 URL".into());
            }
            ConnectionType::UnixSocket if socket_path.is_empty() => {
                return Err("请填写 Redis Unix Socket 路径".into());
            }
            ConnectionType::Default
                if form.redis_mode == RedisDeployMode::Standalone && host.is_empty() =>
            {
                return Err("请填写 Redis 主机地址".into());
            }
            ConnectionType::Default
                if form.redis_mode == RedisDeployMode::Cluster
                    && cluster_nodes.is_empty()
                    && host.is_empty() =>
            {
                return Err("请填写 Redis Cluster 节点地址".into());
            }
            _ => {}
        }

        let name = if !raw_name.is_empty() {
            raw_name
        } else if form.redis_mode == RedisDeployMode::Cluster {
            format!("Redis Cluster · {}", cluster_nodes.split(',').next().unwrap_or(&host).trim())
        } else if form.connection_type == ConnectionType::UrlOnly {
            "Redis (URL)".into()
        } else {
            format!("Redis · {host}:{port}")
        };

        let aio_ssh_host_id = if form.ssh_mode == SshTunnelMode::AioHost {
            form.selected_aio_host_id
        } else {
            None
        };

        let source = RedisSource {
            id,
            name,
            mode: form.redis_mode,
            connection_type: form.connection_type,
            host,
            port,
            cluster_nodes,
            socket_path,
            url,
            username,
            db,
            tls: form.redis_tls,
            read_only: form.read_only,
            save_password: form.save_password,
            tags,
            aio_ssh_host_id,
        };
        let password = (!password_raw.is_empty()).then_some(password_raw);
        Ok(BuiltRedisForm { source, password })
    }

    fn build_source_from_form(
        &self,
        form: &ConnectionFormState,
        cx: &App,
    ) -> Result<BuiltConnectionForm, String> {
        let preset = form.preset;
        let id = form
            .editing_id
            .clone()
            .unwrap_or_else(|| Uuid::new_v4().to_string());
        let raw_name = self.f_name.read(cx).value().trim().to_owned();
        let host = self.f_host.read(cx).value().trim().to_owned();
        let port_raw = self.f_port.read(cx).value().trim().to_owned();
        let database = self.f_database.read(cx).value().trim().to_owned();
        let user = self.f_user.read(cx).value().trim().to_owned();
        let password_raw = self.f_password.read(cx).value().to_string();
        let file_raw = self.f_file.read(cx).value().trim().to_owned();
        let url_raw = self.f_url.read(cx).value().trim().to_owned();
        let socket_raw = self.f_socket.read(cx).value().trim().to_owned();
        let tags = self.collect_form_tags(form, cx);

        let (effective_host, port, file, url_only, url) = if preset.is_file_based() {
            if file_raw.is_empty() {
                return Err("请填写 SQLite 数据库文件路径".into());
            }
            let path = expand_tilde(&file_raw);
            if !path.exists() {
                if let Some(parent) = path.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                std::fs::File::create(&path)
                    .map_err(|e| format!("无法创建 SQLite 文件 {}: {e}", path.display()))?;
            }
            (String::new(), None, Some(IpcPath::from(path.as_path())), false, String::new())
        } else {
            match form.connection_type {
                ConnectionType::UrlOnly => {
                    if url_raw.is_empty() {
                        return Err("请填写数据库连接 URL".into());
                    }
                    (String::new(), None, None, true, url_raw)
                }
                ConnectionType::UnixSocket => {
                    if socket_raw.is_empty() {
                        return Err("请填写 Unix Socket 路径".into());
                    }
                    if preset != DbPreset::Postgres {
                        return Err(format!(
                            "当前 {} 驱动暂不支持 Unix Socket，请切换为「默认」或「仅 URL」",
                            preset.label()
                        ));
                    }
                    let port = if port_raw.is_empty() {
                        preset.default_port()
                    } else {
                        Some(
                            port_raw
                                .parse::<u16>()
                                .map_err(|_| "端口必须是 1-65535 的数字".to_owned())?,
                        )
                    };
                    (socket_raw, port, None, false, String::new())
                }
                ConnectionType::Default => {
                    if host.is_empty() {
                        return Err("请填写数据库主机地址".into());
                    }
                    let port = if port_raw.is_empty() {
                        preset.default_port()
                    } else {
                        Some(
                            port_raw
                                .parse::<u16>()
                                .map_err(|_| "端口必须是 1-65535 的数字".to_owned())?,
                        )
                    };
                    (host, port, None, false, String::new())
                }
            }
        };

        let name = if raw_name.is_empty() {
            if preset.is_file_based() {
                file.as_ref()
                    .and_then(|p| {
                        p.to_path_buf()
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                    })
                    .unwrap_or_else(|| "SQLite".into())
            } else if url_only {
                format!("{} (URL)", preset.label())
            } else if !database.is_empty() {
                format!("{database} ({effective_host})")
            } else {
                format!("{} · {effective_host}", preset.label())
            }
        } else {
            raw_name
        };

        let (ssh, ssh_secret, linked_aio_host) = match form.ssh_mode {
            SshTunnelMode::Disabled => (None, None, None),
            SshTunnelMode::AioHost => {
                let Some(host_id) = form.selected_aio_host_id else {
                    return Err("请选择一个 AIO SSH 主机作为跳板机".into());
                };
                let Some(aio_host) = self.aio_hosts.iter().find(|h| h.id == host_id) else {
                    return Err("选中的 AIO SSH 主机不存在，请重新选择".into());
                };
                let mapped = map_aio_host_to_ssh(aio_host);
                (Some(mapped.ssh), mapped.secret, Some(host_id))
            }
            SshTunnelMode::Custom => {
                let ssh_host = self.f_ssh_host.read(cx).value().trim().to_owned();
                if ssh_host.is_empty() {
                    return Err("请填写 SSH 跳板机地址".into());
                }
                let ssh_port_raw = self.f_ssh_port.read(cx).value().trim().to_owned();
                let ssh_port = if ssh_port_raw.is_empty() {
                    Some(22)
                } else {
                    Some(
                        ssh_port_raw
                            .parse::<u16>()
                            .map_err(|_| "SSH 端口必须是有效数字".to_owned())?,
                    )
                };
                let ssh_user = self.f_ssh_user.read(cx).value().trim().to_owned();
                let ssh_key = self.f_ssh_key.read(cx).value().trim().to_owned();
                let secret_val = self.f_ssh_secret.read(cx).value().to_string();
                let secret = (!secret_val.is_empty()).then_some(secret_val);
                (
                    Some(DbSsh {
                        enabled: true,
                        config: String::new(),
                        host: ssh_host,
                        port: ssh_port,
                        user: ssh_user,
                        auth: form.ssh_auth,
                        key_file: ssh_key,
                        save_secret: form.ssh_save_secret,
                    }),
                    secret,
                    None,
                )
            }
        };

        let mut source = form
            .editing_id
            .as_deref()
            .and_then(|eid| self.source_by_id(eid))
            .cloned()
            .unwrap_or_default();
        source.id = id;
        source.name = name;
        source.driver = preset.driver();
        source.vendor = preset.vendor().to_owned();
        source.host = effective_host;
        source.port = port;
        source.database = database;
        source.user = user;
        source.file = file;
        source.url_only = url_only;
        source.url = url;
        source.save_password = form.save_password;
        source.read_only = form.read_only;
        source.color = if Self::is_prod_tagged(&tags) {
            Some(DbColor::Red)
        } else {
            None
        };
        source.ssh = ssh;

        let password = (!password_raw.is_empty()).then_some(password_raw);
        Ok(BuiltConnectionForm {
            source,
            password,
            ssh_secret,
            linked_aio_host,
            tags,
        })
    }

    pub fn test_connection_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(SqlOverlay::ConnectionForm(form)) = self.overlay.clone() else {
            return;
        };

        if form.preset.is_redis() {
            let built = match self.build_redis_from_form(&form, cx) {
                Ok(v) => v,
                Err(err) => {
                    if let Some(SqlOverlay::ConnectionForm(f)) = &mut self.overlay {
                        f.test_feedback = Some(Err(err));
                    }
                    cx.notify();
                    return;
                }
            };
            if let Some(SqlOverlay::ConnectionForm(f)) = &mut self.overlay {
                f.testing = true;
                f.test_feedback = None;
            }
            cx.notify();
            let kernel = Arc::clone(&self.kernel);
            let runtime = self.runtime.clone();
            let forget_pw = form.forget_password;
            let editing_id = form.editing_id.clone();
            cx.spawn_in(window, async move |this, cx| {
                let res = runtime
                    .spawn(async move {
                        let pw = match built.password {
                            Some(p) => Some(p),
                            None if !forget_pw => editing_id
                                .as_deref()
                                .and_then(|id| kernel.secrets().load(id).ok().flatten())
                                .map(|z| z.to_string()),
                            None => None,
                        };
                        kernel.redis().test(&built.source, pw.as_deref()).await
                    })
                    .await;
                let feedback = match res {
                    Ok(Ok(ver)) => Ok(format!("连接成功 · {ver}")),
                    Ok(Err(err)) => Err(err.to_string()),
                    Err(err) => Err(format!("连接测试异常: {err}")),
                };
                let _ = this.update(cx, |view, cx| {
                    if let Some(SqlOverlay::ConnectionForm(f)) = &mut view.overlay {
                        f.testing = false;
                        f.test_feedback = Some(feedback);
                    }
                    cx.notify();
                });
            })
            .detach();
            return;
        }

        let built = match self.build_source_from_form(&form, cx) {
            Ok(v) => v,
            Err(err) => {
                if let Some(SqlOverlay::ConnectionForm(f)) = &mut self.overlay {
                    f.test_feedback = Some(Err(err));
                }
                cx.notify();
                return;
            }
        };
        if let Some(SqlOverlay::ConnectionForm(f)) = &mut self.overlay {
            f.testing = true;
            f.test_feedback = None;
        }
        cx.notify();

        let BuiltConnectionForm {
            source,
            password,
            ssh_secret,
            ..
        } = built;
        let forget_pw = form.forget_password;
        let editing_id = form.editing_id.clone();
        let kernel = Arc::clone(&self.kernel);
        let runtime = self.runtime.clone();
        cx.spawn_in(window, async move |this, cx| {
            let res = runtime
                .spawn(async move {
                    // Reuse saved password seamlessly when testing an edited connection without re-typing password.
                    let resolved_pw = match password {
                        Some(p) => Some(p),
                        None if !forget_pw => editing_id
                            .as_deref()
                            .and_then(|id| kernel.secrets().load(id).ok().flatten())
                            .map(|z| z.to_string()),
                        None => None,
                    };
                    kernel.manager().test(&source, resolved_pw, ssh_secret).await
                })
                .await;
            let feedback = match res {
                Ok(Ok(ver)) => Ok(format!("连接成功 · {ver}")),
                Ok(Err(err)) => Err(err.message),
                Err(err) => Err(format!("连接测试异常: {err}")),
            };
            let _ = this.update(cx, |view, cx| {
                if let Some(SqlOverlay::ConnectionForm(f)) = &mut view.overlay {
                    f.testing = false;
                    f.test_feedback = Some(feedback);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn save_connection_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(SqlOverlay::ConnectionForm(form)) = self.overlay.clone() else {
            return;
        };

        // Redis save branch
        if form.preset.is_redis() {
            let BuiltRedisForm { source, password } =
                match self.build_redis_from_form(&form, cx) {
                    Ok(v) => v,
                    Err(err) => {
                        if let Some(SqlOverlay::ConnectionForm(f)) = &mut self.overlay {
                            f.test_feedback = Some(Err(err));
                        }
                        cx.notify();
                        return;
                    }
                };
            let source_id = source.id.clone();
            let source_name = source.name.clone();
            let save_pw = form.save_password;
            let forget_pw = form.forget_password;
            let kernel = Arc::clone(&self.kernel);
            let runtime = self.runtime.clone();

            cx.spawn_in(window, async move |this, cx| {
                let sid = source_id.clone();
                let pw_res = runtime
                    .spawn_blocking(move || -> anyhow::Result<Option<bool>> {
                        if forget_pw {
                            kernel.secrets().forget(&sid)?;
                            Ok(Some(false))
                        } else if let Some(pw) = password {
                            if save_pw {
                                kernel.secrets().save(&sid, &pw)?;
                                Ok(Some(true))
                            } else {
                                Ok(None)
                            }
                        } else {
                            Ok(None)
                        }
                    })
                    .await;

                let _ = this.update_in(cx, |view, window, cx| match pw_res {
                    Ok(Ok(saved_flag)) => {
                        if let Some(flag) = saved_flag {
                            if flag {
                                view.store.saved_password_ids.insert(source_id.clone());
                            } else {
                                view.store.saved_password_ids.remove(&source_id);
                            }
                        }
                        if let Some(slot) = view
                            .store
                            .redis_sources
                            .iter_mut()
                            .find(|s| s.id == source_id)
                        {
                            *slot = source;
                        } else {
                            view.store.redis_sources.push(source);
                        }
                        view.overlay = None;
                        view.persist_state(cx);
                        view.set_transient_notice(format!("已保存 Redis 数据源 {source_name}"), 3, cx);
                        view.open_redis_tab(source_id, window, cx);
                        cx.notify();
                    }
                    Ok(Err(err)) => {
                        if let Some(SqlOverlay::ConnectionForm(f)) = &mut view.overlay {
                            f.test_feedback = Some(Err(format!("保存密码失败: {err}")));
                        }
                        cx.notify();
                    }
                    Err(err) => {
                        if let Some(SqlOverlay::ConnectionForm(f)) = &mut view.overlay {
                            f.test_feedback = Some(Err(format!("保存异常: {err}")));
                        }
                        cx.notify();
                    }
                });
            })
            .detach();
            return;
        }

        // SQL save branch
        let BuiltConnectionForm {
            source,
            password,
            ssh_secret,
            linked_aio_host,
            tags,
        } = match self.build_source_from_form(&form, cx) {
            Ok(v) => v,
            Err(err) => {
                if let Some(SqlOverlay::ConnectionForm(f)) = &mut self.overlay {
                    f.test_feedback = Some(Err(err));
                }
                cx.notify();
                return;
            }
        };

        let mut next_sources = self.sources.clone();
        if let Some(slot) = next_sources.iter_mut().find(|s| s.id == source.id) {
            *slot = source.clone();
        } else {
            next_sources.push(source.clone());
        }

        let source_id = source.id.clone();
        let source_name = source.name.clone();
        let save_pw = form.save_password;
        let forget_pw = form.forget_password;
        let save_ssh = form.ssh_save_secret && linked_aio_host.is_none();
        let is_editing = form.editing_id.is_some();
        let kernel = Arc::clone(&self.kernel);
        let runtime = self.runtime.clone();

        cx.spawn_in(window, async move |this, cx| {
            let sources_to_save = next_sources.clone();
            let sid = source_id.clone();
            let res = runtime
                .spawn(async move {
                    kernel.manager().save_sources(sources_to_save).await?;
                    let mut saved_flag: Option<bool> = None;
                    if forget_pw {
                        let _ = kernel.secrets().forget(&sid);
                        kernel.manager().set_password(&sid, None, false).await?;
                        saved_flag = Some(false);
                    } else if let Some(pw) = password {
                        if save_pw {
                            let k_sec = Arc::clone(&kernel);
                            let sid_sec = sid.clone();
                            let pw_sec = pw.clone();
                            tokio::task::spawn_blocking(move || {
                                k_sec.secrets().save(&sid_sec, &pw_sec)
                            })
                            .await
                            .ok()
                            .and_then(Result::ok);
                            saved_flag = Some(true);
                        }
                        kernel.manager().set_password(&sid, Some(pw), false).await?;
                    } else {
                        // Editing name/tags without re-entering password: keep & re-hydrate saved password!
                        let k_sec = Arc::clone(&kernel);
                        let sid_sec = sid.clone();
                        if let Ok(Ok(Some(existing))) =
                            tokio::task::spawn_blocking(move || k_sec.secrets().load(&sid_sec)).await
                        {
                            kernel
                                .manager()
                                .set_password(&sid, Some(existing.to_string()), false)
                                .await?;
                        }
                    }
                    if let Some(sec) = ssh_secret {
                        kernel
                            .manager()
                            .set_ssh_secret(&sid, Some(sec), save_ssh)
                            .await?;
                    }
                    Ok::<Option<bool>, aio_db::ide_core::IdeError>(saved_flag)
                })
                .await;

            let _ = this.update_in(cx, |view, window, cx| match res {
                Ok(Ok(saved_flag)) => {
                    view.sources = next_sources;
                    if let Some(flag) = saved_flag {
                        if flag {
                            view.store.saved_password_ids.insert(source_id.clone());
                        } else {
                            view.store.saved_password_ids.remove(&source_id);
                        }
                    }
                    if tags.is_empty() {
                        view.store.tags_by_source.remove(&source_id);
                    } else {
                        view.store.tags_by_source.insert(source_id.clone(), tags);
                    }
                    if let Some(host_id) = linked_aio_host {
                        view.store.ssh_host_links.insert(source_id.clone(), host_id);
                    } else {
                        view.store.ssh_host_links.remove(&source_id);
                    }
                    view.source_errors.remove(&source_id);
                    view.overlay = None;
                    view.persist_state(cx);
                    view.set_transient_notice(format!("已保存数据源 {source_name}"), 3, cx);
                    if !is_editing || view.expanded_sources.contains(&source_id) {
                        view.expand_and_introspect_source(source_id.clone(), true, window, cx);
                    }
                    if view.tabs.is_empty() {
                        view.open_new_console(Some(source_id), None, String::new(), window, cx);
                    }
                    cx.notify();
                }
                Ok(Err(err)) => {
                    if let Some(SqlOverlay::ConnectionForm(f)) = &mut view.overlay {
                        f.test_feedback = Some(Err(format!("保存失败: {}", err.message)));
                    }
                    cx.notify();
                }
                Err(err) => {
                    if let Some(SqlOverlay::ConnectionForm(f)) = &mut view.overlay {
                        f.test_feedback = Some(Err(format!("保存任务异常: {err}")));
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn confirm_delete_source(
        &mut self,
        source_id: String,
        is_redis: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if is_redis {
            self.store.redis_sources.retain(|s| s.id != source_id);
            self.store.saved_password_ids.remove(&source_id);
            self.connected_sources.remove(&source_id);
            self.source_errors.remove(&source_id);
            let _ = self.kernel.secrets().forget(&source_id);
            let tab_id = format!("redis:{source_id}");
            self.close_tab(&tab_id, cx);
            self.overlay = None;
            self.persist_state(cx);
            self.set_transient_notice("已删除 Redis 数据源", 3, cx);
            cx.notify();
            return;
        }

        let next_sources: Vec<DataSource> = self
            .sources
            .iter()
            .filter(|s| s.id != source_id)
            .cloned()
            .collect();
        let kernel = Arc::clone(&self.kernel);
        let runtime = self.runtime.clone();
        let sid = source_id.clone();

        cx.spawn_in(window, async move |this, cx| {
            let to_save = next_sources.clone();
            let _ = runtime
                .spawn(async move {
                    let _ = kernel.secrets().forget(&sid);
                    kernel.manager().save_sources(to_save).await
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.sources = next_sources;
                view.store.ssh_host_links.remove(&source_id);
                view.store.tags_by_source.remove(&source_id);
                view.store.saved_password_ids.remove(&source_id);
                view.expanded_sources.remove(&source_id);
                view.connected_sources.remove(&source_id);
                view.databases_by_source.remove(&source_id);
                view.source_errors.remove(&source_id);
                view.overlay = None;
                view.persist_state(cx);
                view.set_transient_notice("已删除数据源", 3, cx);
                cx.notify();
            });
        })
        .detach();
    }

    // -------------------------------------------------------------------------
    // Schema Tree Introspection (Lazy Expand: Source -> Database -> Schema -> Table -> Columns)
    // -------------------------------------------------------------------------

    pub fn toggle_source_node(
        &mut self,
        source_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.expanded_sources.contains(&source_id) {
            self.expanded_sources.remove(&source_id);
            cx.notify();
            return;
        }
        self.expand_and_introspect_source(source_id, false, window, cx);
    }

    pub fn expand_and_introspect_source(
        &mut self,
        source_id: String,
        force_refresh: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.expanded_sources.insert(source_id.clone());
        if !force_refresh && self.databases_by_source.contains_key(&source_id) {
            cx.notify();
            return;
        }
        let load_key = format!("src:{source_id}");
        if !self.loading_nodes.insert(load_key.clone()) {
            return;
        }
        self.source_errors.remove(&source_id);
        cx.notify();

        let Some(src) = self.source_by_id(&source_id).cloned() else {
            return;
        };
        let has_db_level = DbKernel::has_database_level(src.driver);
        let configured_db = src.database.clone();
        let kernel = Arc::clone(&self.kernel);
        let runtime = self.runtime.clone();
        let ssh_secret = self.resolve_aio_ssh_secret(&source_id);
        let sid = source_id.clone();

        cx.spawn_in(window, async move |this, cx| {
            let res = runtime
                .spawn(async move {
                    Self::sync_linked_ssh_secret(&kernel, &sid, ssh_secret).await;
                    if has_db_level {
                        // 3-level engines (PostgreSQL / SQL Server / Snowflake):
                        // databases() -> schemas() -> tables().
                        let dbs = kernel.manager().databases(&sid).await?;
                        let current_db = dbs.current.clone();
                        let target = DbKernel::target_id(
                            &sid,
                            (!current_db.is_empty()).then_some(current_db.as_str()),
                        );
                        let schemas = kernel.manager().schemas(&target).await.unwrap_or_default();
                        let first_tables = if schemas.len() == 1 {
                            let s = schemas[0].clone();
                            let tables = kernel
                                .manager()
                                .tables(&target, &s)
                                .await
                                .unwrap_or_default();
                            Some((current_db.clone(), s, tables))
                        } else {
                            None
                        };
                        Ok::<_, aio_db::ide_core::IdeError>((dbs, Some((current_db, schemas)), first_tables))
                    } else {
                        // 2-level engines (MySQL / TiDB / ClickHouse / SQLite / Oracle):
                        // schemas() directly returns the visible databases/schemas.
                        let names = kernel.manager().schemas(&sid).await?;
                        let current = if !configured_db.is_empty()
                            && names.iter().any(|n| n == &configured_db)
                        {
                            configured_db
                        } else {
                            names.first().cloned().unwrap_or_default()
                        };
                        let dbs = Databases {
                            current: current.clone(),
                            names: names.clone(),
                        };
                        // Eagerly load tables for the active/only database so 1 click reveals tables.
                        let auto_tables = if !current.is_empty()
                            && (names.len() == 1 || !src.database.is_empty())
                        {
                            let tables = kernel
                                .manager()
                                .tables(&sid, &current)
                                .await
                                .unwrap_or_default();
                            Some((current.clone(), current.clone(), tables))
                        } else {
                            None
                        };
                        let pre_schema = auto_tables
                            .as_ref()
                            .map(|(db, sc, _)| (db.clone(), vec![sc.clone()]));
                        Ok((dbs, pre_schema, auto_tables))
                    }
                })
                .await;

            let _ = this.update(cx, |view, cx| {
                view.loading_nodes.remove(&load_key);
                match res {
                    Ok(Ok((dbs, initial_schemas, first_tables))) => {
                        view.connected_sources.insert(source_id.clone());
                        view.databases_by_source.insert(source_id.clone(), dbs);
                        if let Some((db, schemas)) = initial_schemas
                            && (!db.is_empty() || !schemas.is_empty())
                        {
                            view.expanded_databases
                                .insert((source_id.clone(), db.clone()));
                            view.schemas_by_db
                                .insert((source_id.clone(), db), schemas);
                        }
                        if let Some((db, schema, tables)) = first_tables {
                            view.expanded_schemas.insert((
                                source_id.clone(),
                                db.clone(),
                                schema.clone(),
                            ));
                            view.tables_by_schema
                                .insert((source_id.clone(), db, schema), tables);
                        }
                    }
                    Ok(Err(err)) => {
                        view.source_errors.insert(source_id.clone(), err.message.clone());
                        view.set_notice(format!("连接失败: {}", err.message), true);
                    }
                    Err(err) => {
                        view.source_errors
                            .insert(source_id.clone(), err.to_string());
                        view.set_notice(format!("元数据拉取异常: {err}"), true);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn toggle_database_node(
        &mut self,
        source_id: String,
        database: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = (source_id.clone(), database.clone());
        if self.expanded_databases.contains(&key) {
            self.expanded_databases.remove(&key);
            cx.notify();
            return;
        }
        self.expanded_databases.insert(key.clone());
        if self.schemas_by_db.contains_key(&key) {
            cx.notify();
            return;
        }
        let load_key = format!("db:{source_id}:{database}");
        if !self.loading_nodes.insert(load_key.clone()) {
            return;
        }
        cx.notify();

        let has_db_level = self
            .source_by_id(&source_id)
            .is_some_and(|s| DbKernel::has_database_level(s.driver));
        let kernel = Arc::clone(&self.kernel);
        let runtime = self.runtime.clone();
        let target = if has_db_level {
            DbKernel::target_id(&source_id, (!database.is_empty()).then_some(database.as_str()))
        } else {
            source_id.clone()
        };
        let ssh_secret = self.resolve_aio_ssh_secret(&source_id);
        let sid = source_id.clone();
        let db_for_task = database.clone();

        cx.spawn_in(window, async move |this, cx| {
            let res = runtime
                .spawn(async move {
                    Self::sync_linked_ssh_secret(&kernel, &sid, ssh_secret).await;
                    if has_db_level {
                        let schemas = kernel.manager().schemas(&target).await?;
                        let auto_tables = if schemas.len() == 1 {
                            let s = schemas[0].clone();
                            let tables = kernel
                                .manager()
                                .tables(&target, &s)
                                .await
                                .unwrap_or_default();
                            Some((s, tables))
                        } else {
                            None
                        };
                        Ok::<_, aio_db::ide_core::IdeError>((schemas, auto_tables))
                    } else {
                        // 2-level engine (MySQL / TiDB / ClickHouse / SQLite / Oracle):
                        // `database` IS the schema name — load its tables directly.
                        let tables = kernel.manager().tables(&target, &db_for_task).await?;
                        Ok((vec![db_for_task.clone()], Some((db_for_task, tables))))
                    }
                })
                .await;

            let _ = this.update(cx, |view, cx| {
                view.loading_nodes.remove(&load_key);
                match res {
                    Ok(Ok((schemas, auto_tables))) => {
                        view.schemas_by_db.insert(key.clone(), schemas);
                        if let Some((schema, tables)) = auto_tables {
                            view.expanded_schemas.insert((
                                source_id.clone(),
                                database.clone(),
                                schema.clone(),
                            ));
                            view.tables_by_schema
                                .insert((source_id, database, schema), tables);
                        }
                    }
                    Ok(Err(err)) => {
                        view.set_notice(format!("读取 Schema 失败: {}", err.message), true);
                    }
                    Err(err) => {
                        view.set_notice(format!("读取 Schema 异常: {err}"), true);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn toggle_schema_node(
        &mut self,
        source_id: String,
        database: String,
        schema: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = (source_id.clone(), database.clone(), schema.clone());
        if self.expanded_schemas.contains(&key) {
            self.expanded_schemas.remove(&key);
            cx.notify();
            return;
        }
        self.expanded_schemas.insert(key.clone());
        if self.tables_by_schema.contains_key(&key) {
            cx.notify();
            return;
        }
        let load_key = format!("schema:{source_id}:{database}:{schema}");
        if !self.loading_nodes.insert(load_key.clone()) {
            return;
        }
        cx.notify();

        let kernel = Arc::clone(&self.kernel);
        let runtime = self.runtime.clone();
        let target = DbKernel::target_id(&source_id, (!database.is_empty()).then_some(database.as_str()));
        let sc = schema.clone();

        cx.spawn_in(window, async move |this, cx| {
            let res = runtime
                .spawn(async move { kernel.manager().tables(&target, &sc).await })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.loading_nodes.remove(&load_key);
                match res {
                    Ok(Ok(tables)) => {
                        view.tables_by_schema.insert(key, tables);
                    }
                    Ok(Err(err)) => {
                        view.set_notice(format!("读取表列表失败: {}", err.message), true);
                    }
                    Err(err) => {
                        view.set_notice(format!("读取表列表异常: {err}"), true);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn toggle_table_node(
        &mut self,
        source_id: String,
        database: String,
        schema: String,
        table: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = (
            source_id.clone(),
            database.clone(),
            schema.clone(),
            table.clone(),
        );
        if self.expanded_tables.contains(&key) {
            self.expanded_tables.remove(&key);
            cx.notify();
            return;
        }
        self.expanded_tables.insert(key.clone());
        if self.details_by_table.contains_key(&key) {
            cx.notify();
            return;
        }
        let load_key = format!("table:{source_id}:{database}:{schema}:{table}");
        if !self.loading_nodes.insert(load_key.clone()) {
            return;
        }
        cx.notify();

        let kernel = Arc::clone(&self.kernel);
        let runtime = self.runtime.clone();
        let target = DbKernel::target_id(&source_id, (!database.is_empty()).then_some(database.as_str()));
        let sc = schema.clone();
        let tb = table.clone();

        cx.spawn_in(window, async move |this, cx| {
            let res = runtime
                .spawn(async move { kernel.manager().table_details(&target, &sc, &tb).await })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.loading_nodes.remove(&load_key);
                match res {
                    Ok(Ok(details)) => {
                        view.details_by_table.insert(key, details);
                    }
                    Ok(Err(err)) => {
                        view.set_notice(format!("读取表结构失败: {}", err.message), true);
                    }
                    Err(err) => {
                        view.set_notice(format!("读取表结构异常: {err}"), true);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    // -------------------------------------------------------------------------
    // SQL Execution, Production Safety Guard, EXPLAIN, History, Transactions
    // -------------------------------------------------------------------------

    pub fn run_active_console(
        &mut self,
        run_all: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.active_tab() else {
            return;
        };
        let tab_id = tab.id.clone();
        let Some(source_id) = tab.source_id.clone() else {
            self.set_notice("请先选择要执行的数据源", true);
            cx.notify();
            return;
        };
        let Some(source) = self.source_by_id(&source_id).cloned() else {
            self.set_notice("当前绑定的数据源不存在", true);
            cx.notify();
            return;
        };
        let database = tab.database.clone();
        let target_id = DbKernel::target_id(&source_id, database.as_deref());

        let (full_text, cursor_byte, selected_text) = match &tab.kind {
            SqlTabKind::Console { editor, .. } => {
                let editor = editor.clone();
                editor.update(cx, |st, cx| {
                    let full = st.value().to_string();
                    let cursor = st.cursor();
                    let sel = st.selected_text_range(false, window, cx).and_then(|r| {
                        let s = r.range.start.min(full.len());
                        let e = r.range.end.min(full.len());
                        (e > s).then(|| full[s..e].to_owned())
                    });
                    (full, cursor, sel)
                })
            }
            _ => return,
        };

        let statements: Vec<String> = if let Some(sel) = selected_text
            && !sel.trim().is_empty()
        {
            DbKernel::split_statements(&sel, source.driver)
                .into_iter()
                .map(|s| s.text)
                .collect()
        } else if run_all {
            DbKernel::split_statements(&full_text, source.driver)
                .into_iter()
                .map(|s| s.text)
                .collect()
        } else {
            DbKernel::statement_at_cursor(&full_text, cursor_byte, source.driver)
                .map(|s| vec![s.text])
                .unwrap_or_default()
        };

        if statements.is_empty() {
            self.set_transient_notice("没有可执行的 SQL 语句", 3, cx);
            cx.notify();
            return;
        }

        // Production / Read-Only Safety Guard
        let max_risk = statements
            .iter()
            .map(|s| classify_sql_risk(s))
            .max_by_key(|r| match r {
                SqlRisk::Safe => 0,
                SqlRisk::WriteWithCondition => 1,
                SqlRisk::WriteWithoutWhere => 2,
                SqlRisk::DestructiveDdl => 3,
            })
            .unwrap_or(SqlRisk::Safe);

        if source.read_only && max_risk.is_mutating() {
            self.set_notice(
                format!("数据源「{}」已开启只读保护，已阻止写操作", source.name),
                true,
            );
            cx.notify();
            return;
        }

        let source_tags = self.tags_for_sql_source(&source.id);
        let is_prod_tagged =
            Self::is_prod_tagged(&source_tags) || matches!(source.color, Some(DbColor::Red | DbColor::Orange));
        let needs_confirm = match max_risk {
            SqlRisk::Safe => false,
            SqlRisk::WriteWithoutWhere | SqlRisk::DestructiveDdl => true,
            SqlRisk::WriteWithCondition => self.store.confirm_prod_writes && is_prod_tagged,
        };
        if needs_confirm {
            self.overlay = Some(SqlOverlay::ConfirmDangerousSql {
                tab_id,
                target_id,
                source_name: source.name,
                risk: max_risk,
                statements,
            });
            cx.notify();
            return;
        }

        self.execute_statements_now(tab_id, target_id, statements, window, cx);
    }

    pub fn execute_statements_now(
        &mut self,
        tab_id: String,
        target_id: String,
        statements: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let cancel = CancellationToken::new();
        if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id) {
            if let Some(prev) = &tab.cancel {
                prev.cancel();
            }
            tab.running = true;
            tab.cancel = Some(cancel.clone());
            if let SqlTabKind::Console {
                last_error,
                last_message,
                ..
            } = &mut tab.kind
            {
                *last_error = None;
                *last_message = Some(format!("正在执行 {} 条语句...", statements.len()));
            }
        }
        cx.notify();

        let source_id = aio_db::ide_db::split_target(&target_id).0.to_owned();
        let ssh_secret = self.resolve_aio_ssh_secret(&source_id);
        let kernel = Arc::clone(&self.kernel);
        let runtime = self.runtime.clone();
        let max_rows = self.store.page_size.max(50);

        cx.spawn_in(window, async move |this, cx| {
            let res = runtime
                .spawn(async move {
                    Self::sync_linked_ssh_secret(&kernel, &source_id, ssh_secret).await;
                    let mut last_res: Option<QueryResult> = None;
                    let mut summaries = Vec::new();
                    for stmt in &statements {
                        let r = kernel
                            .manager()
                            .execute(&target_id, stmt, max_rows, &cancel)
                            .await?;
                        if let Some(aff) = r.affected {
                            summaries.push(format!(
                                "影响 {} 行 ({:.1} ms)",
                                aff as i64, r.elapsed_ms
                            ));
                        } else {
                            summaries.push(format!(
                                "返回 {} 行{} ({:.1} ms)",
                                r.rows.len(),
                                if r.has_more { "+" } else { "" },
                                r.elapsed_ms
                            ));
                        }
                        last_res = Some(r);
                    }
                    Ok::<_, aio_db::ide_core::IdeError>((last_res, summaries.join(" · ")))
                })
                .await;

            let _ = this.update(cx, |view, cx| {
                let Some(tab) = view.tabs.iter_mut().find(|t| t.id == tab_id) else {
                    return;
                };
                tab.running = false;
                tab.cancel = None;
                let sid_done = tab.source_id.clone();
                if let SqlTabKind::Console {
                    table,
                    last_result,
                    last_message,
                    last_error,
                    bottom_tab,
                    selected_cell,
                    ..
                } = &mut tab.kind
                {
                    match res {
                        Ok(Ok((maybe_res, summary))) => {
                            if let Some(sid) = sid_done {
                                view.connected_sources.insert(sid);
                            }
                            *last_error = None;
                            *last_message = Some(summary);
                            *selected_cell = None;
                            if let Some(qr) = maybe_res {
                                let has_cols = !qr.columns.is_empty();
                                let delegate = SqlResultTableDelegate::from_result(&qr, 0, None);
                                table.update(cx, |st, cx| {
                                    *st.delegate_mut() = delegate;
                                    st.refresh(cx);
                                });
                                *last_result = Some(qr);
                                *bottom_tab = if has_cols {
                                    BottomPaneTab::Result
                                } else {
                                    BottomPaneTab::Message
                                };
                            }
                        }
                        Ok(Err(err)) => {
                            *last_error = Some(err.message);
                            *bottom_tab = BottomPaneTab::Message;
                        }
                        Err(err) => {
                            *last_error = Some(format!("执行任务异常: {err}"));
                            *bottom_tab = BottomPaneTab::Message;
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn cancel_active_query(&mut self, cx: &mut Context<Self>) {
        if let Some(tab) = self.active_tab_mut()
            && let Some(cancel) = &tab.cancel
        {
            cancel.cancel();
            self.set_transient_notice("已发送取消查询请求", 3, cx);
            cx.notify();
        }
    }

    pub fn explain_active_console(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.active_tab() else {
            return;
        };
        let tab_id = tab.id.clone();
        let Some(source_id) = tab.source_id.clone() else {
            self.set_notice("请先选择数据源", true);
            cx.notify();
            return;
        };
        let Some(source) = self.source_by_id(&source_id).cloned() else {
            return;
        };
        let target_id = DbKernel::target_id(&source_id, tab.database.as_deref());
        let (full_text, cursor_byte) = match &tab.kind {
            SqlTabKind::Console { editor, .. } => {
                let st = editor.read(cx);
                (st.value().to_string(), st.cursor())
            }
            _ => return,
        };
        let Some(stmt) = DbKernel::statement_at_cursor(&full_text, cursor_byte, source.driver)
        else {
            self.set_transient_notice("未找到可分析执行计划的 SQL 语句", 3, cx);
            cx.notify();
            return;
        };

        let cancel = CancellationToken::new();
        let ssh_secret = self.resolve_aio_ssh_secret(&source_id);
        let kernel = Arc::clone(&self.kernel);
        let runtime = self.runtime.clone();

        cx.spawn_in(window, async move |this, cx| {
            let res = runtime
                .spawn(async move {
                    Self::sync_linked_ssh_secret(&kernel, &source_id, ssh_secret).await;
                    kernel
                        .manager()
                        .explain(&target_id, &stmt.text, &cancel, None)
                        .await
                })
                .await;

            let _ = this.update(cx, |view, cx| {
                if let Some(tab) = view.tabs.iter_mut().find(|t| t.id == tab_id)
                    && let SqlTabKind::Console {
                        last_plan,
                        last_error,
                        bottom_tab,
                        ..
                    } = &mut tab.kind
                {
                    match res {
                        Ok(Ok(nodes)) => {
                            *last_plan = nodes;
                            *last_error = None;
                            *bottom_tab = BottomPaneTab::Plan;
                        }
                        Ok(Err(err)) => {
                            *last_error = Some(format!("EXPLAIN 失败: {}", err.message));
                            *bottom_tab = BottomPaneTab::Message;
                        }
                        Err(err) => {
                            *last_error = Some(format!("EXPLAIN 异常: {err}"));
                            *bottom_tab = BottomPaneTab::Message;
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn open_history_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(source_id) = self
            .active_tab()
            .and_then(|t| t.source_id.clone())
            .or_else(|| self.sources.first().map(|s| s.id.clone()))
        else {
            self.set_transient_notice("请先创建一个数据源", 3, cx);
            cx.notify();
            return;
        };
        let source_name = self
            .source_by_id(&source_id)
            .map(|s| s.name.clone())
            .unwrap_or_else(|| source_id.clone());

        let kernel = Arc::clone(&self.kernel);
        let runtime = self.runtime.clone();
        let sid = source_id.clone();

        cx.spawn_in(window, async move |this, cx| {
            let entries = runtime
                .spawn(async move { kernel.manager().history(&sid).await })
                .await
                .ok()
                .and_then(|r| r.ok())
                .unwrap_or_default();
            let _ = this.update(cx, |view, cx| {
                view.overlay = Some(SqlOverlay::History {
                    source_name,
                    entries,
                });
                cx.notify();
            });
        })
        .detach();
    }

    pub fn toggle_manual_transaction(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.active_tab() else {
            return;
        };
        let Some(source_id) = tab.source_id.clone() else {
            return;
        };
        let target = DbKernel::target_id(&source_id, tab.database.as_deref());
        let next_manual = !self.manual_tx_sources.contains(&source_id);
        let kernel = Arc::clone(&self.kernel);
        let runtime = self.runtime.clone();
        let sid = source_id.clone();

        cx.spawn_in(window, async move |this, cx| {
            let res = runtime
                .spawn(async move { kernel.manager().set_manual_commit(&target, next_manual).await })
                .await;
            let _ = this.update(cx, |view, cx| match res {
                Ok(Ok(())) => {
                    if next_manual {
                        view.manual_tx_sources.insert(sid);
                        view.set_transient_notice("已切换为手动事务模式（需手动 Commit / Rollback）", 4, cx);
                    } else {
                        view.manual_tx_sources.remove(&sid);
                        view.set_transient_notice("已切换为自动提交模式", 3, cx);
                    }
                    cx.notify();
                }
                Ok(Err(err)) => {
                    view.set_notice(format!("切换事务模式失败: {}", err.message), true);
                    cx.notify();
                }
                Err(err) => {
                    view.set_notice(format!("切换事务模式异常: {err}"), true);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn finish_transaction(&mut self, commit: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.active_tab() else {
            return;
        };
        let Some(source_id) = tab.source_id.clone() else {
            return;
        };
        let target = DbKernel::target_id(&source_id, tab.database.as_deref());
        let kernel = Arc::clone(&self.kernel);
        let runtime = self.runtime.clone();

        cx.spawn_in(window, async move |this, cx| {
            let res = runtime
                .spawn(async move { kernel.manager().finish_transaction(&target, commit).await })
                .await;
            let _ = this.update(cx, |view, cx| match res {
                Ok(Ok(())) => {
                    view.set_transient_notice(
                        if commit { "事务已提交 (COMMIT)" } else { "事务已回滚 (ROLLBACK)" },
                        3,
                        cx,
                    );
                    cx.notify();
                }
                Ok(Err(err)) => {
                    view.set_notice(format!("事务操作失败: {}", err.message), true);
                    cx.notify();
                }
                Err(err) => {
                    view.set_notice(format!("事务操作异常: {err}"), true);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    // -------------------------------------------------------------------------
    // Table Data Viewer & DDL Tabs
    // -------------------------------------------------------------------------

    pub fn open_table_data_tab(
        &mut self,
        source_id: String,
        database: String,
        schema: String,
        table_name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let tab_id = format!("data:{source_id}:{database}:{schema}:{table_name}");
        if self.tabs.iter().any(|t| t.id == tab_id) {
            self.active_tab_id = Some(tab_id.clone());
            self.reload_table_data_tab(tab_id, window, cx);
            cx.notify();
            return;
        }

        let filter_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("WHERE 过滤条件，例如 status = 1 AND id > 100（回车生效）")
        });
        let tid_enter = tab_id.clone();
        let sub_filter = cx.subscribe_in(
            &filter_input,
            window,
            move |this, _, ev: &InputEvent, window, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    if let Some(tab) = this.tabs.iter_mut().find(|t| t.id == tid_enter)
                        && let SqlTabKind::TableData { offset, .. } = &mut tab.kind
                    {
                        *offset = 0;
                    }
                    this.reload_table_data_tab(tid_enter.clone(), window, cx);
                }
            },
        );

        let tid_sel = tab_id.clone();
        let table = cx.new(|cx| {
            TableState::new(SqlResultTableDelegate::empty(), window, cx)
                .cell_selectable(true)
                .row_selectable(true)
        });
        let sub_table = cx.subscribe(&table, move |this, _, ev: &TableEvent, cx| match ev {
            TableEvent::SelectCell(r, c) => {
                if let Some(tab) = this.tabs.iter_mut().find(|t| t.id == tid_sel)
                    && let SqlTabKind::TableData { selected_cell, .. } = &mut tab.kind
                {
                    *selected_cell = Some((*r, *c));
                    cx.notify();
                }
            }
            TableEvent::SelectRow(r) => {
                if let Some(tab) = this.tabs.iter_mut().find(|t| t.id == tid_sel)
                    && let SqlTabKind::TableData { selected_cell, .. } = &mut tab.kind
                {
                    *selected_cell = Some((*r, 1));
                    cx.notify();
                }
            }
            _ => {}
        });

        let limit = self.store.page_size.max(50) as u64;
        let db_opt = (!database.is_empty()).then_some(database.clone());
        self.tabs.push(SqlTab {
            id: tab_id.clone(),
            title: table_name.clone(),
            source_id: Some(source_id.clone()),
            database: db_opt.clone(),
            running: false,
            cancel: None,
            kind: SqlTabKind::TableData {
                source_id,
                database: db_opt,
                schema,
                table_name,
                filter_input,
                sort: None,
                offset: 0,
                limit,
                table,
                last_result: None,
                details: None,
                last_error: None,
                selected_cell: None,
                _subs: vec![sub_filter, sub_table],
            },
        });
        self.active_tab_id = Some(tab_id.clone());
        self.reload_table_data_tab(tab_id, window, cx);
        cx.notify();
    }

    pub fn reload_table_data_tab(
        &mut self,
        tab_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id) else {
            return;
        };
        let (source_id, database, schema, table_name, filter, sort, offset, limit) = match &tab.kind
        {
            SqlTabKind::TableData {
                source_id,
                database,
                schema,
                table_name,
                filter_input,
                sort,
                offset,
                limit,
                ..
            } => {
                let raw = filter_input.read(cx).value().trim().to_owned();
                let filter = (!raw.is_empty()).then_some(raw);
                (
                    source_id.clone(),
                    database.clone(),
                    schema.clone(),
                    table_name.clone(),
                    filter,
                    sort.clone(),
                    *offset,
                    *limit,
                )
            }
            _ => return,
        };

        let cancel = CancellationToken::new();
        tab.running = true;
        tab.cancel = Some(cancel.clone());
        cx.notify();

        let target_id = DbKernel::target_id(&source_id, database.as_deref());
        let ssh_secret = self.resolve_aio_ssh_secret(&source_id);
        let kernel = Arc::clone(&self.kernel);
        let runtime = self.runtime.clone();
        let weak_self = cx.entity().downgrade();
        let tid_sort = tab_id.clone();

        let sort_keys: Vec<SortKey> = sort
            .into_iter()
            .map(|(column, ascending)| SortKey {
                column,
                descending: !ascending,
            })
            .collect();

        cx.spawn_in(window, async move |this, cx| {
            let res = runtime
                .spawn(async move {
                    Self::sync_linked_ssh_secret(&kernel, &source_id, ssh_secret).await;
                    kernel
                        .manager()
                        .table_page(
                            &target_id,
                            &schema,
                            &table_name,
                            filter.as_deref(),
                            &sort_keys,
                            offset,
                            limit,
                            &cancel,
                        )
                        .await
                })
                .await;

            let _ = this.update(cx, |view, cx| {
                let Some(tab) = view.tabs.iter_mut().find(|t| t.id == tab_id) else {
                    return;
                };
                tab.running = false;
                tab.cancel = None;
                if let SqlTabKind::TableData {
                    table,
                    last_result,
                    details,
                    last_error,
                    selected_cell,
                    ..
                } = &mut tab.kind
                {
                    match res {
                        Ok(Ok(page)) => {
                            *last_error = None;
                            *selected_cell = None;
                            let remote_sort: RemoteSortHandler = Arc::new({
                                let weak = weak_self.clone();
                                let tid = tid_sort.clone();
                                move |col_name, sort_dir, window, cx| {
                                    let weak = weak.clone();
                                    let tid = tid.clone();
                                    window.defer(cx, move |window, cx| {
                                        let _ = weak.update(cx, |v, cx| {
                                            if let Some(t) =
                                                v.tabs.iter_mut().find(|t| t.id == tid)
                                                && let SqlTabKind::TableData { sort, offset, .. } =
                                                    &mut t.kind
                                            {
                                                *offset = 0;
                                                *sort = match sort_dir {
                                                    ColumnSort::Ascending => Some((col_name, true)),
                                                    ColumnSort::Descending => {
                                                        Some((col_name, false))
                                                    }
                                                    ColumnSort::Default => None,
                                                };
                                            }
                                            v.reload_table_data_tab(tid, window, cx);
                                        });
                                    });
                                }
                            });
                            let delegate = SqlResultTableDelegate::from_result(
                                &page.result,
                                page.offset as usize,
                                Some(remote_sort),
                            );
                            table.update(cx, |st, cx| {
                                *st.delegate_mut() = delegate;
                                st.refresh(cx);
                            });
                            *last_result = Some(page.result);
                            *details = Some(Box::new(page.details));
                        }
                        Ok(Err(err)) => {
                            *last_error = Some(err.message);
                        }
                        Err(err) => {
                            *last_error = Some(format!("加载表数据异常: {err}"));
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn page_table_data(
        &mut self,
        tab_id: String,
        next: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id)
            && let SqlTabKind::TableData { offset, limit, .. } = &mut tab.kind
        {
            if next {
                *offset = offset.saturating_add(*limit);
            } else {
                *offset = offset.saturating_sub(*limit);
            }
        }
        self.reload_table_data_tab(tab_id, window, cx);
    }

    pub fn open_table_ddl_tab(
        &mut self,
        source_id: String,
        database: String,
        schema: String,
        table_name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let tab_id = format!("ddl:{source_id}:{database}:{schema}:{table_name}");
        if self.tabs.iter().any(|t| t.id == tab_id) {
            self.active_tab_id = Some(tab_id);
            cx.notify();
            return;
        }

        let target_id = DbKernel::target_id(&source_id, (!database.is_empty()).then_some(database.as_str()));
        let ssh_secret = self.resolve_aio_ssh_secret(&source_id);
        let kernel = Arc::clone(&self.kernel);
        let runtime = self.runtime.clone();
        let sid = source_id.clone();
        let sc = schema.clone();
        let tb = table_name.clone();

        cx.spawn_in(window, async move |this, cx| {
            let res = runtime
                .spawn(async move {
                    Self::sync_linked_ssh_secret(&kernel, &sid, ssh_secret).await;
                    kernel.manager().ddl(&target_id, &sc, &tb).await
                })
                .await;

            let _ = this.update_in(cx, |view, window, cx| match res {
                Ok(Ok(ddl)) => {
                    let factory: InputHighlighterFactory = Rc::new(|_| {
                        Some(Box::new(SqlInputHighlighter::new()) as Box<dyn InputHighlighter>)
                    });
                    let editor = cx.new(|cx| {
                        let mut st = EditorState::new(window, cx)
                            .line_number(true)
                            .searchable(true)
                            .default_value(ddl);
                        st.set_readonly(true, cx);
                        st.set_highlighter_factory(factory, cx);
                        st.set_highlighter("sql", cx);
                        st
                    });
                    view.tabs.push(SqlTab {
                        id: tab_id.clone(),
                        title: format!("{table_name}.ddl"),
                        source_id: Some(source_id),
                        database: (!database.is_empty()).then_some(database),
                        running: false,
                        cancel: None,
                        kind: SqlTabKind::Ddl { editor },
                    });
                    view.active_tab_id = Some(tab_id);
                    cx.notify();
                }
                Ok(Err(err)) => {
                    view.set_notice(format!("获取 DDL 失败: {}", err.message), true);
                    cx.notify();
                }
                Err(err) => {
                    view.set_notice(format!("获取 DDL 异常: {err}"), true);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    // -------------------------------------------------------------------------
    // Copy & Export Helpers
    // -------------------------------------------------------------------------

    pub fn copy_active_result(&mut self, fmt: &str, cx: &mut Context<Self>) {
        let Some(tab) = self.active_tab() else {
            return;
        };
        let (result, table, selected_cell, table_hint) = match &tab.kind {
            SqlTabKind::Console {
                last_result,
                table,
                selected_cell,
                ..
            } => (last_result.as_ref(), table, *selected_cell, "query_result"),
            SqlTabKind::TableData {
                last_result,
                table,
                selected_cell,
                table_name,
                ..
            } => (
                last_result.as_ref(),
                table,
                *selected_cell,
                table_name.as_str(),
            ),
            SqlTabKind::Ddl { .. } | SqlTabKind::RedisBrowser(_) => return,
        };

        let text = match fmt {
            "cell" => {
                let Some((r, c)) = selected_cell else {
                    self.set_transient_notice("请先点击结果集中的单元格", 3, cx);
                    cx.notify();
                    return;
                };
                table.read(cx).delegate().cell_text(r, c).unwrap_or_default()
            }
            "row" => {
                let Some((r, _)) = selected_cell else {
                    self.set_transient_notice("请先点击结果集中的一行", 3, cx);
                    cx.notify();
                    return;
                };
                table.read(cx).delegate().row_tsv(r).unwrap_or_default()
            }
            "csv" => result.map(export::to_csv).unwrap_or_default(),
            "json" => result.map(export::to_json).unwrap_or_default(),
            "insert" => result
                .map(|r| export::to_sql_inserts(table_hint, r))
                .unwrap_or_default(),
            _ => return,
        };

        if text.is_empty() {
            self.set_transient_notice("当前结果为空，无可复制内容", 3, cx);
            cx.notify();
            return;
        }
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        let label = match fmt {
            "cell" => "已复制单元格内容",
            "row" => "已复制当前行 (TSV)",
            "csv" => "已复制结果集 (CSV)",
            "json" => "已复制结果集 (JSON)",
            "insert" => "已复制 SQL INSERT 语句",
            _ => "已复制",
        };
        self.set_transient_notice(label, 3, cx);
        cx.notify();
    }

    pub fn insert_sql_into_console(
        &mut self,
        source_id: Option<String>,
        database: Option<String>,
        sql: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(tab) = self.active_tab_mut()
            && let SqlTabKind::Console { editor, .. } = &tab.kind
        {
            let existing = editor.read(cx).value().to_string();
            let combined = if existing.trim().is_empty() {
                sql
            } else {
                format!("{}\n\n{sql}", existing.trim_end())
            };
            editor.update(cx, |st, cx| {
                st.set_value(combined, window, cx);
                st.focus(window, cx);
            });
            self.persist_state(cx);
            cx.notify();
            return;
        }
        self.open_new_console(source_id, database, sql, window, cx);
    }

    // -------------------------------------------------------------------------
    // Keyboard Shortcuts
    // -------------------------------------------------------------------------

    pub fn handle_key_down(
        &mut self,
        key: &str,
        ctrl: bool,
        alt: bool,
        shift: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> SqlKeyOutcome {
        if self.overlay.is_some() {
            if !ctrl && !alt && !shift && key == "escape" {
                self.overlay = None;
                cx.notify();
                return SqlKeyOutcome::Handled;
            }
            return SqlKeyOutcome::Ignored;
        }

        // Ctrl+Enter: Run statement at cursor (or selection)
        if ctrl && !alt && !shift && key == "enter" {
            self.run_active_console(false, window, cx);
            return SqlKeyOutcome::Handled;
        }
        // Ctrl+Shift+Enter: Run entire console script
        if ctrl && !alt && shift && key == "enter" {
            self.run_active_console(true, window, cx);
            return SqlKeyOutcome::Handled;
        }
        // Ctrl+N: New SQL Console
        if ctrl && !alt && !shift && key.eq_ignore_ascii_case("n") {
            let sid = self.active_tab().and_then(|t| t.source_id.clone());
            let db = self.active_tab().and_then(|t| t.database.clone());
            self.open_new_console(sid, db, String::new(), window, cx);
            return SqlKeyOutcome::Handled;
        }
        // Ctrl+F4: Close active tab
        if ctrl
            && !alt
            && !shift
            && key.eq_ignore_ascii_case("f4")
            && let Some(id) = self.active_tab_id.clone()
        {
            self.close_tab(&id, cx);
            return SqlKeyOutcome::Handled;
        }
        // Esc: Cancel running query if any
        if !ctrl
            && !alt
            && !shift
            && key == "escape"
            && self.active_tab().is_some_and(|t| t.running)
        {
            self.cancel_active_query(cx);
            return SqlKeyOutcome::Handled;
        }

        SqlKeyOutcome::Ignored
    }
}

struct BuiltConnectionForm {
    source: DataSource,
    password: Option<String>,
    ssh_secret: Option<String>,
    linked_aio_host: Option<Uuid>,
    tags: Vec<String>,
}

struct BuiltRedisForm {
    source: RedisSource,
    password: Option<String>,
}

/// Splits comma/space-separated tags and deduplicates while preserving order (matches SSH Hosts).
fn append_tags(target: &mut Vec<String>, raw: &str) {
    for part in raw.split([',', '，', ';', '；']) {
        let tag = part.trim();
        if !tag.is_empty() && !target.iter().any(|t| t == tag) {
            target.push(tag.to_owned());
        }
    }
}

fn expand_tilde(path: &str) -> PathBuf {
    if let Some(rest) = path.strip_prefix("~/")
        && let Some(home) = dirs::home_dir()
    {
        return home.join(rest);
    }
    PathBuf::from(path)
}
