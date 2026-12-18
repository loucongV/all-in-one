use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use aio_agent_agy::{ChangedFile, NativeSessionSummary, RpcId};
use aio_platform::ExecutionEnv;
use aio_workbench::{PreviewContent, SessionViewSnapshot, WorkbenchEvent, WorkbenchService};
use gpui::{
    AppContext, Context, Entity, InteractiveElement, IntoElement, KeyDownEvent, ParentElement,
    Render, Styled, Subscription, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::input::{InputEvent, InputState, TextareaState};
use gpui_component::window_border;

use crate::theme::{BG_CANVAS, TEXT_PRIMARY, c};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DomainTab {
    Agent,
    Terminal,
    Ssh,
    Sql,
    Settings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InspectorTab {
    Telemetry,
    Preview,
    Changes,
}

pub struct AioApp {
    pub service: Arc<WorkbenchService>,
    pub domain: DomainTab,
    pub selected_project_id: Option<String>,
    pub selected_session_id: Option<String>,

    pub composer: Entity<TextareaState>,
    pub project_path_input: Entity<InputState>,
    pub search_input: Entity<InputState>,
    _subscriptions: Vec<Subscription>,

    pub sidebar_open: bool,
    pub show_add_project: bool,
    pub use_worktree_for_new: bool,
    pub show_native_import: bool,
    pub native_sessions: Vec<NativeSessionSummary>,
    pub native_loading: bool,

    pub show_command_palette: bool,

    pub expanded_thoughts: HashSet<String>,
    pub expanded_tools: HashSet<String>,

    pub inspector_open: bool,
    pub inspector_tab: InspectorTab,
    pub preview: Option<PreviewContent>,
    pub changed_files: Vec<ChangedFile>,
    pub banner_message: Option<String>,
}

impl AioApp {
    pub fn new(
        service: Arc<WorkbenchService>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let projects = service.list_projects();
        let selected_project_id = projects.first().map(|p| p.id.clone());
        let selected_session_id = selected_project_id
            .as_deref()
            .and_then(|pid| service.list_sessions(Some(pid)).into_iter().next())
            .map(|s| s.id);

        let composer = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(2, 6)
                .placeholder("输入任务或斜杠命令（Ctrl+Enter 发送 · 支持 /plan /compact 等）...")
        });
        let project_path_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("本地或 WSL 项目路径，如 /home/user/repo")
        });
        let search_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("输入关键词筛选会话或快捷操作...")
        });

        let sub_composer = cx.subscribe_in(
            &composer,
            window,
            |this, _state, event: &InputEvent, window, cx| {
                if let InputEvent::PressEnter { secondary: true, .. } = event {
                    this.submit_prompt(window, cx);
                }
            },
        );
        let sub_project = cx.subscribe_in(
            &project_path_input,
            window,
            |this, _state, event: &InputEvent, window, cx| {
                if let InputEvent::PressEnter { .. } = event {
                    this.confirm_add_project(window, cx);
                }
            },
        );
        let sub_search = cx.subscribe_in(
            &search_input,
            window,
            |_this, _state, event: &InputEvent, _window, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            },
        );

        let mut rx = service.subscribe();
        cx.spawn(async move |this, cx| {
            loop {
                match rx.try_recv() {
                    Ok(ev) => {
                        let refresh_changes = matches!(ev, WorkbenchEvent::SessionUpdated { .. });
                        let _ = this.update(cx, |app, cx| {
                            if refresh_changes
                                && app.inspector_open
                                && app.inspector_tab == InspectorTab::Changes
                            {
                                app.refresh_changed_files(cx);
                            }
                            cx.notify();
                        });
                    }
                    Err(tokio::sync::broadcast::error::TryRecvError::Lagged(_)) => {
                        let _ = this.update(cx, |_app, cx| cx.notify());
                    }
                    Err(tokio::sync::broadcast::error::TryRecvError::Empty) => {
                        cx.background_executor()
                            .timer(Duration::from_millis(45))
                            .await;
                    }
                    Err(tokio::sync::broadcast::error::TryRecvError::Closed) => break,
                }
            }
        })
        .detach();

        let mut app = Self {
            service,
            domain: DomainTab::Agent,
            selected_project_id,
            selected_session_id,
            composer,
            project_path_input,
            search_input,
            _subscriptions: vec![sub_composer, sub_project, sub_search],
            sidebar_open: true,
            show_add_project: false,
            use_worktree_for_new: false,
            show_native_import: false,
            native_sessions: Vec::new(),
            native_loading: false,
            show_command_palette: false,
            expanded_thoughts: HashSet::new(),
            expanded_tools: HashSet::new(),
            inspector_open: true,
            inspector_tab: InspectorTab::Telemetry,
            preview: None,
            changed_files: Vec::new(),
            banner_message: None,
        };

        if let Some(sid) = app.selected_session_id.clone() {
            app.connect_session(sid, cx);
            app.refresh_changed_files(cx);
        }
        app
    }

    pub fn current_project_env(&self) -> ExecutionEnv {
        self.selected_project_id
            .as_deref()
            .and_then(|pid| self.service.get_project(pid))
            .map(|p| p.env)
            .unwrap_or(ExecutionEnv::Local)
    }

    pub fn current_snapshot(&self) -> Option<SessionViewSnapshot> {
        self.selected_session_id
            .as_deref()
            .and_then(|sid| self.service.session_snapshot(sid))
    }

    pub fn open_command_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_command_palette = true;
        self.search_input.update(cx, |st, cx| {
            st.set_value("", window, cx);
        });
        cx.notify();
    }

    pub fn select_session(&mut self, sid: String, cx: &mut Context<Self>) {
        self.selected_session_id = Some(sid.clone());
        self.connect_session(sid, cx);
        self.refresh_changed_files(cx);
        cx.notify();
    }

    pub fn toggle_inspector_tab(&mut self, tab: InspectorTab, cx: &mut Context<Self>) {
        if self.inspector_open && self.inspector_tab == tab {
            self.inspector_open = false;
        } else {
            self.inspector_open = true;
            self.inspector_tab = tab;
            if tab == InspectorTab::Changes {
                self.refresh_changed_files(cx);
            }
        }
        cx.notify();
    }

    pub fn open_inspector_tab(&mut self, tab: InspectorTab, cx: &mut Context<Self>) {
        self.inspector_open = true;
        self.inspector_tab = tab;
        if tab == InspectorTab::Changes {
            self.refresh_changed_files(cx);
        }
        cx.notify();
    }

    pub fn connect_session(&mut self, session_id: String, cx: &mut Context<Self>) {
        let svc = Arc::clone(&self.service);
        self.service.runtime().spawn(async move {
            let _ = svc.ensure_connected(&session_id).await;
        });
        cx.notify();
    }

    pub fn create_new_session(&mut self, cx: &mut Context<Self>) {
        let Some(pid) = self.selected_project_id.clone() else {
            self.banner_message = Some("请先选择一个项目".to_string());
            cx.notify();
            return;
        };
        let use_wt = self.use_worktree_for_new;
        let svc = Arc::clone(&self.service);
        self.banner_message = None;

        cx.spawn(async move |this, cx| {
            let rt = svc.runtime().clone();
            let handle = rt.spawn(async move {
                let rec = svc.create_session(&pid, None, use_wt, None).await?;
                let sid = rec.id.clone();
                let svc_conn = Arc::clone(&svc);
                svc.runtime().spawn(async move {
                    let _ = svc_conn.ensure_connected(&sid).await;
                });
                Ok::<_, anyhow::Error>(rec)
            });
            match handle.await {
                Ok(Ok(rec)) => {
                    let _ = this.update(cx, |app, cx| {
                        app.selected_session_id = Some(rec.id);
                        app.banner_message = None;
                        app.refresh_changed_files(cx);
                        cx.notify();
                    });
                }
                Ok(Err(err)) => {
                    let _ = this.update(cx, |app, cx| {
                        app.banner_message = Some(format!("创建会话失败: {err}"));
                        cx.notify();
                    });
                }
                Err(err) => {
                    let _ = this.update(cx, |app, cx| {
                        app.banner_message = Some(format!("创建会话任务异常: {err}"));
                        cx.notify();
                    });
                }
            }
        })
        .detach();
    }

    pub fn toggle_native_import(&mut self, cx: &mut Context<Self>) {
        if self.show_native_import {
            self.show_native_import = false;
            cx.notify();
            return;
        }
        let Some(pid) = self.selected_project_id.clone() else {
            return;
        };
        self.show_native_import = true;
        self.native_loading = true;
        self.native_sessions.clear();
        cx.notify();

        let svc = Arc::clone(&self.service);
        cx.spawn(async move |this, cx| {
            let rt = svc.runtime().clone();
            let res = rt
                .spawn(async move { svc.list_native_sessions(&pid).await })
                .await;
            let _ = this.update(cx, |app, cx| {
                app.native_loading = false;
                match res {
                    Ok(Ok(list)) => app.native_sessions = list,
                    Ok(Err(err)) => {
                        app.banner_message = Some(format!("读取原生会话失败: {err}"));
                    }
                    Err(err) => {
                        app.banner_message = Some(format!("读取原生会话异常: {err}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn import_native_session(&mut self, item: NativeSessionSummary, cx: &mut Context<Self>) {
        let Some(pid) = self.selected_project_id.clone() else {
            return;
        };
        match self.service.import_native_session(&pid, item) {
            Ok(rec) => {
                self.show_native_import = false;
                self.select_session(rec.id, cx);
            }
            Err(err) => {
                self.banner_message = Some(format!("导入原生会话失败: {err}"));
                cx.notify();
            }
        }
    }

    pub fn confirm_add_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let path = self.project_path_input.read(cx).value().trim().to_string();
        if path.is_empty() {
            return;
        }
        let name = std::path::Path::new(&path)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("project")
            .to_string();
        match self.service.add_project(name, path, ExecutionEnv::Local) {
            Ok(proj) => {
                self.selected_project_id = Some(proj.id);
                self.selected_session_id = None;
                self.show_add_project = false;
                self.project_path_input.update(cx, |st, cx| {
                    st.set_value("", window, cx);
                });
                self.banner_message = None;
            }
            Err(err) => {
                self.banner_message = Some(format!("添加项目失败: {err}"));
            }
        }
        cx.notify();
    }

    pub fn submit_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.composer.read(cx).value().trim().to_string();
        if text.is_empty() {
            return;
        }
        let Some(sid) = self.selected_session_id.clone() else {
            self.banner_message = Some("请先新建或选择一个会话".to_string());
            cx.notify();
            return;
        };
        self.composer.update(cx, |st, cx| {
            st.set_value("", window, cx);
        });
        self.banner_message = None;
        self.service.spawn_send_prompt(sid, text, Vec::new());
        cx.notify();
    }

    pub fn cancel_current_turn(&mut self, cx: &mut Context<Self>) {
        if let Some(sid) = &self.selected_session_id
            && let Err(err) = self.service.cancel_turn(sid)
        {
            self.banner_message = Some(format!("中断失败: {err}"));
            cx.notify();
        }
    }

    pub fn respond_permission(
        &mut self,
        request_id: RpcId,
        option_id: String,
        cx: &mut Context<Self>,
    ) {
        if let Some(sid) = &self.selected_session_id
            && let Err(err) = self.service.respond_permission(sid, request_id, &option_id)
        {
            self.banner_message = Some(format!("发送审批结果失败: {err}"));
            cx.notify();
        }
    }

    pub fn cycle_config(&mut self, config_id: &str, cx: &mut Context<Self>) {
        let Some(snap) = self.current_snapshot() else {
            return;
        };
        let (options, current) = match config_id {
            "mode" => (&snap.config.available_modes, snap.config.mode.as_deref()),
            "model" => (&snap.config.available_models, snap.config.model.as_deref()),
            "thought_level" => (
                &snap.config.available_thought_levels,
                snap.config.thought_level.as_deref(),
            ),
            _ => return,
        };
        if options.is_empty() {
            return;
        }
        let cur_idx = current
            .and_then(|val| options.iter().position(|o| o.value == val))
            .unwrap_or(0);
        let next = &options[(cur_idx + 1) % options.len()];
        self.service.spawn_set_config_option(
            snap.record.id,
            config_id.to_string(),
            next.value.clone(),
        );
        cx.notify();
    }

    pub fn open_preview(&mut self, raw_path: String, is_diff: bool, cx: &mut Context<Self>) {
        let Some(sid) = self.selected_session_id.clone() else {
            return;
        };
        let clean = raw_path
            .strip_prefix("file://")
            .unwrap_or(&raw_path)
            .split('#')
            .next()
            .unwrap_or(&raw_path)
            .to_string();

        self.inspector_open = true;
        self.inspector_tab = InspectorTab::Preview;
        self.preview = Some(PreviewContent::Text {
            path: clean.clone(),
            content: "加载中...".to_string(),
            is_diff: false,
        });
        cx.notify();

        let svc = Arc::clone(&self.service);
        cx.spawn(async move |this, cx| {
            let rt = svc.runtime().clone();
            let content = rt
                .spawn(async move {
                    if is_diff {
                        svc.load_file_diff(&sid, &clean).await
                    } else {
                        svc.load_preview(&sid, &clean).await
                    }
                })
                .await
                .unwrap_or_else(|e| PreviewContent::Error {
                    path: raw_path,
                    message: e.to_string(),
                });
            let _ = this.update(cx, |app, cx| {
                app.preview = Some(content);
                cx.notify();
            });
        })
        .detach();
    }

    pub fn refresh_changed_files(&mut self, cx: &mut Context<Self>) {
        let Some(sid) = self.selected_session_id.clone() else {
            self.changed_files.clear();
            return;
        };
        let svc = Arc::clone(&self.service);
        cx.spawn(async move |this, cx| {
            let rt = svc.runtime().clone();
            let res = rt
                .spawn(async move { svc.changed_files(&sid).await })
                .await;
            if let Ok(Ok(files)) = res {
                let _ = this.update(cx, |app, cx| {
                    app.changed_files = files;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub fn delete_session(&mut self, sid: String, has_wt: bool, cx: &mut Context<Self>) {
        let svc = Arc::clone(&self.service);
        if self.selected_session_id.as_deref() == Some(&sid) {
            self.selected_session_id = None;
        }
        cx.spawn(async move |this, cx| {
            let rt = svc.runtime().clone();
            let _ = rt
                .spawn(async move { svc.remove_session(&sid, has_wt).await })
                .await;
            let _ = this.update(cx, |_app, cx| cx.notify());
        })
        .detach();
    }
}

impl Render for AioApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        window_border()
            .shadow_size(px(0.0))
            .resize_hit_size(px(5.0))
            .child(
            div()
                .relative()
                .size_full()
                .bg(c(BG_CANVAS))
                .text_color(c(TEXT_PRIMARY))
                .flex()
                .flex_col()
                .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                    if ev.keystroke.key == "f11" {
                        window.toggle_fullscreen();
                    } else if ev.keystroke.key == "k"
                        && (ev.keystroke.modifiers.control || ev.keystroke.modifiers.platform)
                    {
                        this.open_command_palette(window, cx);
                    } else if ev.keystroke.key == "escape" && this.show_command_palette {
                        this.show_command_palette = false;
                        cx.notify();
                    }
                }))
                .child(self.render_titlebar(window, cx))
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .flex()
                        .child(self.render_activity_rail(cx))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .h_full()
                                .flex()
                                .flex_col()
                                .child(self.render_workspace_tab_strip(cx))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_h_0()
                                        .w_full()
                                        .flex()
                                        .child(match self.domain {
                                            DomainTab::Agent => div()
                                                .flex_1()
                                                .min_w_0()
                                                .h_full()
                                                .flex()
                                                .when(self.sidebar_open, |d| {
                                                    d.child(self.render_sidebar(cx))
                                                })
                                                .child(self.render_agent_stage(cx))
                                                .when(self.inspector_open, |d| {
                                                    d.child(self.render_inspector(cx))
                                                })
                                                .into_any_element(),
                                            DomainTab::Terminal => self
                                                .render_roadmap_placeholder(
                                                    "本地 / WSL 原生终端（Phase 2）",
                                                    "基于 alacritty_terminal + portable-pty，支持分屏与报错一键发给 Agy。",
                                                )
                                                .into_any_element(),
                                            DomainTab::Ssh => self
                                                .render_roadmap_placeholder(
                                                    "SSH / SFTP / 隧道工作区（Phase 3）",
                                                    "纯 Rust russh + Keychain 凭证管理，直接复用终端画布与端口转发隧道。",
                                                )
                                                .into_any_element(),
                                            DomainTab::Sql => self
                                                .render_roadmap_placeholder(
                                                    "SQL 数据库工作区（Phase 4）",
                                                    "MySQL / PostgreSQL / SQLite、虚拟滚动结果集与一键复用 SSH 隧道。",
                                                )
                                                .into_any_element(),
                                            DomainTab::Settings => {
                                                self.render_settings_view(cx).into_any_element()
                                            }
                                        }),
                                ),
                        ),
                )
                .child(self.render_status_bar(cx))
                .when(self.show_command_palette, |d| {
                    d.child(self.render_command_palette(cx))
                }),
        )
    }
}
