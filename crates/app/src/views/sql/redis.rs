//! Redis Workbench tab actions & rendering (Standalone & Cluster):
//! `SCAN` prefix key tree, typed value viewer/editor, TTL editor, and interactive CLI console.

use std::collections::HashSet;
use std::sync::Arc;

use aio_db::{
    RedisCommandOutput, RedisDeployMode, RedisKeyDetail, RedisKeySummary, RedisKeyTreeNode,
    RedisValue, build_key_tree,
};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, AppContext as _, ClipboardItem, Context, Entity, InteractiveElement, IntoElement,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, Subscription, Window, div, px,
};
use gpui_base::input::EditorState;
use gpui_component::Sizable as _;
use gpui_component::input::{Editor, Input, InputEvent, InputState};

use super::{SqlTab, SqlTabKind, SqlWorkbenchView};
use crate::theme::{
    ACCENT_AMBER, ACCENT_AMBER_BG, ACCENT_BLUE, ACCENT_BLUE_BG, ACCENT_GREEN, ACCENT_GREEN_BG,
    ACCENT_RED, ACCENT_RED_BG, BG_ACTIVE, BG_CARD, BG_CHROME, BG_HOVER, BG_INPUT, BG_PANEL,
    BORDER_STRONG, BORDER_SUBTLE, EDITOR_BG, IconName, SYN_ANNOTATION, SYN_FUNCTION, SYN_KEYWORD,
    SYN_NUMBER, SYN_PROPERTY, SYN_STRING, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, c, icon, tip,
};

pub struct RedisBrowserState {
    pub source_id: String,
    pub db: u8,
    pub pattern_input: Entity<InputState>,
    pub ttl_input: Entity<InputState>,
    pub value_editor: Entity<EditorState>,
    pub cli_input: Entity<InputState>,
    pub new_key_input: Entity<InputState>,
    pub new_val_input: Entity<InputState>,
    pub creating_key: bool,
    pub keys: Vec<RedisKeySummary>,
    pub cached_tree: Vec<RedisKeyTreeNode>,
    pub next_cursor: u64,
    pub scan_done: bool,
    pub expanded_prefixes: HashSet<String>,
    pub selected_key: Option<String>,
    pub detail: Option<RedisKeyDetail>,
    pub cli_history: Vec<RedisCommandOutput>,
    pub show_cli: bool,
    pub last_error: Option<String>,
    pub _subs: Vec<Subscription>,
}

impl RedisBrowserState {
    pub fn rebuild_key_tree(&mut self) {
        self.cached_tree = build_key_tree(&self.keys);
    }
}

impl SqlWorkbenchView {
    pub fn open_redis_tab(
        &mut self,
        source_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(src) = self.redis_source_by_id(&source_id).cloned() else {
            return;
        };
        let tab_id = format!("redis:{source_id}");
        if self.tabs.iter().any(|t| t.id == tab_id) {
            self.active_tab_id = Some(tab_id);
            cx.notify();
            return;
        }

        let pattern_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("SCAN 匹配模式，例如 user:*（回车扫描）")
                .default_value("*")
        });
        let ttl_input = cx.new(|cx| InputState::new(window, cx).placeholder("-1 永不过期"));
        let value_editor = cx.new(|cx| {
            EditorState::new(window, cx)
                .line_number(true)
                .searchable(true)
                .soft_wrap(true)
        });
        let cli_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("输入 Redis 命令，例如 GET mykey / INFO / CLUSTER INFO（回车执行）")
        });
        let new_key_input = cx.new(|cx| InputState::new(window, cx).placeholder("新 Key 名称"));
        let new_val_input = cx.new(|cx| InputState::new(window, cx).placeholder("字符串值"));

        let tid_scan = tab_id.clone();
        let sub_pat = cx.subscribe_in(
            &pattern_input,
            window,
            move |this, _, ev: &InputEvent, window, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    this.redis_scan(tid_scan.clone(), true, window, cx);
                }
            },
        );
        let tid_cli = tab_id.clone();
        let sub_cli = cx.subscribe_in(
            &cli_input,
            window,
            move |this, _, ev: &InputEvent, window, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    this.redis_exec_cli(tid_cli.clone(), window, cx);
                }
            },
        );

        let initial_db = src.db;
        self.tabs.push(SqlTab {
            id: tab_id.clone(),
            title: src.name,
            source_id: Some(source_id.clone()),
            database: Some(format!("db{initial_db}")),
            running: false,
            request_seq: 0,
            cancel: None,
            kind: SqlTabKind::RedisBrowser(Box::new(RedisBrowserState {
                source_id,
                db: initial_db,
                pattern_input,
                ttl_input,
                value_editor,
                cli_input,
                new_key_input,
                new_val_input,
                creating_key: false,
                keys: Vec::new(),
                cached_tree: Vec::new(),
                next_cursor: 0,
                scan_done: false,
                expanded_prefixes: HashSet::new(),
                selected_key: None,
                detail: None,
                cli_history: Vec::new(),
                show_cli: true,
                last_error: None,
                _subs: vec![sub_pat, sub_cli],
            })),
        });
        self.active_tab_id = Some(tab_id.clone());
        self.redis_scan(tab_id, true, window, cx);
        cx.notify();
    }

    pub fn redis_scan(
        &mut self,
        tab_id: String,
        reset: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((source_id, db, pattern, cursor)) = self.tabs.iter_mut().find_map(|t| {
            if t.id != tab_id {
                return None;
            }
            let SqlTabKind::RedisBrowser(rb) = &mut t.kind else {
                return None;
            };
            t.running = true;
            rb.last_error = None;
            let cursor = if reset { 0 } else { rb.next_cursor };
            let pat = rb.pattern_input.read(cx).value().trim().to_owned();
            Some((rb.source_id.clone(), rb.db, pat, cursor))
        }) else {
            return;
        };

        let Some(source) = self.redis_source_by_id(&source_id).cloned() else {
            return;
        };
        let kernel = Arc::clone(&self.kernel);
        let runtime = self.runtime.clone();
        let sid = source_id.clone();
        cx.notify();

        cx.spawn_in(window, async move |this, cx| {
            let res = runtime
                .spawn(async move {
                    let pw = kernel
                        .secrets()
                        .load(&sid)
                        .ok()
                        .flatten()
                        .map(|s| s.to_string());
                    kernel
                        .redis()
                        .scan_keys(&source, pw.as_deref(), Some(db), &pattern, cursor, 200)
                        .await
                })
                .await;

            let _ = this.update(cx, |view, cx| {
                let Some(tab) = view.tabs.iter_mut().find(|t| t.id == tab_id) else {
                    return;
                };
                tab.running = false;
                if let SqlTabKind::RedisBrowser(rb) = &mut tab.kind {
                    match res {
                        Ok(Ok(page)) => {
                            view.connected_sources.insert(source_id.clone());
                            view.source_errors.remove(&source_id);
                            if reset {
                                rb.keys = page.keys;
                            } else {
                                let existing: HashSet<String> =
                                    rb.keys.iter().map(|k| k.key.clone()).collect();
                                for item in page.keys {
                                    if !existing.contains(&item.key) {
                                        rb.keys.push(item);
                                    }
                                }
                                rb.keys.sort_by(|a, b| a.key.cmp(&b.key));
                            }
                            rb.rebuild_key_tree();
                            rb.next_cursor = page.next_cursor;
                            rb.scan_done = page.done;
                        }
                        Ok(Err(err)) => {
                            rb.last_error = Some(err.to_string());
                        }
                        Err(err) => {
                            rb.last_error = Some(format!("SCAN 异常: {err}"));
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn redis_load_key(
        &mut self,
        tab_id: String,
        key: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((source_id, db)) = self.tabs.iter_mut().find_map(|t| {
            if t.id != tab_id {
                return None;
            }
            let SqlTabKind::RedisBrowser(rb) = &mut t.kind else {
                return None;
            };
            rb.selected_key = Some(key.clone());
            rb.last_error = None;
            Some((rb.source_id.clone(), rb.db))
        }) else {
            return;
        };

        let Some(source) = self.redis_source_by_id(&source_id).cloned() else {
            return;
        };
        let kernel = Arc::clone(&self.kernel);
        let runtime = self.runtime.clone();
        let sid = source_id.clone();
        let k = key.clone();
        cx.notify();

        cx.spawn_in(window, async move |this, cx| {
            let res = runtime
                .spawn(async move {
                    let pw = kernel
                        .secrets()
                        .load(&sid)
                        .ok()
                        .flatten()
                        .map(|s| s.to_string());
                    kernel
                        .redis()
                        .get_key_detail(&source, pw.as_deref(), Some(db), &k)
                        .await
                })
                .await;

            let _ = this.update_in(cx, |view, window, cx| {
                let Some(tab) = view.tabs.iter_mut().find(|t| t.id == tab_id) else {
                    return;
                };
                if let SqlTabKind::RedisBrowser(rb) = &mut tab.kind {
                    match res {
                        Ok(Ok(detail)) => {
                            let ttl_str = detail.ttl_secs.to_string();
                            rb.ttl_input
                                .update(cx, |st, cx| st.set_value(ttl_str, window, cx));
                            if let RedisValue::String(ref raw) = detail.value {
                                let formatted = serde_json::from_str::<serde_json::Value>(raw)
                                    .ok()
                                    .and_then(|v| serde_json::to_string_pretty(&v).ok())
                                    .unwrap_or_else(|| raw.clone());
                                rb.value_editor
                                    .update(cx, |st, cx| st.set_value(formatted, window, cx));
                            }
                            rb.detail = Some(detail);
                        }
                        Ok(Err(err)) => {
                            rb.last_error = Some(err.to_string());
                        }
                        Err(err) => {
                            rb.last_error = Some(format!("读取 Key 失败: {err}"));
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn redis_save_string(
        &mut self,
        tab_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((source_id, db, key, val, ttl)) = self.tabs.iter().find_map(|t| {
            if t.id != tab_id {
                return None;
            }
            let SqlTabKind::RedisBrowser(rb) = &t.kind else {
                return None;
            };
            let key = rb.selected_key.clone()?;
            let val = rb.value_editor.read(cx).value().to_string();
            let ttl = rb.ttl_input.read(cx).value().trim().parse::<i64>().ok();
            Some((rb.source_id.clone(), rb.db, key, val, ttl))
        }) else {
            return;
        };
        let Some(source) = self.redis_source_by_id(&source_id).cloned() else {
            return;
        };
        let kernel = Arc::clone(&self.kernel);
        let runtime = self.runtime.clone();
        let sid = source_id.clone();

        cx.spawn_in(window, async move |this, cx| {
            let res = runtime
                .spawn(async move {
                    let pw = kernel
                        .secrets()
                        .load(&sid)
                        .ok()
                        .flatten()
                        .map(|s| s.to_string());
                    kernel
                        .redis()
                        .set_string(&source, pw.as_deref(), Some(db), &key, &val, ttl)
                        .await
                })
                .await;
            let _ = this.update(cx, |view, cx| match res {
                Ok(Ok(())) => {
                    view.set_transient_notice("已保存 Redis String 值", 3, cx);
                    cx.notify();
                }
                Ok(Err(err)) => {
                    view.set_notice(err.to_string(), true);
                    cx.notify();
                }
                Err(err) => {
                    view.set_notice(format!("保存异常: {err}"), true);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn redis_update_ttl(
        &mut self,
        tab_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((source_id, db, key, ttl_raw)) = self.tabs.iter().find_map(|t| {
            if t.id != tab_id {
                return None;
            }
            let SqlTabKind::RedisBrowser(rb) = &t.kind else {
                return None;
            };
            let key = rb.selected_key.clone()?;
            let ttl_raw = rb.ttl_input.read(cx).value().trim().to_owned();
            Some((rb.source_id.clone(), rb.db, key, ttl_raw))
        }) else {
            return;
        };
        let Ok(ttl_secs) = ttl_raw.parse::<i64>() else {
            self.set_notice("TTL 必须为整数（-1 表示永不过期）", true);
            cx.notify();
            return;
        };
        let Some(source) = self.redis_source_by_id(&source_id).cloned() else {
            return;
        };
        let kernel = Arc::clone(&self.kernel);
        let runtime = self.runtime.clone();
        let sid = source_id.clone();
        let k = key.clone();

        cx.spawn_in(window, async move |this, cx| {
            let res = runtime
                .spawn(async move {
                    let pw = kernel
                        .secrets()
                        .load(&sid)
                        .ok()
                        .flatten()
                        .map(|s| s.to_string());
                    kernel
                        .redis()
                        .set_ttl(&source, pw.as_deref(), Some(db), &k, ttl_secs)
                        .await
                })
                .await;
            let _ = this.update_in(cx, |view, window, cx| match res {
                Ok(Ok(())) => {
                    view.set_transient_notice("已更新 TTL", 3, cx);
                    view.redis_load_key(tab_id, key, window, cx);
                }
                Ok(Err(err)) => {
                    view.set_notice(err.to_string(), true);
                    cx.notify();
                }
                Err(err) => {
                    view.set_notice(format!("修改 TTL 异常: {err}"), true);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn redis_delete_selected_key(
        &mut self,
        tab_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((source_id, db, key)) = self.tabs.iter().find_map(|t| {
            if t.id != tab_id {
                return None;
            }
            let SqlTabKind::RedisBrowser(rb) = &t.kind else {
                return None;
            };
            Some((rb.source_id.clone(), rb.db, rb.selected_key.clone()?))
        }) else {
            return;
        };
        let Some(source) = self.redis_source_by_id(&source_id).cloned() else {
            return;
        };
        let kernel = Arc::clone(&self.kernel);
        let runtime = self.runtime.clone();
        let sid = source_id.clone();
        let k = key.clone();

        cx.spawn_in(window, async move |this, cx| {
            let res = runtime
                .spawn(async move {
                    let pw = kernel
                        .secrets()
                        .load(&sid)
                        .ok()
                        .flatten()
                        .map(|s| s.to_string());
                    kernel
                        .redis()
                        .delete_key(&source, pw.as_deref(), Some(db), &k)
                        .await
                })
                .await;
            let _ = this.update(cx, |view, cx| match res {
                Ok(Ok(())) => {
                    if let Some(t) = view.tabs.iter_mut().find(|t| t.id == tab_id)
                        && let SqlTabKind::RedisBrowser(rb) = &mut t.kind
                    {
                        rb.keys.retain(|item| item.key != key);
                        rb.rebuild_key_tree();
                        rb.selected_key = None;
                        rb.detail = None;
                    }
                    view.set_transient_notice(format!("已删除 Key: {key}"), 3, cx);
                    cx.notify();
                }
                Ok(Err(err)) => {
                    view.set_notice(err.to_string(), true);
                    cx.notify();
                }
                Err(err) => {
                    view.set_notice(format!("删除异常: {err}"), true);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn redis_create_key(
        &mut self,
        tab_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((source_id, db, key, val)) = self.tabs.iter().find_map(|t| {
            if t.id != tab_id {
                return None;
            }
            let SqlTabKind::RedisBrowser(rb) = &t.kind else {
                return None;
            };
            let k = rb.new_key_input.read(cx).value().trim().to_owned();
            let v = rb.new_val_input.read(cx).value().to_string();
            Some((rb.source_id.clone(), rb.db, k, v))
        }) else {
            return;
        };
        if key.is_empty() {
            self.set_notice("请输入新 Key 名称", true);
            cx.notify();
            return;
        }
        let Some(source) = self.redis_source_by_id(&source_id).cloned() else {
            return;
        };
        let kernel = Arc::clone(&self.kernel);
        let runtime = self.runtime.clone();
        let sid = source_id.clone();
        let k = key.clone();

        cx.spawn_in(window, async move |this, cx| {
            let res = runtime
                .spawn(async move {
                    let pw = kernel
                        .secrets()
                        .load(&sid)
                        .ok()
                        .flatten()
                        .map(|s| s.to_string());
                    kernel
                        .redis()
                        .set_string(&source, pw.as_deref(), Some(db), &k, &val, None)
                        .await
                })
                .await;
            let _ = this.update_in(cx, |view, window, cx| match res {
                Ok(Ok(())) => {
                    if let Some(t) = view.tabs.iter_mut().find(|t| t.id == tab_id)
                        && let SqlTabKind::RedisBrowser(rb) = &mut t.kind
                    {
                        rb.creating_key = false;
                        rb.new_key_input
                            .update(cx, |st, cx| st.set_value("", window, cx));
                        rb.new_val_input
                            .update(cx, |st, cx| st.set_value("", window, cx));
                    }
                    view.set_transient_notice(format!("已创建 Key: {key}"), 3, cx);
                    view.redis_scan(tab_id.clone(), true, window, cx);
                    view.redis_load_key(tab_id, key, window, cx);
                }
                Ok(Err(err)) => {
                    view.set_notice(err.to_string(), true);
                    cx.notify();
                }
                Err(err) => {
                    view.set_notice(format!("创建 Key 异常: {err}"), true);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn redis_exec_cli(
        &mut self,
        tab_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((source_id, db, cmd_line)) = self.tabs.iter().find_map(|t| {
            if t.id != tab_id {
                return None;
            }
            let SqlTabKind::RedisBrowser(rb) = &t.kind else {
                return None;
            };
            let line = rb.cli_input.read(cx).value().trim().to_owned();
            Some((rb.source_id.clone(), rb.db, line))
        }) else {
            return;
        };
        if cmd_line.is_empty() {
            return;
        }
        let Some(source) = self.redis_source_by_id(&source_id).cloned() else {
            return;
        };
        if let Some(t) = self.tabs.iter_mut().find(|t| t.id == tab_id)
            && let SqlTabKind::RedisBrowser(rb) = &mut t.kind
        {
            rb.cli_input
                .update(cx, |st, cx| st.set_value("", window, cx));
        }

        let kernel = Arc::clone(&self.kernel);
        let runtime = self.runtime.clone();
        let sid = source_id.clone();

        cx.spawn_in(window, async move |this, cx| {
            let res = runtime
                .spawn(async move {
                    let pw = kernel
                        .secrets()
                        .load(&sid)
                        .ok()
                        .flatten()
                        .map(|s| s.to_string());
                    kernel
                        .redis()
                        .exec_command(&source, pw.as_deref(), Some(db), &cmd_line)
                        .await
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                if let Some(t) = view.tabs.iter_mut().find(|t| t.id == tab_id)
                    && let SqlTabKind::RedisBrowser(rb) = &mut t.kind
                {
                    match res {
                        Ok(Ok(out)) => {
                            rb.cli_history.push(out);
                            if rb.cli_history.len() > 80 {
                                rb.cli_history.remove(0);
                            }
                        }
                        Ok(Err(err)) => {
                            rb.cli_history.push(RedisCommandOutput {
                                command: "ERR".into(),
                                output: err.to_string(),
                                elapsed_ms: 0.0,
                            });
                        }
                        Err(err) => {
                            rb.cli_history.push(RedisCommandOutput {
                                command: "ERR".into(),
                                output: err.to_string(),
                                elapsed_ms: 0.0,
                            });
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn render_redis_tab(
        &self,
        tab_id: &str,
        rb: &RedisBrowserState,
        running: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let source = self.redis_source_by_id(&rb.source_id);
        let is_cluster = source.is_some_and(|s| s.mode == RedisDeployMode::Cluster);
        let read_only = source.is_some_and(|s| s.read_only);
        let tid_scan = tab_id.to_owned();
        let tid_more = tab_id.to_owned();
        let tid_db = tab_id.to_owned();
        let tid_new = tab_id.to_owned();
        let tid_create = tab_id.to_owned();
        let tid_cli_toggle = tab_id.to_owned();
        let tid_cli_run = tab_id.to_owned();
        let tid_save = tab_id.to_owned();
        let tid_ttl = tab_id.to_owned();
        let tid_del = tab_id.to_owned();
        let next_db = (rb.db + 1) % 16;

        let mut tree_elements = Vec::new();
        self.render_redis_tree_nodes(tab_id, rb, &rb.cached_tree, 0, &mut tree_elements, cx);

        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            // Top toolbar (36px — pixel-aligned with left filter bar)
            .child(
                div()
                    .h(px(36.0))
                    .px_2p5()
                    .flex_shrink_0()
                    .bg(c(EDITOR_BG))
                    .border_b_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .w(px(220.0))
                            .h(px(24.0))
                            .px_2()
                            .rounded(px(5.0))
                            .bg(c(BG_INPUT))
                            .border_1()
                            .border_color(c(BORDER_SUBTLE))
                            .flex()
                            .items_center()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(Input::new(&rb.pattern_input).xsmall().appearance(false)),
                            ),
                    )
                    .child(
                        div()
                            .id("redis-btn-scan")
                            .h(px(24.0))
                            .px_2()
                            .rounded_sm()
                            .cursor_pointer()
                            .bg(c(BG_CARD))
                            .hover(|s| s.bg(c(BG_HOVER)))
                            .flex()
                            .items_center()
                            .gap_1()
                            .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                            .text_color(c(TEXT_PRIMARY))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.redis_scan(tid_scan.clone(), true, window, cx);
                            }))
                            .child(icon(IconName::RefreshCw, 11.5))
                            .child(if running { "扫描中..." } else { "SCAN" }),
                    )
                    .when(!is_cluster, |d| {
                        d.child(
                            div()
                                .id("redis-btn-db")
                                .h(px(24.0))
                                .px_2()
                                .rounded_sm()
                                .cursor_pointer()
                                .bg(c(BG_CARD))
                                .border_1()
                                .border_color(c(BORDER_SUBTLE))
                                .hover(|s| s.bg(c(BG_HOVER)))
                                .tooltip(tip("点击切换逻辑库 db0–db15"))
                                .flex()
                                .items_center()
                                .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                                .text_color(c(SYN_NUMBER))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    if let Some(t) =
                                        this.tabs.iter_mut().find(|t| t.id == tid_db)
                                        && let SqlTabKind::RedisBrowser(rb) = &mut t.kind
                                    {
                                        rb.db = next_db;
                                        t.database = Some(format!("db{next_db}"));
                                    }
                                    this.redis_scan(tid_db.clone(), true, window, cx);
                                }))
                                .child(format!("db{}", rb.db)),
                        )
                    })
                    .when(is_cluster, |d| {
                        d.child(
                            div()
                                .px_1p5()
                                .py(px(1.5))
                                .rounded_sm()
                                .bg(c(ACCENT_AMBER_BG))
                                .text_size(crate::theme::text_micro())
                                .text_color(c(ACCENT_AMBER))
                                .child("Cluster"),
                        )
                    })
                    .when(!read_only, |d| {
                        d.child(
                            div()
                                .id("redis-btn-new-key")
                                .h(px(24.0))
                                .px_2()
                                .rounded_sm()
                                .cursor_pointer()
                                .bg(c(ACCENT_BLUE_BG))
                                .hover(|s| s.bg(c(BG_HOVER)))
                                .flex()
                                .items_center()
                                .gap_1()
                                .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                                .text_color(c(ACCENT_BLUE))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(t) =
                                        this.tabs.iter_mut().find(|t| t.id == tid_new)
                                        && let SqlTabKind::RedisBrowser(rb) = &mut t.kind
                                    {
                                        rb.creating_key = !rb.creating_key;
                                        cx.notify();
                                    }
                                }))
                                .child(icon(IconName::Plus, 11.5))
                                .child("新建 Key"),
                        )
                    })
                    .child(div().flex_1())
                    .child(
                        div()
                            .text_size(crate::theme::text_caption())
                            .text_color(c(TEXT_MUTED))
                            .child(format!("已扫描 {} 个 Key", rb.keys.len())),
                    )
                    .child(
                        div()
                            .id("redis-btn-toggle-cli")
                            .h(px(24.0))
                            .px_2()
                            .rounded_sm()
                            .cursor_pointer()
                            .bg(if rb.show_cli {
                                c(BG_ACTIVE)
                            } else {
                                c(BG_CARD)
                            })
                            .hover(|s| s.bg(c(BG_HOVER)))
                            .flex()
                            .items_center()
                            .gap_1()
                            .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                            .text_color(c(TEXT_SECONDARY))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(t) =
                                    this.tabs.iter_mut().find(|t| t.id == tid_cli_toggle)
                                    && let SqlTabKind::RedisBrowser(rb) = &mut t.kind
                                {
                                    rb.show_cli = !rb.show_cli;
                                    cx.notify();
                                }
                            }))
                            .child(icon(IconName::Terminal, 11.5))
                            .child("CLI"),
                    ),
            )
            // Inline create-key bar when toggled
            .when(rb.creating_key, |d| {
                d.child(
                    div()
                        .px_2p5()
                        .py_1p5()
                        .bg(c(BG_CARD))
                        .border_b_1()
                        .border_color(c(BORDER_SUBTLE))
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .w(px(200.0))
                                .h(px(24.0))
                                .px_2()
                                .rounded(px(5.0))
                                .bg(c(BG_INPUT))
                                .border_1()
                                .border_color(c(BORDER_SUBTLE))
                                .flex()
                                .items_center()
                                .child(
                                    div().flex_1().min_w_0().child(
                                        Input::new(&rb.new_key_input).xsmall().appearance(false),
                                    ),
                                ),
                        )
                        .child(
                            div()
                                .flex_1()
                                .h(px(24.0))
                                .px_2()
                                .rounded(px(5.0))
                                .bg(c(BG_INPUT))
                                .border_1()
                                .border_color(c(BORDER_SUBTLE))
                                .flex()
                                .items_center()
                                .child(
                                    div().flex_1().min_w_0().child(
                                        Input::new(&rb.new_val_input).xsmall().appearance(false),
                                    ),
                                ),
                        )
                        .child(
                            div()
                                .id("redis-create-confirm")
                                .h(px(24.0))
                                .px_2p5()
                                .rounded_sm()
                                .cursor_pointer()
                                .bg(c(ACCENT_GREEN_BG))
                                .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                                .text_color(c(ACCENT_GREEN))
                                .flex()
                                .items_center()
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.redis_create_key(tid_create.clone(), window, cx);
                                }))
                                .child("写入"),
                        ),
                )
            })
            .when_some(rb.last_error.clone(), |d, err| {
                d.child(
                    div()
                        .px_3()
                        .py_1p5()
                        .bg(c(ACCENT_RED_BG))
                        .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                        .text_color(c(ACCENT_RED))
                        .child(err),
                )
            })
            // Body: left key prefix tree + right value inspector/editor
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .overflow_hidden()
                    // Left Key Tree (270px)
                    .child(
                        div()
                            .w(px(270.0))
                            .flex_shrink_0()
                            .h_full()
                            .bg(c(BG_PANEL))
                            .border_r_1()
                            .border_color(c(BORDER_SUBTLE))
                            .flex()
                            .flex_col()
                            .overflow_hidden()
                            .child(
                                div()
                                    .flex_1()
                                    .min_h_0()
                                    .id("redis-key-tree-scroll")
                                    .overflow_y_scroll()
                                    .p_1p5()
                                    .flex()
                                    .flex_col()
                                    .gap(px(1.0))
                                    .when(tree_elements.is_empty(), |d| {
                                        d.child(
                                            div()
                                                .p_3()
                                                .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                                                .text_color(c(TEXT_MUTED))
                                                .child("暂无匹配的 Key"),
                                        )
                                    })
                                    .children(tree_elements),
                            )
                            .when(!rb.scan_done && !is_cluster && !rb.keys.is_empty(), |d| {
                                d.child(
                                    div()
                                        .id("redis-load-more")
                                        .h(px(28.0))
                                        .border_t_1()
                                        .border_color(c(BORDER_SUBTLE))
                                        .cursor_pointer()
                                        .hover(|s| s.bg(c(BG_HOVER)))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                                        .text_color(c(ACCENT_BLUE))
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.redis_scan(tid_more.clone(), false, window, cx);
                                        }))
                                        .child("加载更多 (SCAN 下一页)"),
                                )
                            }),
                    )
                    // Right Key Value Panel
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .bg(c(EDITOR_BG))
                            .flex()
                            .flex_col()
                            .overflow_hidden()
                            .when(rb.detail.is_none(), |d| {
                                d.child(
                                    div()
                                        .flex_1()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                                        .text_color(c(TEXT_MUTED))
                                        .child("在左侧选择一个 Key 查看或编辑值"),
                                )
                            })
                            .when_some(rb.detail.as_ref(), |d, detail| {
                                let key_copy = detail.key.clone();
                                d.child(
                                    // Key metadata bar
                                    div()
                                        .h(px(36.0))
                                        .px_3()
                                        .flex_shrink_0()
                                        .bg(c(BG_CHROME))
                                        .border_b_1()
                                        .border_color(c(BORDER_SUBTLE))
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap_2()
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap_2()
                                                .min_w_0()
                                                .child(
                                                    div()
                                                        .px_1p5()
                                                        .py(px(1.0))
                                                        .rounded_sm()
                                                        .bg(c(BG_CARD))
                                                        .text_size(crate::theme::text_micro())
                                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                                        .text_color(c(redis_type_color(
                                                            &detail.key_type,
                                                        )))
                                                        .child(detail.key_type.to_uppercase()),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                                        .text_color(c(TEXT_PRIMARY))
                                                        .truncate()
                                                        .child(detail.key.clone()),
                                                )
                                                .child(
                                                    div()
                                                        .id("redis-copy-key")
                                                        .w(px(20.0))
                                                        .h(px(20.0))
                                                        .rounded_sm()
                                                        .cursor_pointer()
                                                        .hover(|s| s.bg(c(BG_HOVER)))
                                                        .tooltip(tip("复制 Key 名称"))
                                                        .flex()
                                                        .items_center()
                                                        .justify_center()
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                cx.write_to_clipboard(
                                                                    ClipboardItem::new_string(
                                                                        key_copy.clone(),
                                                                    ),
                                                                );
                                                                this.set_transient_notice(
                                                                    "已复制 Key 名称",
                                                                    2,
                                                                    cx,
                                                                );
                                                                cx.notify();
                                                            },
                                                        ))
                                                        .child(
                                                            icon(IconName::Copy, 11.0)
                                                                .text_color(c(TEXT_MUTED)),
                                                        ),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .flex_shrink_0()
                                                .flex()
                                                .items_center()
                                                .gap_1p5()
                                                .child(
                                                    div()
                                                        .text_size(crate::theme::text_caption())
                                                        .text_color(c(TEXT_MUTED))
                                                        .child("TTL(s):"),
                                                )
                                                .child(
                                                    div()
                                                        .w(px(74.0))
                                                        .h(px(22.0))
                                                        .px_1p5()
                                                        .rounded_sm()
                                                        .bg(c(BG_INPUT))
                                                        .border_1()
                                                        .border_color(c(BORDER_SUBTLE))
                                                        .flex()
                                                        .items_center()
                                                        .child(
                                                            div().flex_1().min_w_0().child(
                                                                Input::new(&rb.ttl_input)
                                                                    .xsmall()
                                                                    .appearance(false),
                                                            ),
                                                        ),
                                                )
                                                .when(!read_only, |d| {
                                                    d.child(
                                                        div()
                                                            .id("redis-set-ttl")
                                                            .h(px(22.0))
                                                            .px_2()
                                                            .rounded_sm()
                                                            .cursor_pointer()
                                                            .bg(c(BG_CARD))
                                                            .hover(|s| s.bg(c(BG_HOVER)))
                                                            .flex()
                                                            .items_center()
                                                            .text_size(crate::theme::text_caption())
                                                            .text_color(c(TEXT_SECONDARY))
                                                            .on_click(cx.listener(
                                                                move |this, _, window, cx| {
                                                                    this.redis_update_ttl(
                                                                        tid_ttl.clone(),
                                                                        window,
                                                                        cx,
                                                                    );
                                                                },
                                                            ))
                                                            .child("更新 TTL"),
                                                    )
                                                    .when(
                                                        matches!(
                                                            detail.value,
                                                            RedisValue::String(_)
                                                        ),
                                                        |d| {
                                                            d.child(
                                                                div()
                                                                    .id("redis-save-val")
                                                                    .h(px(22.0))
                                                                    .px_2()
                                                                    .rounded_sm()
                                                                    .cursor_pointer()
                                                                    .bg(c(ACCENT_GREEN_BG))
                                                                    .flex()
                                                                    .items_center()
                                                                    .text_size(crate::theme::text_caption())
                                                                    .text_color(c(ACCENT_GREEN))
                                                                    .on_click(cx.listener(
                                                                        move |this,
                                                                              _,
                                                                              window,
                                                                              cx| {
                                                                            this.redis_save_string(
                                                                                tid_save.clone(),
                                                                                window,
                                                                                cx,
                                                                            );
                                                                        },
                                                                    ))
                                                                    .child("保存"),
                                                            )
                                                        },
                                                    )
                                                    .child(
                                                        div()
                                                            .id("redis-del-key")
                                                            .h(px(22.0))
                                                            .px_2()
                                                            .rounded_sm()
                                                            .cursor_pointer()
                                                            .bg(c(ACCENT_RED_BG))
                                                            .flex()
                                                            .items_center()
                                                            .text_size(crate::theme::text_caption())
                                                            .text_color(c(ACCENT_RED))
                                                            .on_click(cx.listener(
                                                                move |this, _, window, cx| {
                                                                    this.redis_delete_selected_key(
                                                                        tid_del.clone(),
                                                                        window,
                                                                        cx,
                                                                    );
                                                                },
                                                            ))
                                                            .child("删除"),
                                                    )
                                                }),
                                        ),
                                )
                                .child(render_redis_value_body(
                                    &detail.value,
                                    &rb.value_editor,
                                    read_only,
                                ))
                            }),
                    ),
            )
            // Bottom interactive Redis CLI Console
            .when(rb.show_cli, |d| {
                d.child(
                    div()
                        .h(px(180.0))
                        .flex_shrink_0()
                        .bg(c(BG_PANEL))
                        .border_t_1()
                        .border_color(c(BORDER_STRONG))
                        .flex()
                        .flex_col()
                        .overflow_hidden()
                        .child(
                            div()
                                .flex_1()
                                .min_h_0()
                                .id("redis-cli-output")
                                .overflow_y_scroll()
                                .p_2()
                                .flex()
                                .flex_col()
                                .gap_1p5()
                                .when(rb.cli_history.is_empty(), |d| {
                                    d.child(
                                        div()
                                            .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                                            .text_color(c(TEXT_MUTED))
                                            .child("Redis CLI 就绪 — 支持单机与 Cluster 路由命令，例如 PING / INFO / CLUSTER NODES / GET key"),
                                    )
                                })
                                .children(rb.cli_history.iter().map(|entry| {
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap_0p5()
                                        .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .justify_between()
                                                .child(
                                                    div()
                                                        .text_color(c(SYN_FUNCTION))
                                                        .child(format!("> {}", entry.command)),
                                                )
                                                .when(entry.elapsed_ms > 0.0, |d| {
                                                    d.child(
                                                        div()
                                                            .text_size(crate::theme::text_micro())
                                                            .text_color(c(TEXT_MUTED))
                                                            .child(format!(
                                                                "{:.1} ms",
                                                                entry.elapsed_ms
                                                            )),
                                                    )
                                                }),
                                        )
                                        .child(
                                            div()
                                                .pl_3()
                                                .text_color(c(TEXT_PRIMARY))
                                                .child(entry.output.clone()),
                                        )
                                })),
                        )
                        .child(
                            div()
                                .h(px(32.0))
                                .px_2()
                                .flex_shrink_0()
                                .bg(c(BG_CHROME))
                                .border_t_1()
                                .border_color(c(BORDER_SUBTLE))
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                                        .font_weight(gpui::FontWeight::BOLD)
                                        .text_color(c(SYN_KEYWORD))
                                        .child("redis>"),
                                )
                                .child(
                                    div().flex_1().min_w_0().child(
                                        Input::new(&rb.cli_input).xsmall().appearance(false),
                                    ),
                                )
                                .child(
                                    div()
                                        .id("redis-cli-run")
                                        .h(px(22.0))
                                        .px_2()
                                        .rounded_sm()
                                        .cursor_pointer()
                                        .bg(c(BG_CARD))
                                        .hover(|s| s.bg(c(BG_HOVER)))
                                        .flex()
                                        .items_center()
                                        .text_size(crate::theme::text_caption())
                                        .text_color(c(TEXT_PRIMARY))
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.redis_exec_cli(tid_cli_run.clone(), window, cx);
                                        }))
                                        .child("执行"),
                                ),
                        ),
                )
            })
            .into_any_element()
    }

    fn render_redis_tree_nodes(
        &self,
        tab_id: &str,
        rb: &RedisBrowserState,
        nodes: &[RedisKeyTreeNode],
        depth: usize,
        out: &mut Vec<AnyElement>,
        cx: &mut Context<Self>,
    ) {
        let indent = 6.0 + depth as f32 * 14.0;
        for node in nodes {
            match node {
                RedisKeyTreeNode::Folder {
                    prefix,
                    label,
                    key_count,
                    children,
                } => {
                    let expanded = rb.expanded_prefixes.contains(prefix);
                    let tid = tab_id.to_owned();
                    let pfx = prefix.clone();
                    out.push(
                        div()
                            .id(SharedString::from(format!("redis-pfx-{tab_id}-{prefix}")))
                            .h(px(22.0))
                            .pl(px(indent))
                            .pr_2()
                            .rounded_sm()
                            .cursor_pointer()
                            .hover(|s| s.bg(c(BG_HOVER)))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_1p5()
                            .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(t) = this.tabs.iter_mut().find(|t| t.id == tid)
                                    && let SqlTabKind::RedisBrowser(rb) = &mut t.kind
                                {
                                    if !rb.expanded_prefixes.remove(&pfx) {
                                        rb.expanded_prefixes.insert(pfx.clone());
                                    }
                                    cx.notify();
                                }
                            }))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .min_w_0()
                                    .child(
                                        icon(
                                            if expanded {
                                                IconName::ChevronDown
                                            } else {
                                                IconName::ChevronRight
                                            },
                                            10.0,
                                        )
                                        .text_color(c(TEXT_MUTED)),
                                    )
                                    .child(
                                        icon(IconName::Folder, 12.0)
                                            .text_color(c(SYN_ANNOTATION)),
                                    )
                                    .child(
                                        div()
                                            .text_color(c(TEXT_PRIMARY))
                                            .truncate()
                                            .child(label.clone()),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(crate::theme::text_micro())
                                    .text_color(c(TEXT_MUTED))
                                    .child(key_count.to_string()),
                            )
                            .into_any_element(),
                    );
                    if expanded {
                        self.render_redis_tree_nodes(tab_id, rb, children, depth + 1, out, cx);
                    }
                }
                RedisKeyTreeNode::Key { summary, label } => {
                    let selected = rb.selected_key.as_deref() == Some(summary.key.as_str());
                    let tid = tab_id.to_owned();
                    let full_key = summary.key.clone();
                    out.push(
                        div()
                            .id(SharedString::from(format!(
                                "redis-key-{tab_id}-{}",
                                summary.key
                            )))
                            .h(px(22.0))
                            .pl(px(indent + 12.0))
                            .pr_2()
                            .rounded_sm()
                            .cursor_pointer()
                            .bg(if selected { c(BG_ACTIVE) } else { c(BG_PANEL) })
                            .hover(|s| s.bg(c(BG_HOVER)))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_1p5()
                            .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.redis_load_key(tid.clone(), full_key.clone(), window, cx);
                            }))
                            .child(
                                div()
                                    .text_color(if selected {
                                        c(TEXT_PRIMARY)
                                    } else {
                                        c(TEXT_SECONDARY)
                                    })
                                    .truncate()
                                    .child(label.clone()),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(crate::theme::text_micro())
                                    .text_color(c(redis_type_color(&summary.key_type)))
                                    .child(short_redis_type(&summary.key_type)),
                            )
                            .into_any_element(),
                    );
                }
            }
        }
    }
}

fn render_redis_value_body(
    value: &RedisValue,
    editor: &Entity<EditorState>,
    read_only: bool,
) -> AnyElement {
    match value {
        RedisValue::String(_) => div()
            .flex_1()
            .min_h_0()
            .w_full()
            .child(
                Editor::new(editor)
                    .h(gpui::relative(1.0))
                    .size_full()
                    .appearance(false)
                    .bordered(false)
                    .readonly(read_only),
            )
            .into_any_element(),
        RedisValue::Hash(pairs) => div()
            .flex_1()
            .min_h_0()
            .id("redis-hash-scroll")
            .overflow_y_scroll()
            .p_3()
            .flex()
            .flex_col()
            .gap_1()
            .children(pairs.iter().map(|(k, v)| {
                div()
                    .px_2p5()
                    .py_1p5()
                    .rounded_sm()
                    .bg(c(BG_CARD))
                    .border_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .gap_3()
                    .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                    .child(
                        div()
                            .w(px(200.0))
                            .flex_shrink_0()
                            .text_color(c(SYN_PROPERTY))
                            .truncate()
                            .child(k.clone()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_color(c(SYN_STRING))
                            .child(v.clone()),
                    )
            }))
            .into_any_element(),
        RedisValue::List(items) | RedisValue::Set(items) => div()
            .flex_1()
            .min_h_0()
            .id("redis-list-scroll")
            .overflow_y_scroll()
            .p_3()
            .flex()
            .flex_col()
            .gap_1()
            .children(items.iter().enumerate().map(|(idx, item)| {
                div()
                    .px_2p5()
                    .py_1p5()
                    .rounded_sm()
                    .bg(c(BG_CARD))
                    .border_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .gap_3()
                    .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                    .child(
                        div()
                            .w(px(40.0))
                            .flex_shrink_0()
                            .text_color(c(SYN_NUMBER))
                            .child(idx.to_string()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_color(c(TEXT_PRIMARY))
                            .child(item.clone()),
                    )
            }))
            .into_any_element(),
        RedisValue::ZSet(items) => div()
            .flex_1()
            .min_h_0()
            .id("redis-zset-scroll")
            .overflow_y_scroll()
            .p_3()
            .flex()
            .flex_col()
            .gap_1()
            .children(items.iter().map(|(member, score)| {
                div()
                    .px_2p5()
                    .py_1p5()
                    .rounded_sm()
                    .bg(c(BG_CARD))
                    .border_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .justify_between()
                    .gap_3()
                    .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_color(c(TEXT_PRIMARY))
                            .child(member.clone()),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_color(c(SYN_NUMBER))
                            .child(score.to_string()),
                    )
            }))
            .into_any_element(),
        RedisValue::Other(msg) => div()
            .flex_1()
            .p_4()
            .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
            .text_color(c(TEXT_MUTED))
            .child(msg.clone())
            .into_any_element(),
    }
}

fn redis_type_color(ty: &str) -> u32 {
    match ty {
        "string" => SYN_STRING,
        "hash" => SYN_PROPERTY,
        "list" => SYN_FUNCTION,
        "set" => SYN_ANNOTATION,
        "zset" => SYN_NUMBER,
        _ => TEXT_MUTED,
    }
}

fn short_redis_type(ty: &str) -> &'static str {
    match ty {
        "string" => "STR",
        "hash" => "HASH",
        "list" => "LIST",
        "set" => "SET",
        "zset" => "ZSET",
        "stream" => "STRM",
        _ => "KEY",
    }
}
