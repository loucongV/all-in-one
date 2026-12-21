//! SQL console execution, cancellation, history drawer, manual transactions,
//! table data browser, DDL viewer, and result copy/export workflows.

use std::rc::Rc;
use std::sync::Arc;

use aio_db::ide_core::CancellationToken;
use aio_db::ide_db::{DbColor, QueryResult, SortKey};
use aio_db::{DbKernel, SqlRisk, classify_sql_risk, export};
use gpui::{AppContext as _, ClipboardItem, Context, EntityInputHandler as _, Window};
use gpui_base::input::{EditorState, InputHighlighter, InputHighlighterFactory};
use gpui_component::input::{InputEvent, InputState};
use gpui_component::table::{ColumnSort, TableEvent, TableState};
use uuid::Uuid;

use super::grid::{RemoteSortHandler, SqlResultTableDelegate};
use super::highlight::SqlInputHighlighter;
use super::{
    BottomPaneTab, ConsoleResultSet, HistoryDrawerState, ResultCopyFormat, SqlOverlay, SqlTab,
    SqlTabKind, SqlWorkbenchView, extract_sql_table_hint, result_tab_title, sql_log_snippet,
};

impl SqlWorkbenchView {
    pub fn run_active_console(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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

        let (full_text, selected_text) = match &tab.kind {
            SqlTabKind::Console { editor, .. } => {
                let editor = editor.clone();
                editor.update(cx, |st, cx| {
                    let full = st.value().to_string();
                    let sel = st.selected_text_range(false, window, cx).and_then(|r| {
                        let s = r.range.start.min(full.len());
                        let e = r.range.end.min(full.len());
                        (e > s).then(|| full[s..e].to_owned())
                    });
                    (full, sel)
                })
            }
            _ => return,
        };

        // Run selection when highlighted; otherwise run all statements in the console.
        let sql_to_run = match selected_text {
            Some(sel) if !sel.trim().is_empty() => sel,
            _ => full_text,
        };
        let statements: Vec<String> = DbKernel::split_statements(&sql_to_run, source.driver)
            .into_iter()
            .map(|s| s.text)
            .collect();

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
                    let mut collected: Vec<(usize, String, QueryResult)> = Vec::new();
                    let mut logs: Vec<String> = Vec::new();
                    let mut first_error: Option<String> = None;

                    for (idx, stmt) in statements.iter().enumerate() {
                        let stmt_no = idx + 1;
                        let snippet = sql_log_snippet(stmt);
                        match kernel
                            .manager()
                            .execute(&target_id, stmt, max_rows, &cancel)
                            .await
                        {
                            Ok(r) => {
                                if let Some(aff) = r.affected {
                                    logs.push(format!(
                                        "#{stmt_no} 影响 {} 行 ({:.1} ms) — {snippet}",
                                        aff as i64, r.elapsed_ms
                                    ));
                                } else {
                                    logs.push(format!(
                                        "#{stmt_no} 返回 {} 行{} ({:.1} ms) — {snippet}",
                                        r.rows.len(),
                                        if r.has_more { "+" } else { "" },
                                        r.elapsed_ms
                                    ));
                                }
                                if !r.columns.is_empty() {
                                    collected.push((stmt_no, stmt.clone(), r));
                                }
                            }
                            Err(err) => {
                                logs.push(format!("#{stmt_no} 执行失败: {} — {snippet}", err.message));
                                first_error = Some(format!("语句 #{stmt_no} 失败: {}", err.message));
                                break;
                            }
                        }
                    }

                    (collected, logs, first_error)
                })
                .await;

            let _ = this.update_in(cx, |view, window, cx| {
                // Auto-reveal result panel when a query finishes.
                if view.store.result_collapsed {
                    view.store.result_collapsed = false;
                }

                // Pre-build independent TableState + cell-selection subscription for each result set.
                let (built_sets, logs, first_error) = match res {
                    Ok((collected, logs, first_error)) => {
                        let mut sets = Vec::with_capacity(collected.len());
                        for (stmt_no, sql, qr) in collected {
                            let result_id = Uuid::new_v4().to_string();
                            let table_hint = extract_sql_table_hint(&sql);
                            let title = result_tab_title(stmt_no, table_hint.as_deref());
                            let delegate = SqlResultTableDelegate::from_result(&qr, 0, None);
                            let table = cx.new(|cx| {
                                TableState::new(delegate, window, cx)
                                    .cell_selectable(true)
                                    .row_selectable(true)
                            });
                            let tid_sub = tab_id.clone();
                            let rid_sub = result_id.clone();
                            let table_sub = cx.subscribe(
                                &table,
                                move |this, _, ev: &TableEvent, cx| match ev {
                                    TableEvent::SelectCell(r, c) => {
                                        if let Some(tab) =
                                            this.tabs.iter_mut().find(|t| t.id == tid_sub)
                                            && let SqlTabKind::Console { result_sets, .. } =
                                                &mut tab.kind
                                            && let Some(rs) =
                                                result_sets.iter_mut().find(|s| s.id == rid_sub)
                                        {
                                            rs.selected_cell = Some((*r, *c));
                                            cx.notify();
                                        }
                                    }
                                    TableEvent::SelectRow(r) => {
                                        if let Some(tab) =
                                            this.tabs.iter_mut().find(|t| t.id == tid_sub)
                                            && let SqlTabKind::Console { result_sets, .. } =
                                                &mut tab.kind
                                            && let Some(rs) =
                                                result_sets.iter_mut().find(|s| s.id == rid_sub)
                                        {
                                            rs.selected_cell = Some((*r, 1));
                                            cx.notify();
                                        }
                                    }
                                    _ => {}
                                },
                            );
                            sets.push(ConsoleResultSet {
                                id: result_id,
                                title,
                                table_hint,
                                sql,
                                result: qr,
                                table,
                                selected_cell: None,
                                _table_sub: table_sub,
                            });
                        }
                        (sets, logs, first_error)
                    }
                    Err(err) => (
                        Vec::new(),
                        Vec::new(),
                        Some(format!("执行任务异常: {err}")),
                    ),
                };

                let Some(tab) = view.tabs.iter_mut().find(|t| t.id == tab_id) else {
                    return;
                };
                tab.running = false;
                tab.cancel = None;
                let sid_done = tab.source_id.clone();
                if first_error.is_none()
                    && let Some(sid) = sid_done.clone()
                {
                    view.connected_sources.insert(sid);
                }

                if let SqlTabKind::Console {
                    result_sets,
                    messages,
                    last_message,
                    last_error,
                    bottom_tab,
                    ..
                } = &mut tab.kind
                {
                    let has_results = !built_sets.is_empty();
                    let total_summary = if logs.is_empty() {
                        None
                    } else if logs.len() == 1 {
                        Some(logs[0].clone())
                    } else {
                        Some(format!(
                            "已执行 {} 条语句 · {} 个结果集",
                            logs.len(),
                            built_sets.len()
                        ))
                    };

                    *result_sets = built_sets;
                    *messages = logs;
                    *last_message = total_summary;
                    *last_error = first_error.clone();
                    *bottom_tab = if first_error.is_some() || !has_results {
                        BottomPaneTab::Message
                    } else {
                        BottomPaneTab::Result(0)
                    };
                }
                if view.history_drawer.is_some() {
                    view.refresh_history_drawer(sid_done, window, cx);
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

    pub fn toggle_history_drawer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.history_drawer.is_some() {
            self.history_drawer = None;
            cx.notify();
            return;
        }
        let sid = self
            .active_tab()
            .and_then(|t| t.source_id.clone())
            .or_else(|| self.sources.first().map(|s| s.id.clone()));
        if sid.is_none() {
            self.set_transient_notice("请先创建一个数据源", 3, cx);
            cx.notify();
            return;
        }
        self.f_history_filter
            .update(cx, |s, cx| s.set_value("", window, cx));
        self.refresh_history_drawer(sid, window, cx);
    }

    pub fn refresh_history_drawer(
        &mut self,
        source_id: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(source_id) = source_id
            .or_else(|| self.active_tab().and_then(|t| t.source_id.clone()))
            .or_else(|| self.sources.first().map(|s| s.id.clone()))
        else {
            return;
        };
        let source_name = self
            .source_by_id(&source_id)
            .map(|s| s.name.clone())
            .unwrap_or_else(|| source_id.clone());

        let prev_entries = self
            .history_drawer
            .as_ref()
            .filter(|h| h.source_id == source_id)
            .map(|h| h.entries.clone())
            .unwrap_or_default();
        self.history_drawer = Some(HistoryDrawerState {
            source_id: source_id.clone(),
            source_name: source_name.clone(),
            entries: prev_entries,
            loading: true,
        });
        cx.notify();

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
                if let Some(drawer) = &mut view.history_drawer
                    && drawer.source_id == source_id
                {
                    drawer.entries = entries;
                    drawer.loading = false;
                    cx.notify();
                }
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
                            *last_result = Some(Box::new(page.result));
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

    pub fn copy_active_result(&mut self, fmt: ResultCopyFormat, cx: &mut Context<Self>) {
        let Some(tab) = self.active_tab() else {
            return;
        };
        let (result, table, selected_cell, table_hint) = match &tab.kind {
            SqlTabKind::Console {
                result_sets,
                bottom_tab,
                ..
            } => {
                let active_rs = match bottom_tab {
                    BottomPaneTab::Result(ix) => result_sets.get(*ix).or_else(|| result_sets.first()),
                    _ => result_sets.first(),
                };
                let Some(rs) = active_rs else {
                    self.set_transient_notice("当前结果为空，无可复制内容", 3, cx);
                    cx.notify();
                    return;
                };
                (
                    Some(&rs.result),
                    &rs.table,
                    rs.selected_cell,
                    rs.table_hint.as_deref().unwrap_or("query_result"),
                )
            }
            SqlTabKind::TableData {
                last_result,
                table,
                selected_cell,
                table_name,
                ..
            } => (
                last_result.as_deref(),
                table,
                *selected_cell,
                table_name.as_str(),
            ),
            SqlTabKind::Ddl { .. } | SqlTabKind::RedisBrowser(_) => return,
        };

        let text = match fmt {
            ResultCopyFormat::Cell => {
                let Some((r, c)) = selected_cell else {
                    self.set_transient_notice("请先点击结果集中的单元格", 3, cx);
                    cx.notify();
                    return;
                };
                table.read(cx).delegate().cell_text(r, c).unwrap_or_default()
            }
            ResultCopyFormat::RowTsv => {
                let Some((r, _)) = selected_cell else {
                    self.set_transient_notice("请先点击结果集中的一行", 3, cx);
                    cx.notify();
                    return;
                };
                table.read(cx).delegate().row_tsv(r).unwrap_or_default()
            }
            ResultCopyFormat::Csv => result.map(export::to_csv).unwrap_or_default(),
            ResultCopyFormat::Json => result.map(export::to_json).unwrap_or_default(),
            ResultCopyFormat::SqlInsert => result
                .map(|r| export::to_sql_inserts(table_hint, r))
                .unwrap_or_default(),
        };

        if text.is_empty() {
            self.set_transient_notice("当前结果为空，无可复制内容", 3, cx);
            cx.notify();
            return;
        }
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.set_transient_notice(fmt.copied_notice(), 3, cx);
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

}
