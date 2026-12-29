//! DataGrip-style SQL Database Workbench (`DomainTab::Sql`).
//!
//! Powered by `aio-db` (OpenIDEA's `ide-db` + `ide-ssh`), supporting MySQL, TiDB, PostgreSQL,
//! ClickHouse, SQLite, SQL Server, and Oracle with virtual-scrolling results, schema-aware
//! completion, production write guards, and one-click AIO SSH Host tunnel reuse.

mod connection_form;
mod execution;
mod grid;
mod highlight;
mod redis;
mod render;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use aio_db::ide_core::CancellationToken;
use aio_db::ide_db::{
    CompletionModel, DataSource, Databases, DbDriver, HistoryEntry, QueryResult, SortKey,
    TableDetails, TableInfo,
};
use aio_db::{
    ConnectionType, DatabaseVisibility, DbKernel, DbPreset, RedisDeployMode, RedisSource,
    ResultPaneDock, SavedConsoleTab, SqlRisk, SqlWorkbenchStoreState, TableClauseKind,
    is_system_database, map_aio_host_to_ssh, resolve_visible_databases,
};
use aio_platform::Database;
use aio_platform::ssh::Host as SshHost;
use aio_workbench::WorkbenchService;
use gpui::{
    App, AppContext as _, Context, Entity, Focusable as _, Pixels, Point, ScrollHandle,
    Subscription, Window,
};
use gpui_base::input::{EditorState, InputHighlighter, InputHighlighterFactory, Position};
use gpui_component::input::{InputEvent, InputState};
use gpui_component::table::TableState;
use uuid::Uuid;

use self::grid::SqlResultTableDelegate;
use self::highlight::{
    SharedSqlCompletion, SqlCompletionProvider, SqlCompletionState, SqlHoverProvider,
    SqlInputHighlighter, apply_sql_diagnostics,
};

/// DataGrip-style active data extractor used by `Ctrl+C` on selected result rows and
/// by one-click full-result copy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DataExtractor {
    SqlInserts,
    SqlUpdates,
    WhereClause,
    Tsv,
    Csv,
    Json,
    Markdown,
}

impl DataExtractor {
    pub const SQL_GROUP: [Self; 3] = [Self::SqlInserts, Self::SqlUpdates, Self::WhereClause];
    pub const TEXT_GROUP: [Self; 4] = [Self::Tsv, Self::Csv, Self::Json, Self::Markdown];

    pub fn label(self) -> &'static str {
        match self {
            Self::SqlInserts => "SQL Inserts",
            Self::SqlUpdates => "SQL Updates",
            Self::WhereClause => "Where Clause",
            Self::Tsv => "TSV",
            Self::Csv => "CSV",
            Self::Json => "JSON",
            Self::Markdown => "Markdown",
        }
    }

    pub fn file_extension(self) -> &'static str {
        match self {
            Self::SqlInserts | Self::SqlUpdates | Self::WhereClause => "sql",
            Self::Tsv => "tsv",
            Self::Csv => "csv",
            Self::Json => "json",
            Self::Markdown => "md",
        }
    }

    pub fn format(self, table_name: &str, result: &QueryResult) -> String {
        match self {
            Self::SqlInserts => aio_db::export::to_sql_inserts(table_name, result),
            Self::SqlUpdates => aio_db::export::to_sql_updates(table_name, result),
            Self::WhereClause => aio_db::export::to_where_clause(result),
            Self::Tsv => aio_db::export::to_tsv(result),
            Self::Csv => aio_db::export::to_csv(result),
            Self::Json => aio_db::export::to_json(result),
            Self::Markdown => aio_db::export::to_markdown(result),
        }
    }
}

struct ConsoleTabSpec {
    id: String,
    title: String,
    source_id: Option<String>,
    database: Option<String>,
    initial_sql: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SqlKeyOutcome {
    Handled,
    Ignored,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BottomPaneTab {
    Result(usize),
    Message,
}

#[derive(Debug, Clone)]
pub struct HistoryDrawerState {
    pub source_id: String,
    pub source_name: String,
    pub entries: Vec<HistoryEntry>,
    pub loading: bool,
}

/// Lightweight query-result metadata retained alongside a `DataTable` so full row buffers
/// live in a single `Arc` inside `SqlResultTableDelegate` without duplicate cloning.
#[derive(Debug, Clone, Copy)]
pub struct ResultSetMeta {
    pub row_count: usize,
    pub has_more: bool,
    pub elapsed_ms: f64,
}

impl ResultSetMeta {
    pub fn from_result(result: &QueryResult) -> Self {
        Self {
            row_count: result.rows.len(),
            has_more: result.has_more,
            elapsed_ms: result.elapsed_ms,
        }
    }
}

/// One independent result set produced by a statement in a SQL Console execution.
pub struct ConsoleResultSet {
    pub id: String,
    pub title: String,
    pub table_hint: Option<String>,
    pub sql: String,
    pub meta: ResultSetMeta,
    pub table: Entity<TableState<SqlResultTableDelegate>>,
    pub selected_cell: Option<(usize, usize)>,
    pub _table_sub: Subscription,
    pub _table_obs: Subscription,
}

#[derive(Debug, Clone)]
pub struct ConnectionFormState {
    pub editing_id: Option<String>,
    pub editing_is_redis: bool,
    pub preset: DbPreset,
    pub connection_type: ConnectionType,
    pub redis_mode: RedisDeployMode,
    pub redis_tls: bool,
    pub has_saved_password: bool,
    pub forget_password: bool,
    pub tags: Vec<String>,
    pub testing: bool,
    pub test_feedback: Option<Result<String, String>>,
}

#[derive(Debug, Clone)]
pub enum SqlTreeMenuTarget {
    AddNew,
    Source { sid: String, name: String },
    Database { sid: String, db_name: String },
    Table {
        sid: String,
        db_name: String,
        schema: String,
        table_name: String,
    },
    RedisSource { rid: String, name: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SqlTreeSubmenu {
    AddDataSource,
    InstanceNew,
    InstanceNewDataSource,
}

#[derive(Debug, Clone)]
pub struct SqlTreeContextMenu {
    pub target: SqlTreeMenuTarget,
    pub position: Point<Pixels>,
    pub submenu: Option<SqlTreeSubmenu>,
}

/// IDEA / DataGrip-style inline floating database/schema visibility picker anchored to a source.
#[derive(Debug, Clone)]
pub struct SqlSchemaPicker {
    pub source_id: String,
    pub position: Point<Pixels>,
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
    ConfirmDeleteSource {
        source_id: String,
        source_name: String,
        is_redis: bool,
    },
}

/// Active inline completion popup attached to a Table Data `WHERE` or `ORDER BY` bar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableClauseCompletionPopup {
    pub kind: TableClauseKind,
    pub selected_idx: usize,
}

pub enum SqlTabKind {
    Console {
        editor: Entity<EditorState>,
        completion: SharedSqlCompletion,
        result_sets: Vec<ConsoleResultSet>,
        messages: Vec<String>,
        last_message: Option<String>,
        last_error: Option<String>,
        bottom_tab: BottomPaneTab,
        _editor_sub: Subscription,
    },
    TableData {
        source_id: String,
        database: Option<String>,
        schema: String,
        table_name: String,
        filter_input: Entity<InputState>,
        order_input: Entity<InputState>,
        sort: Vec<SortKey>,
        clause_completion: Option<TableClauseCompletionPopup>,
        suppress_clause_completion: bool,
        offset: u64,
        limit: u64,
        table: Entity<TableState<SqlResultTableDelegate>>,
        last_meta: Option<ResultSetMeta>,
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
    pub request_seq: u64,
    pub cancel: Option<CancellationToken>,
    pub kind: SqlTabKind,
}

/// Reusable GPUI `InputState` handles for the SQL / Redis connection modal.
pub(super) struct ConnectionFormInputs {
    pub name: Entity<InputState>,
    pub host: Entity<InputState>,
    pub port: Entity<InputState>,
    pub database: Entity<InputState>,
    pub user: Entity<InputState>,
    pub password: Entity<InputState>,
    pub file: Entity<InputState>,
    pub url: Entity<InputState>,
    pub socket: Entity<InputState>,
    pub cluster_nodes: Entity<InputState>,
    pub tag_input: Entity<InputState>,
}

impl ConnectionFormInputs {
    pub fn new(window: &mut Window, cx: &mut Context<SqlWorkbenchView>) -> Self {
        Self {
            name: cx.new(|cx| InputState::new(window, cx).placeholder("例如：生产订单库")),
            host: cx.new(|cx| InputState::new(window, cx).placeholder("127.0.0.1")),
            port: cx.new(|cx| InputState::new(window, cx).placeholder("3306")),
            database: cx.new(|cx| InputState::new(window, cx).placeholder("可选")),
            user: cx.new(|cx| InputState::new(window, cx).placeholder("root")),
            password: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("留空表示保持原密码或免密")
                    .masked(true)
            }),
            file: cx.new(|cx| InputState::new(window, cx).placeholder("/path/to/database.sqlite")),
            url: cx.new(|cx| {
                InputState::new(window, cx).placeholder(
                    "例如 mysql://root@127.0.0.1:3306/db 或 redis://127.0.0.1:6379/0",
                )
            }),
            socket: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("/var/run/postgresql 或 /var/run/redis/redis-server.sock")
            }),
            cluster_nodes: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("多个节点用逗号分隔，例如 10.0.0.1:7001, 10.0.0.2:7002")
            }),
            tag_input: cx.new(|cx| InputState::new(window, cx).placeholder("输入标签，回车添加")),
        }
    }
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
    pub(super) completion_cache: HashMap<(String, Option<String>), Arc<CompletionModel>>,
    pub(super) completion_loading: HashSet<(String, Option<String>)>,
    pub(super) loading_nodes: HashSet<String>,
    pub(super) source_errors: HashMap<String, String>,

    pub(super) tree_scroll: ScrollHandle,
    pub(super) tree_filter_input: Entity<InputState>,
    pub(super) selected_tag: Option<String>,

    pub(super) tabs: Vec<SqlTab>,
    pub(super) active_tab_id: Option<String>,
    next_console_num: usize,

    pub(super) result_maximized: bool,
    pub(super) result_resize: Option<(ResultPaneDock, Point<Pixels>, f32)>,
    pub(super) data_extractor: DataExtractor,

    pub(super) history_drawer: Option<HistoryDrawerState>,
    pub(super) f_history_filter: Entity<InputState>,

    pub(super) overlay: Option<SqlOverlay>,
    pub(super) tree_context_menu: Option<SqlTreeContextMenu>,
    pub(super) schema_picker: Option<SqlSchemaPicker>,
    pub(super) schema_picker_filter: Entity<InputState>,
    pub(super) form_inputs: ConnectionFormInputs,

    pub(super) notice: Option<(String, bool)>,
    notice_seq: u64,
    /// Single-mutex coalesced save state `(latest_pending_snapshot, worker_in_flight)`.
    save_state: Arc<Mutex<(Option<SqlWorkbenchStoreState>, bool)>>,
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
        let kernel = service.db_kernel();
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
        let f_history_filter =
            cx.new(|cx| InputState::new(window, cx).placeholder("过滤历史 SQL..."));
        let sub_hist_filter = cx.subscribe_in(
            &f_history_filter,
            window,
            |_this, _, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::Change) {
                    cx.notify();
                }
            },
        );
        let schema_picker_filter =
            cx.new(|cx| InputState::new(window, cx).placeholder("搜索数据库..."));
        let sub_schema_filter = cx.subscribe_in(
            &schema_picker_filter,
            window,
            |_this, _, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::Change) {
                    cx.notify();
                }
            },
        );

        let form_inputs = ConnectionFormInputs::new(window, cx);
        let sub_tag = cx.subscribe_in(
            &form_inputs.tag_input,
            window,
            |this, _, ev: &InputEvent, window, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    this.commit_form_tags(window, cx);
                }
            },
        );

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
            completion_cache: HashMap::new(),
            completion_loading: HashSet::new(),
            loading_nodes: HashSet::new(),
            source_errors: HashMap::new(),
            tree_scroll: ScrollHandle::new(),
            tree_filter_input,
            selected_tag: None,
            tabs: Vec::new(),
            active_tab_id: None,
            next_console_num: 1,
            result_maximized: false,
            result_resize: None,
            data_extractor: DataExtractor::Tsv,
            history_drawer: None,
            f_history_filter,
            overlay: None,
            tree_context_menu: None,
            schema_picker: None,
            schema_picker_filter,
            form_inputs,
            notice: None,
            notice_seq: 0,
            save_state: Arc::new(Mutex::new((None, false))),
            _subscriptions: vec![sub_filter, sub_hist_filter, sub_schema_filter, sub_tag],
        };

        // Restore saved SQL console tabs when present.
        let saved_tabs = view.store.console_tabs.clone();
        let saved_active = view.store.active_tab_id.clone();
        for saved in saved_tabs {
            view.next_console_num += 1;
            view.spawn_console_tab(
                ConsoleTabSpec {
                    id: saved.id,
                    title: saved.title,
                    source_id: saved.source_id,
                    database: saved.database,
                    initial_sql: saved.sql,
                },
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

        // Hydrate SQL completion & diagnostics for the restored active console tab immediately
        // instead of waiting for the user to re-pick the datasource/database dropdown.
        if let Some(active_id) = view.active_tab_id.clone()
            && let Some((sid, db)) = view.tabs.iter().find_map(|t| {
                if t.id == active_id && matches!(t.kind, SqlTabKind::Console { .. }) {
                    t.source_id.clone().map(|s| (s, t.database.clone()))
                } else {
                    None
                }
            })
        {
            view.load_completion_for_tab(active_id, sid, db, window, cx);
        }

        view
    }

    pub fn has_overlay(&self) -> bool {
        self.overlay.is_some()
            || self.tree_context_menu.is_some()
            || self.schema_picker.is_some()
    }

    pub(super) fn all_databases_for_source(&self, sid: &str) -> Vec<String> {
        let Some(dbs) = self.databases_by_source.get(sid) else {
            return Vec::new();
        };
        if dbs.names.is_empty() {
            vec![dbs.current.clone()]
        } else {
            dbs.names.clone()
        }
    }

    pub(super) fn visible_databases_for_source(&self, sid: &str) -> Vec<String> {
        let all = self.all_databases_for_source(sid);
        if all.is_empty() {
            return Vec::new();
        }
        let Some(src) = self.source_by_id(sid) else {
            return all;
        };
        resolve_visible_databases(
            &all,
            &src.database,
            src.driver,
            self.store.visible_databases_by_source.get(sid),
        )
    }

    pub(super) fn open_schema_picker(
        &mut self,
        source_id: String,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.tree_context_menu = None;
        self.schema_picker_filter.update(cx, |st, cx| {
            st.set_value("", window, cx);
            st.focus(window, cx);
        });
        self.schema_picker = Some(SqlSchemaPicker {
            source_id: source_id.clone(),
            position,
        });
        if !self.databases_by_source.contains_key(&source_id) {
            self.expand_and_introspect_source(source_id, false, window, cx);
        } else {
            self.expanded_sources.insert(source_id);
        }
        cx.notify();
    }

    pub(super) fn toggle_database_visibility(
        &mut self,
        sid: &str,
        db_name: &str,
        cx: &mut Context<Self>,
    ) {
        let mut visible = self.visible_databases_for_source(sid);
        if let Some(pos) = visible.iter().position(|n| n == db_name) {
            visible.remove(pos);
            self.expanded_databases
                .remove(&(sid.to_owned(), db_name.to_owned()));
        } else {
            visible.push(db_name.to_owned());
        }
        self.store.visible_databases_by_source.insert(
            sid.to_owned(),
            DatabaseVisibility::Selected { names: visible },
        );
        self.persist_state(cx);
        cx.notify();
    }

    pub(super) fn hide_database_in_tree(
        &mut self,
        sid: &str,
        db_name: &str,
        cx: &mut Context<Self>,
    ) {
        let mut visible = self.visible_databases_for_source(sid);
        visible.retain(|n| n != db_name);
        self.expanded_databases
            .remove(&(sid.to_owned(), db_name.to_owned()));
        self.store.visible_databases_by_source.insert(
            sid.to_owned(),
            DatabaseVisibility::Selected { names: visible },
        );
        self.persist_state(cx);
        self.set_transient_notice(
            format!("已隐藏「{db_name}」，点击数据源旁数量徽标可随时恢复"),
            3,
            cx,
        );
        cx.notify();
    }

    pub(super) fn select_all_databases(
        &mut self,
        sid: &str,
        matched: Option<&[String]>,
        cx: &mut Context<Self>,
    ) {
        match matched {
            None => {
                self.store
                    .visible_databases_by_source
                    .insert(sid.to_owned(), DatabaseVisibility::All);
            }
            Some(subset) => {
                let mut visible = self.visible_databases_for_source(sid);
                for db in subset {
                    if !visible.iter().any(|n| n == db) {
                        visible.push(db.clone());
                    }
                }
                self.store.visible_databases_by_source.insert(
                    sid.to_owned(),
                    DatabaseVisibility::Selected { names: visible },
                );
            }
        }
        self.persist_state(cx);
        cx.notify();
    }

    pub(super) fn select_business_databases(&mut self, sid: &str, cx: &mut Context<Self>) {
        let all = self.all_databases_for_source(sid);
        let driver = self
            .source_by_id(sid)
            .map(|s| s.driver)
            .unwrap_or(aio_db::ide_db::DbDriver::Mysql);
        let business: Vec<String> = all
            .into_iter()
            .filter(|db| !is_system_database(driver, db))
            .collect();
        self.store.visible_databases_by_source.insert(
            sid.to_owned(),
            DatabaseVisibility::Selected { names: business },
        );
        self.persist_state(cx);
        cx.notify();
    }

    pub(super) fn clear_visible_databases(
        &mut self,
        sid: &str,
        matched: Option<&[String]>,
        cx: &mut Context<Self>,
    ) {
        let next = match matched {
            None => Vec::new(),
            Some(subset) => {
                let mut visible = self.visible_databases_for_source(sid);
                visible.retain(|db| !subset.iter().any(|m| m == db));
                visible
            }
        };
        self.expanded_databases
            .retain(|(s, db)| s != sid || next.iter().any(|keep| keep == db));
        self.store.visible_databases_by_source.insert(
            sid.to_owned(),
            DatabaseVisibility::Selected { names: next },
        );
        self.persist_state(cx);
        cx.notify();
    }

    pub(super) fn refresh_database_node(
        &mut self,
        source_id: String,
        database: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = (source_id.clone(), database.clone());
        self.schemas_by_db.remove(&key);
        self.expanded_databases.remove(&key);
        self.toggle_database_node(source_id, database, window, cx);
    }

    pub(super) fn disconnect_source(&mut self, source_id: String, cx: &mut Context<Self>) {
        self.connected_sources.remove(&source_id);
        self.expanded_sources.remove(&source_id);
        self.databases_by_source.remove(&source_id);
        self.expanded_databases
            .retain(|(sid, _)| sid != &source_id);
        self.schemas_by_db.retain(|(sid, _), _| sid != &source_id);
        self.expanded_schemas
            .retain(|(sid, _, _)| sid != &source_id);
        self.tables_by_schema
            .retain(|(sid, _, _), _| sid != &source_id);
        self.expanded_tables
            .retain(|(sid, _, _, _)| sid != &source_id);
        self.details_by_table
            .retain(|(sid, _, _, _), _| sid != &source_id);
        self.completion_cache
            .retain(|(sid, _), _| sid != &source_id);
        self.completion_loading
            .retain(|(sid, _)| sid != &source_id);
        self.source_errors.remove(&source_id);
        self.set_transient_notice("已断开数据源连接", 2, cx);
        cx.notify();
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
        // Coalesce rapid state saves onto a single background worker under one mutex so
        // rapid edits never race across separate atomic flags or pile up blocking threads.
        let should_spawn = {
            let mut state = self.save_state.lock().unwrap_or_else(|e| e.into_inner());
            state.0 = Some(self.store.clone());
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
        let save_state = Arc::clone(&self.save_state);
        let db = self.db.clone();
        self.runtime.spawn_blocking(move || {
            loop {
                let next = {
                    let mut state = save_state.lock().unwrap_or_else(|e| e.into_inner());
                    match state.0.take() {
                        Some(snapshot) => Some(snapshot),
                        None => {
                            state.1 = false;
                            None
                        }
                    }
                };
                match next {
                    Some(snapshot) => {
                        if let Err(err) = snapshot.save(&db) {
                            tracing::warn!(%err, "failed to persist SQL workbench state");
                        }
                    }
                    None => break,
                }
            }
        });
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
        let raw = self.form_inputs.tag_input.read(cx).value().to_string();
        if let Some(SqlOverlay::ConnectionForm(form)) = &mut self.overlay {
            append_tags(&mut form.tags, &raw);
        }
        self.form_inputs
            .tag_input
            .update(cx, |st, cx| st.set_value("", window, cx));
        cx.notify();
    }

    pub(super) fn refresh_aio_hosts(&mut self) {
        if let Ok(hosts) = self.service.load_hosts() {
            self.aio_hosts = hosts;
        }
    }

    pub(super) fn resolve_aio_ssh_secret(&self, source_id: &str) -> Option<String> {
        let host_id = self.store.ssh_host_links.get(source_id)?;
        let host = self.aio_hosts.iter().find(|h| &h.id == host_id)?;
        map_aio_host_to_ssh(host).secret
    }

    /// Returns a snapshot of all configured SQL and Redis connections for `@数据库` composer mentions.
    pub fn list_mention_targets(&self) -> Vec<crate::views::agent_stage::DbMentionTarget> {
        let mut out = Vec::with_capacity(self.sources.len() + self.store.redis_sources.len());
        for src in &self.sources {
            let preset = DbPreset::from_source(src);
            let engine_label = preset
                .map(DbPreset::label)
                .unwrap_or_else(|| src.driver.display_name())
                .to_owned();
            let file_path = src
                .file
                .as_ref()
                .map(|p| p.to_path_buf().to_string_lossy().into_owned())
                .unwrap_or_default();
            let socket_path = if !src.url_only && src.host.starts_with('/') {
                src.host.clone()
            } else {
                String::new()
            };
            let host = if socket_path.is_empty() {
                src.host.clone()
            } else {
                String::new()
            };
            let port = src.port.or_else(|| preset.and_then(DbPreset::default_port));
            let sanitized_url = if src.url_only && !src.url.is_empty() {
                aio_db::sanitize_connection_url(&src.url)
            } else {
                String::new()
            };
            let endpoint = if !file_path.is_empty() {
                file_path.clone()
            } else if !sanitized_url.is_empty() {
                sanitized_url.clone()
            } else if !socket_path.is_empty() {
                socket_path.clone()
            } else {
                let hp = match port {
                    Some(p) if !host.is_empty() => format!("{host}:{p}"),
                    _ => host.clone(),
                };
                if src.database.trim().is_empty() {
                    hp
                } else {
                    format!("{hp}/{}", src.database.trim())
                }
            };
            let ssh_host_id = self.store.ssh_host_links.get(&src.id).copied();
            let custom_ssh_endpoint = if ssh_host_id.is_none() {
                src.ssh.as_ref().filter(|s| s.enabled).map(|s| {
                    let user_prefix = if s.user.trim().is_empty() {
                        String::new()
                    } else {
                        format!("{}@", s.user.trim())
                    };
                    format!("{user_prefix}{}:{}", s.host, s.port.unwrap_or(22))
                })
            } else {
                None
            };
            out.push(crate::views::agent_stage::DbMentionTarget {
                id: src.id.clone(),
                name: src.name.clone(),
                engine_label,
                endpoint,
                host,
                port,
                database: src.database.clone(),
                username: src.user.clone(),
                file_path,
                url: sanitized_url,
                socket_path,
                cluster_nodes: String::new(),
                is_redis: false,
                redis_cluster: false,
                read_only: src.read_only,
                tls: false,
                tags: self.tags_for_sql_source(&src.id),
                ssh_host_id,
                custom_ssh_endpoint,
            });
        }
        for r in &self.store.redis_sources {
            let redis_cluster = r.mode == RedisDeployMode::Cluster;
            let sanitized_url = if r.connection_type == ConnectionType::UrlOnly
                && !r.url.trim().is_empty()
            {
                aio_db::sanitize_connection_url(&r.url)
            } else {
                String::new()
            };
            let endpoint = match r.connection_type {
                ConnectionType::UrlOnly if !sanitized_url.is_empty() => sanitized_url.clone(),
                ConnectionType::UnixSocket if !r.socket_path.trim().is_empty() => {
                    r.socket_path.trim().to_owned()
                }
                _ if redis_cluster && !r.cluster_nodes.trim().is_empty() => {
                    r.cluster_nodes.trim().to_owned()
                }
                _ => format!("{}:{}/db{}", r.host, r.port, r.db),
            };
            out.push(crate::views::agent_stage::DbMentionTarget {
                id: r.id.clone(),
                name: r.name.clone(),
                engine_label: if redis_cluster {
                    "Redis Cluster".to_owned()
                } else {
                    "Redis".to_owned()
                },
                endpoint,
                host: r.host.clone(),
                port: Some(r.port),
                database: if redis_cluster {
                    String::new()
                } else {
                    r.db.to_string()
                },
                username: r.username.clone(),
                file_path: String::new(),
                url: sanitized_url,
                socket_path: if r.connection_type == ConnectionType::UnixSocket {
                    r.socket_path.clone()
                } else {
                    String::new()
                },
                cluster_nodes: r.cluster_nodes.clone(),
                is_redis: true,
                redis_cluster,
                read_only: r.read_only,
                tls: r.tls,
                tags: r.tags.clone(),
                ssh_host_id: r.aio_ssh_host_id,
                custom_ssh_endpoint: None,
            });
        }
        out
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
            ConsoleTabSpec {
                id: id.clone(),
                title,
                source_id: chosen_source.clone(),
                database: chosen_db.clone(),
                initial_sql,
            },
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

    fn spawn_console_tab(
        &mut self,
        spec: ConsoleTabSpec,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ConsoleTabSpec {
            id,
            title,
            source_id,
            database,
            initial_sql,
        } = spec;
        let driver = source_id
            .as_deref()
            .and_then(|sid| self.source_by_id(sid))
            .map(|s| s.driver)
            .unwrap_or(DbDriver::Mysql);
        let cached_model = source_id
            .as_deref()
            .and_then(|sid| self.cached_completion_model(sid, database.as_deref()));
        let completion: SharedSqlCompletion = Arc::new(Mutex::new(SqlCompletionState {
            driver,
            model: cached_model,
        }));
        let completion_provider = Rc::new(SqlCompletionProvider::new(Arc::clone(&completion)));
        let hover_provider = Rc::new(SqlHoverProvider::new(Arc::clone(&completion)));
        let comp_for_hl = Arc::clone(&completion);
        let factory: InputHighlighterFactory = Rc::new(move |_| {
            Some(Box::new(SqlInputHighlighter::with_shared(Arc::clone(&comp_for_hl)))
                as Box<dyn InputHighlighter>)
        });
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
            st.lsp_mut().hover_provider = Some(hover_provider);
            st.lsp_mut().completion_menu.max_width = gpui::px(440.);
            st.lsp_mut()
                .set_completion_highlighter(Rc::new(gpui_base::input::highlight_contains));
            st
        });
        let comp_for_diag = Arc::clone(&completion);
        let editor_for_diag = editor.clone();
        let diag_seq = std::rc::Rc::new(std::cell::Cell::new(0u64));
        let editor_sub = cx.subscribe_in(
            &editor,
            window,
            move |_this, _, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::Change) {
                    let seq = diag_seq.get().wrapping_add(1);
                    diag_seq.set(seq);
                    let diag_seq_bg = std::rc::Rc::clone(&diag_seq);
                    let editor_bg = editor_for_diag.clone();
                    let comp_bg = Arc::clone(&comp_for_diag);
                    cx.spawn(async move |_, cx| {
                        cx.background_executor()
                            .timer(std::time::Duration::from_millis(180))
                            .await;
                        if diag_seq_bg.get() != seq {
                            return;
                        }
                        cx.update(|cx| {
                            apply_sql_diagnostics(&editor_bg, &comp_bg, cx);
                        });
                    })
                    .detach();
                }
            },
        );
        apply_sql_diagnostics(&editor, &completion, cx);

        self.tabs.push(SqlTab {
            id,
            title,
            source_id,
            database,
            running: false,
            request_seq: 0,
            cancel: None,
            kind: SqlTabKind::Console {
                editor,
                completion,
                result_sets: Vec::new(),
                messages: Vec::new(),
                last_message: None,
                last_error: None,
                bottom_tab: BottomPaneTab::Result(0),
                _editor_sub: editor_sub,
            },
        });
    }

    pub(super) fn toggle_result_dock(&mut self, cx: &mut Context<Self>) {
        self.result_resize = None;
        self.result_maximized = false;
        self.store.result_collapsed = false;
        self.store.result_dock = match self.store.result_dock {
            ResultPaneDock::Bottom => ResultPaneDock::Right,
            ResultPaneDock::Right => ResultPaneDock::Bottom,
        };
        self.persist_state(cx);
        cx.notify();
    }

    pub(super) fn toggle_result_collapsed(&mut self, cx: &mut Context<Self>) {
        self.result_resize = None;
        self.result_maximized = false;
        self.store.result_collapsed = !self.store.result_collapsed;
        self.persist_state(cx);
        cx.notify();
    }

    pub(super) fn toggle_result_maximized(&mut self, cx: &mut Context<Self>) {
        self.result_resize = None;
        if self.store.result_collapsed {
            self.store.result_collapsed = false;
            self.result_maximized = true;
        } else {
            self.result_maximized = !self.result_maximized;
        }
        cx.notify();
    }

    pub(super) fn resize_result_pane(&mut self, position: Point<Pixels>, window: &Window) {
        let viewport = window.viewport_size();
        match self.result_resize {
            Some((ResultPaneDock::Bottom, start, start_h)) => {
                let max_h = (f32::from(viewport.height) - 220.0).max(160.0);
                self.store.result_height =
                    (start_h + f32::from(start.y - position.y)).clamp(120.0, max_h);
            }
            Some((ResultPaneDock::Right, start, start_w)) => {
                let (min_w, max_w) = crate::theme::RightPaneSize::Preview
                    .bounds_for_stage(f32::from(viewport.width));
                self.store.result_width =
                    (start_w + f32::from(start.x - position.x)).clamp(min_w, max_w);
            }
            None => {}
        }
    }

    pub(super) fn finish_result_resize(&mut self, cx: &mut Context<Self>) {
        if self.result_resize.take().is_some() {
            self.persist_state(cx);
            cx.notify();
        }
    }

    pub(super) fn close_console_result_set(
        &mut self,
        tab_id: &str,
        result_id: &str,
        cx: &mut Context<Self>,
    ) {
        if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id)
            && let SqlTabKind::Console {
                result_sets,
                bottom_tab,
                ..
            } = &mut tab.kind
            && let Some(pos) = result_sets.iter().position(|r| r.id == result_id)
        {
            result_sets.remove(pos);
            if let BottomPaneTab::Result(cur) = *bottom_tab {
                if result_sets.is_empty() {
                    *bottom_tab = BottomPaneTab::Result(0);
                } else if cur >= result_sets.len() {
                    *bottom_tab = BottomPaneTab::Result(result_sets.len() - 1);
                } else if pos < cur {
                    *bottom_tab = BottomPaneTab::Result(cur - 1);
                }
            }
            cx.notify();
        }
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

    pub fn select_tab(&mut self, tab_id: String, window: &mut Window, cx: &mut Context<Self>) {
        self.active_tab_id = Some(tab_id.clone());
        // Lazily hydrate completion metadata when switching onto a console tab that has not
        // loaded its schema catalog yet (e.g. non-active restored tabs).
        if let Some((sid, db)) = self.tabs.iter().find_map(|t| {
            if t.id == tab_id
                && let SqlTabKind::Console { completion, .. } = &t.kind
                && completion
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .model
                    .is_none()
            {
                t.source_id.clone().map(|s| (s, t.database.clone()))
            } else {
                None
            }
        }) {
            self.load_completion_for_tab(tab_id, sid, db, window, cx);
        }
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
            self.load_completion_for_tab(tid, source_id.clone(), default_db, window, cx);
        }
        if !self.databases_by_source.contains_key(&source_id) {
            self.expand_and_introspect_source(source_id, false, window, cx);
        }
        self.persist_state(cx);
        cx.notify();
    }

    /// Returns `(tag_name, source_count)` across both SQL and Redis sources, sorted alphabetically.
    pub(super) fn tag_counts(&self) -> Vec<(String, usize)> {
        let mut counts: std::collections::BTreeMap<String, usize> =
            std::collections::BTreeMap::new();
        for src in &self.sources {
            for tag in self.tags_for_sql_source(&src.id) {
                *counts.entry(tag).or_insert(0) += 1;
            }
        }
        for rsrc in &self.store.redis_sources {
            for tag in &rsrc.tags {
                *counts.entry(tag.clone()).or_insert(0) += 1;
            }
        }
        counts.into_iter().collect()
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

    fn cached_completion_model(
        &self,
        source_id: &str,
        database: Option<&str>,
    ) -> Option<Arc<CompletionModel>> {
        let db_norm = database
            .map(str::trim)
            .filter(|d| !d.is_empty())
            .map(ToOwned::to_owned);
        self.completion_cache
            .get(&(source_id.to_owned(), db_norm.clone()))
            .or_else(|| {
                db_norm
                    .is_some()
                    .then(|| self.completion_cache.get(&(source_id.to_owned(), None)))
                    .flatten()
            })
            .cloned()
    }

    fn apply_completion_model_to_tabs(
        &self,
        source_id: &str,
        database: Option<&str>,
        driver: DbDriver,
        model: Arc<CompletionModel>,
        cx: &mut App,
    ) {
        let target_db = database.map(str::trim).filter(|d| !d.is_empty());
        for tab in &self.tabs {
            if tab.source_id.as_deref() != Some(source_id) {
                continue;
            }
            let tab_db = tab.database.as_deref().map(str::trim).filter(|d| !d.is_empty());
            let matches_db = tab_db == target_db || (tab_db.is_none() && target_db.is_some());
            if matches_db
                && let SqlTabKind::Console {
                    editor, completion, ..
                } = &tab.kind
            {
                {
                    let mut guard = completion.lock().unwrap_or_else(|e| e.into_inner());
                    guard.driver = driver;
                    guard.model = Some(Arc::clone(&model));
                }
                apply_sql_diagnostics(editor, completion, cx);
            }
        }
    }

    fn refresh_completions_for_source(
        &mut self,
        source_id: &str,
        force_refresh: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if force_refresh {
            self.completion_cache
                .retain(|(sid, _), _| sid != source_id);
            self.completion_loading
                .retain(|(sid, _)| sid != source_id);
        }
        let matching_tabs: Vec<(String, Option<String>)> = self
            .tabs
            .iter()
            .filter_map(|t| {
                if t.source_id.as_deref() == Some(source_id)
                    && matches!(t.kind, SqlTabKind::Console { .. })
                {
                    Some((t.id.clone(), t.database.clone()))
                } else {
                    None
                }
            })
            .collect();
        for (tid, db) in matching_tabs {
            self.load_completion_for_tab(tid, source_id.to_owned(), db, window, cx);
        }
    }

    fn load_completion_for_tab(
        &mut self,
        tab_id: String,
        source_id: String,
        database: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((editor, completion_slot)) = self.tabs.iter().find_map(|t| {
            if t.id == tab_id
                && let SqlTabKind::Console {
                    editor, completion, ..
                } = &t.kind
            {
                Some((editor.clone(), Arc::clone(completion)))
            } else {
                None
            }
        }) else {
            return;
        };

        let driver = self
            .source_by_id(&source_id)
            .map(|s| s.driver)
            .unwrap_or(DbDriver::Mysql);

        // Prefer explicit tab database, else configured default database, else first visible DB.
        let effective_db = database
            .as_deref()
            .map(str::trim)
            .filter(|d| !d.is_empty())
            .map(ToOwned::to_owned)
            .or_else(|| {
                self.source_by_id(&source_id)
                    .map(|s| s.database.trim().to_owned())
                    .filter(|d| !d.is_empty())
            })
            .or_else(|| self.visible_databases_for_source(&source_id).into_iter().next());

        {
            let mut guard = completion_slot.lock().unwrap_or_else(|e| e.into_inner());
            guard.driver = driver;
        }

        let cache_key = (source_id.clone(), effective_db.clone());
        if let Some(cached) = self.completion_cache.get(&cache_key).cloned() {
            {
                let mut guard = completion_slot.lock().unwrap_or_else(|e| e.into_inner());
                guard.model = Some(cached);
            }
            apply_sql_diagnostics(&editor, &completion_slot, cx);
            return;
        }
        // Clear any stale model from a previously selected database while the new schema loads.
        {
            let mut guard = completion_slot.lock().unwrap_or_else(|e| e.into_inner());
            guard.model = None;
        }
        apply_sql_diagnostics(&editor, &completion_slot, cx);

        if !self.completion_loading.insert(cache_key.clone()) {
            return;
        }

        let kernel = Arc::clone(&self.kernel);
        let runtime = self.runtime.clone();
        let target = DbKernel::target_id(&source_id, effective_db.as_deref());
        let ssh_secret = self.resolve_aio_ssh_secret(&source_id);
        let sid_bg = source_id.clone();

        cx.spawn_in(window, async move |this, cx| {
            let model = runtime
                .spawn(async move {
                    Self::sync_linked_ssh_secret(&kernel, &sid_bg, ssh_secret).await;
                    kernel.manager().completion(&target).await
                })
                .await
                .ok()
                .and_then(|r| r.ok());

            let _ = this.update(cx, |view, cx| {
                view.completion_loading.remove(&cache_key);
                if let Some(model) = model {
                    const MAX_COMPLETION_CACHE_ENTRIES: usize = 24;
                    if view.completion_cache.len() >= MAX_COMPLETION_CACHE_ENTRIES
                        && !view.completion_cache.contains_key(&cache_key)
                    {
                        let active_keys: HashSet<(String, Option<String>)> = view
                            .tabs
                            .iter()
                            .filter_map(|t| {
                                t.source_id
                                    .as_ref()
                                    .map(|sid| (sid.clone(), t.database.clone()))
                            })
                            .collect();
                        view.completion_cache
                            .retain(|k, _| active_keys.contains(k));
                        if view.completion_cache.len() >= MAX_COMPLETION_CACHE_ENTRIES
                            && let Some(first_key) = view.completion_cache.keys().next().cloned()
                        {
                            view.completion_cache.remove(&first_key);
                        }
                    }
                    let arc = Arc::new(model);
                    view.completion_cache.insert(cache_key, Arc::clone(&arc));
                    view.apply_completion_model_to_tabs(
                        &source_id,
                        effective_db.as_deref(),
                        driver,
                        arc,
                        cx,
                    );
                    cx.notify();
                }
            });
        })
        .detach();
    }

    // -------------------------------------------------------------------------
    // Connection Modal (Add / Edit / Test / Save / Delete)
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

            let _ = this.update_in(cx, |view, window, cx| {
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
                        view.refresh_completions_for_source(&source_id, force_refresh, window, cx);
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

    pub fn handle_key_down(
        &mut self,
        key: &str,
        ctrl: bool,
        alt: bool,
        shift: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> SqlKeyOutcome {
        if self.schema_picker.is_some() {
            if !ctrl && !alt && !shift && key == "escape" {
                self.schema_picker = None;
                cx.notify();
                return SqlKeyOutcome::Handled;
            }
            return SqlKeyOutcome::Ignored;
        }
        if self.tree_context_menu.is_some() {
            if !ctrl && !alt && !shift && key == "escape" {
                self.tree_context_menu = None;
                cx.notify();
                return SqlKeyOutcome::Handled;
            }
            return SqlKeyOutcome::Ignored;
        }
        if self.overlay.is_some() {
            if !ctrl && !alt && !shift && key == "escape" {
                self.overlay = None;
                cx.notify();
                return SqlKeyOutcome::Handled;
            }
            return SqlKeyOutcome::Ignored;
        }

        // DataTable shortcuts (only when the active result grid has keyboard focus, never
        // hijacking the SQL editor or WHERE filter input).
        if self.is_active_table_focused(window, cx) {
            if ctrl && !alt && !shift && key.eq_ignore_ascii_case("c") {
                self.copy_active_selection(cx);
                return SqlKeyOutcome::Handled;
            }
            if ctrl && !alt && !shift && key.eq_ignore_ascii_case("a") {
                self.select_all_active_table_rows(cx);
                return SqlKeyOutcome::Handled;
            }
            if !ctrl
                && !alt
                && !shift
                && key == "escape"
                && self.clear_active_table_selection(cx)
            {
                return SqlKeyOutcome::Handled;
            }
        }

        // Table Data WHERE / ORDER BY inline completion popup keyboard navigation & Ctrl+Space trigger.
        if let Some(tab_id) = self.active_tab_id.clone()
            && let Some(outcome) =
                self.handle_table_clause_key_down(&tab_id, key, ctrl, alt, shift, window, cx)
        {
            return outcome;
        }

        // Ctrl+Space or Alt+/: Trigger SQL completion manually in the active console editor
        if ((ctrl && !alt && !shift && key == "space")
            || (!ctrl && alt && !shift && key == "/"))
            && let Some(editor) = self.active_tab().and_then(|t| match &t.kind {
                SqlTabKind::Console { editor, .. } => Some(editor.clone()),
                _ => None,
            })
            && editor.read(cx).focus_handle(cx).is_focused(window)
        {
            editor.update(cx, |st, cx| st.show_completions(window, cx));
            return SqlKeyOutcome::Handled;
        }

        // Ctrl+Enter / Ctrl+Shift+Enter: Run selected SQL or all statements
        if ctrl && !alt && key == "enter" {
            self.run_active_console(window, cx);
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

    pub(super) fn table_clause_completion_for_tab(
        &self,
        tab_id: &str,
        cx: &App,
    ) -> Option<(TableClauseKind, usize, aio_db::TableClauseCompletion)> {
        let tab = self.tabs.iter().find(|t| t.id == tab_id)?;
        let SqlTabKind::TableData {
            source_id,
            filter_input,
            order_input,
            clause_completion,
            details,
            ..
        } = &tab.kind
        else {
            return None;
        };
        let popup = clause_completion.as_ref()?;
        let cols = details.as_deref().map(|d| d.columns.as_slice()).unwrap_or(&[]);
        if cols.is_empty() && popup.kind == TableClauseKind::OrderBy {
            return None;
        }
        let input = match popup.kind {
            TableClauseKind::Where => filter_input,
            TableClauseKind::OrderBy => order_input,
        };
        let state = input.read(cx);
        let text = state.value().to_string();
        let caret = state.cursor();
        let driver = self
            .source_by_id(source_id)
            .map(|s| s.driver)
            .unwrap_or(DbDriver::Mysql);
        let comp = aio_db::complete_table_clause(popup.kind, &text, caret, cols, driver);
        if comp.items.is_empty() {
            return None;
        }
        let selected = popup.selected_idx.min(comp.items.len() - 1);
        Some((popup.kind, selected, comp))
    }

    pub(super) fn accept_table_clause_completion(
        &mut self,
        tab_id: &str,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((kind, _, comp)) = self.table_clause_completion_for_tab(tab_id, cx) else {
            return;
        };
        let Some(item) = comp.items.get(index) else {
            return;
        };
        let insert = item.insert_text.clone();
        let replace_range = comp.replace_range;

        let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id) else {
            return;
        };
        let SqlTabKind::TableData {
            filter_input,
            order_input,
            clause_completion,
            suppress_clause_completion,
            ..
        } = &mut tab.kind
        else {
            return;
        };

        let input = match kind {
            TableClauseKind::Where => filter_input.clone(),
            TableClauseKind::OrderBy => order_input.clone(),
        };
        let cur = input.read(cx).value().to_string();
        let start = cur.floor_char_boundary(replace_range.start.min(cur.len()));
        let end = cur.floor_char_boundary(replace_range.end.min(cur.len()));
        let mut next = String::with_capacity(cur.len() + insert.len() + 2);
        next.push_str(&cur[..start]);
        next.push_str(&insert);
        // Append a trailing space after inserting a column in ORDER BY so typing ASC/DESC is 1 keystroke.
        let needs_space = kind == TableClauseKind::OrderBy
            && item.is_column
            && !cur[end..].starts_with(|c: char| c.is_whitespace() || c == ',');
        if needs_space {
            next.push(' ');
        }
        let new_caret_byte = next.len();
        next.push_str(&cur[end..]);
        let new_caret_utf16 = next[..new_caret_byte].encode_utf16().count() as u32;

        *suppress_clause_completion = true;
        *clause_completion = None;
        input.update(cx, |st, cx| {
            st.set_value(next, window, cx);
            st.set_cursor_position(Position::new(0, new_caret_utf16), window, cx);
            st.focus(window, cx);
        });
        self.defer_unsuppress_clause_completion(tab_id.to_owned(), cx);
        cx.notify();
    }

    pub(super) fn defer_unsuppress_clause_completion(
        &self,
        tab_id: String,
        cx: &mut Context<Self>,
    ) {
        let weak = cx.entity().downgrade();
        cx.defer(move |cx| {
            let _ = weak.update(cx, |this, _| {
                if let Some(tab) = this.tabs.iter_mut().find(|t| t.id == tab_id)
                    && let SqlTabKind::TableData {
                        suppress_clause_completion,
                        ..
                    } = &mut tab.kind
                {
                    *suppress_clause_completion = false;
                }
            });
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn handle_table_clause_key_down(
        &mut self,
        tab_id: &str,
        key: &str,
        ctrl: bool,
        alt: bool,
        shift: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<SqlKeyOutcome> {
        let focused_kind = self.tabs.iter().find_map(|t| {
            if t.id != tab_id {
                return None;
            }
            if let SqlTabKind::TableData {
                filter_input,
                order_input,
                ..
            } = &t.kind
            {
                if filter_input.read(cx).focus_handle(cx).is_focused(window) {
                    Some(TableClauseKind::Where)
                } else if order_input.read(cx).focus_handle(cx).is_focused(window) {
                    Some(TableClauseKind::OrderBy)
                } else {
                    None
                }
            } else {
                None
            }
        })?;

        // Ctrl+Space or Alt+/: manually open clause completion
        if (ctrl && !alt && !shift && key == "space") || (!ctrl && alt && !shift && key == "/") {
            if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id)
                && let SqlTabKind::TableData {
                    clause_completion, ..
                } = &mut tab.kind
            {
                *clause_completion = Some(TableClauseCompletionPopup {
                    kind: focused_kind,
                    selected_idx: 0,
                });
                cx.notify();
            }
            return Some(SqlKeyOutcome::Handled);
        }

        let (_, selected, comp) = self.table_clause_completion_for_tab(tab_id, cx)?;
        let len = comp.items.len();

        if !ctrl && !alt && !shift {
            match key {
                "down" => {
                    if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id)
                        && let SqlTabKind::TableData {
                            clause_completion: Some(popup),
                            ..
                        } = &mut tab.kind
                    {
                        popup.selected_idx = (selected + 1) % len;
                        cx.notify();
                    }
                    return Some(SqlKeyOutcome::Handled);
                }
                "up" => {
                    if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id)
                        && let SqlTabKind::TableData {
                            clause_completion: Some(popup),
                            ..
                        } = &mut tab.kind
                    {
                        popup.selected_idx = (selected + len - 1) % len;
                        cx.notify();
                    }
                    return Some(SqlKeyOutcome::Handled);
                }
                "tab" | "enter" => {
                    self.accept_table_clause_completion(tab_id, selected, window, cx);
                    return Some(SqlKeyOutcome::Handled);
                }
                "escape" => {
                    if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id)
                        && let SqlTabKind::TableData {
                            clause_completion, ..
                        } = &mut tab.kind
                    {
                        *clause_completion = None;
                        cx.notify();
                    }
                    return Some(SqlKeyOutcome::Handled);
                }
                _ => {}
            }
        }
        None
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

/// Splits comma/semicolon-separated tags, strips optional `#`, and deduplicates preserving order.
pub(super) fn append_tags(target: &mut Vec<String>, raw: &str) {
    crate::ui::append_unique_tags(target, raw);
}

pub(super) fn expand_tilde(path: &str) -> PathBuf {
    if let Some(rest) = path.strip_prefix("~/")
        && let Some(home) = dirs::home_dir()
    {
        return home.join(rest);
    }
    PathBuf::from(path)
}

/// Extracts a concise table name hint from a SQL statement (e.g. `SELECT * FROM db.users` -> `users`).
pub(super) fn extract_sql_table_hint(sql: &str) -> Option<String> {
    let tokens: Vec<&str> = sql
        .split(|c: char| c.is_whitespace() || matches!(c, '(' | ')' | ',' | ';'))
        .filter(|t| !t.is_empty())
        .collect();
    for pair in tokens.windows(2) {
        if pair[0].eq_ignore_ascii_case("from") {
            let raw = pair[1]
                .rsplit('.')
                .next()
                .unwrap_or(pair[1])
                .trim_matches(|c| matches!(c, '`' | '"' | '\'' | '[' | ']'));
            if !raw.is_empty()
                && raw
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
            {
                return Some(raw.to_owned());
            }
        }
    }
    None
}

pub(super) fn result_tab_title(stmt_no: usize, table_hint: Option<&str>) -> String {
    match table_hint {
        Some(t) => {
            let short: String = t.chars().take(18).collect();
            format!("结果 {stmt_no} · {short}")
        }
        None => format!("结果 {stmt_no}"),
    }
}

pub(super) fn sql_log_snippet(sql: &str) -> String {
    let flat: String = sql.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut chars = flat.chars();
    let preview: String = chars.by_ref().take(72).collect();
    if chars.next().is_some() {
        format!("{preview}…")
    } else {
        preview
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_table_hint_and_formats_result_tab_titles() {
        assert_eq!(
            extract_sql_table_hint("SELECT * FROM `ai_platform`.`sys_user` WHERE id = 1"),
            Some("sys_user".to_owned())
        );
        assert_eq!(
            extract_sql_table_hint("SELECT id FROM orders LIMIT 20;"),
            Some("orders".to_owned())
        );
        assert_eq!(extract_sql_table_hint("SHOW TABLES"), None);
        assert_eq!(
            result_tab_title(1, Some("sys_user")),
            "结果 1 · sys_user"
        );
        assert_eq!(result_tab_title(2, None), "结果 2");
    }
}
