use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use aio_agent_agy::{ChangedFile, NativeSessionSummary, RpcId, ToolCallState};
use aio_platform::ExecutionEnv;
use aio_workbench::{
    NoticeLevel, PreviewContent, SessionStatus, SessionViewSnapshot, TimelineItem, WorkbenchEvent,
    WorkbenchService, is_image_path,
};
use gpui::{
    AppContext, Context, Entity, InteractiveElement, IntoElement, KeyDownEvent, MouseButton,
    ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Subscription, Window,
    WindowControlArea, div, img, prelude::FluentBuilder as _, px,
};
use gpui_component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_component::text::TextView;
use gpui_component::window_border;

use crate::theme::{
    ACCENT_AMBER, ACCENT_CYAN, ACCENT_GREEN, ACCENT_INDIGO, ACCENT_ROSE, BG_CARD, BG_ELEVATED,
    BG_HOVER, BG_SELECTED, BG_SURFACE, BG_VOID, BORDER_STRONG, BORDER_SUBTLE, DIFF_ADD_BG,
    DIFF_DEL_BG, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, c, format_pct, format_tokens,
    status_color,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DomainTab {
    Agent,
    Terminal,
    Ssh,
    Sql,
    Settings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DrawerTab {
    Preview,
    Changes,
}

pub struct AioApp {
    service: Arc<WorkbenchService>,
    domain: DomainTab,
    selected_project_id: Option<String>,
    selected_session_id: Option<String>,

    composer: Entity<TextareaState>,
    project_path_input: Entity<InputState>,
    _subscriptions: Vec<Subscription>,

    show_add_project: bool,
    use_worktree_for_new: bool,
    show_native_import: bool,
    native_sessions: Vec<NativeSessionSummary>,
    native_loading: bool,

    expanded_thoughts: HashSet<String>,
    expanded_tools: HashSet<String>,

    drawer_open: bool,
    drawer_tab: DrawerTab,
    preview: Option<PreviewContent>,
    changed_files: Vec<ChangedFile>,
    banner_message: Option<String>,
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
                .placeholder("输入指令与 Agy 对话（Ctrl+Enter 发送 · 支持 /plan /compact 等斜杠命令）...")
        });
        let project_path_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("输入本地或 WSL 项目路径，如 /home/user/repo")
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

        // Background listener bridging Tokio broadcast events onto GPUI's reactive loop.
        let mut rx = service.subscribe();
        cx.spawn(async move |this, cx| {
            loop {
                match rx.try_recv() {
                    Ok(ev) => {
                        let refresh_changes = matches!(ev, WorkbenchEvent::SessionUpdated { .. });
                        let _ = this.update(cx, |app, cx| {
                            if refresh_changes && app.drawer_open && app.drawer_tab == DrawerTab::Changes {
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
            _subscriptions: vec![sub_composer, sub_project],
            show_add_project: false,
            use_worktree_for_new: false,
            show_native_import: false,
            native_sessions: Vec::new(),
            native_loading: false,
            expanded_thoughts: HashSet::new(),
            expanded_tools: HashSet::new(),
            drawer_open: false,
            drawer_tab: DrawerTab::Preview,
            preview: None,
            changed_files: Vec::new(),
            banner_message: None,
        };

        if let Some(sid) = app.selected_session_id.clone() {
            app.connect_session(sid, cx);
        }
        app
    }

    fn current_project_env(&self) -> ExecutionEnv {
        self.selected_project_id
            .as_deref()
            .and_then(|pid| self.service.get_project(pid))
            .map(|p| p.env)
            .unwrap_or(ExecutionEnv::Local)
    }

    fn current_snapshot(&self) -> Option<SessionViewSnapshot> {
        self.selected_session_id
            .as_deref()
            .and_then(|sid| self.service.session_snapshot(sid))
    }

    fn connect_session(&mut self, session_id: String, cx: &mut Context<Self>) {
        let svc = Arc::clone(&self.service);
        self.service.runtime().spawn(async move {
            let _ = svc.ensure_connected(&session_id).await;
        });
        cx.notify();
    }

    fn create_new_session(&mut self, cx: &mut Context<Self>) {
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

    fn toggle_native_import(&mut self, cx: &mut Context<Self>) {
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

    fn import_native_session(&mut self, item: NativeSessionSummary, cx: &mut Context<Self>) {
        let Some(pid) = self.selected_project_id.clone() else {
            return;
        };
        match self.service.import_native_session(&pid, item) {
            Ok(rec) => {
                self.show_native_import = false;
                self.selected_session_id = Some(rec.id.clone());
                self.connect_session(rec.id, cx);
            }
            Err(err) => {
                self.banner_message = Some(format!("导入原生会话失败: {err}"));
                cx.notify();
            }
        }
    }

    fn confirm_add_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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

    fn submit_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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

    fn cancel_current_turn(&mut self, cx: &mut Context<Self>) {
        if let Some(sid) = &self.selected_session_id
            && let Err(err) = self.service.cancel_turn(sid)
        {
            self.banner_message = Some(format!("中断失败: {err}"));
            cx.notify();
        }
    }

    fn respond_permission(&mut self, request_id: RpcId, option_id: String, cx: &mut Context<Self>) {
        if let Some(sid) = &self.selected_session_id
            && let Err(err) = self.service.respond_permission(sid, request_id, &option_id)
        {
            self.banner_message = Some(format!("发送审批结果失败: {err}"));
            cx.notify();
        }
    }

    fn cycle_config(&mut self, config_id: &str, cx: &mut Context<Self>) {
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

    fn open_preview(&mut self, raw_path: String, is_diff: bool, cx: &mut Context<Self>) {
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

        self.drawer_open = true;
        self.drawer_tab = DrawerTab::Preview;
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

    fn refresh_changed_files(&mut self, cx: &mut Context<Self>) {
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

    fn delete_session(&mut self, sid: String, has_wt: bool, cx: &mut Context<Self>) {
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

    fn render_top_bar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let is_maximized = window.is_maximized();
        let is_fullscreen = window.is_fullscreen();
        let health = self.service.cli_health();
        let quota = self.service.quota();
        let project_name = self
            .selected_project_id
            .as_deref()
            .and_then(|pid| self.service.get_project(pid))
            .map(|p| format!("{} · {}", p.name, p.env.label()))
            .unwrap_or_else(|| "未选择项目".to_string());

        let version_badge = match (&health.installed, &health.version) {
            (true, Some(v)) => format!("agy v{v}"),
            (true, None) => "agy 已安装".to_string(),
            (false, _) => "agy 未检测到".to_string(),
        };
        let tier_badge = health.tier_name.unwrap_or_default();

        let quota_summary = quota
            .as_ref()
            .and_then(|q| q.groups.first())
            .map(|g| {
                g.buckets
                    .iter()
                    .map(|b| format!("{} {}", b.window, format_pct(b.remaining_fraction)))
                    .collect::<Vec<_>>()
                    .join("  ·  ")
            })
            .unwrap_or_else(|| "配额加载中...".to_string());

        div()
            .id("aio-titlebar")
            .h(px(44.0))
            .w_full()
            .bg(c(BG_SURFACE))
            .border_b_1()
            .border_color(c(BORDER_SUBTLE))
            .px_3()
            .flex()
            .items_center()
            .justify_between()
            .window_control_area(WindowControlArea::Drag)
            .on_mouse_down(MouseButton::Left, |ev, window, _cx| {
                if ev.click_count >= 2 {
                    window.zoom_window();
                } else {
                    window.start_window_move();
                }
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .px_2()
                            .py_0p5()
                            .rounded_md()
                            .bg(c(BG_SELECTED))
                            .border_1()
                            .border_color(c(BORDER_STRONG))
                            .text_xs()
                            .font_weight(gpui::FontWeight::BOLD)
                            .text_color(c(ACCENT_CYAN))
                            .child("ALL-IN-ONE"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(c(TEXT_SECONDARY))
                            .child(project_name),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .py_1()
                    .rounded_md()
                    .bg(c(BG_ELEVATED))
                    .border_1()
                    .border_color(c(BORDER_SUBTLE))
                    .text_xs()
                    .child(
                        div()
                            .text_color(if health.installed {
                                c(ACCENT_GREEN)
                            } else {
                                c(ACCENT_ROSE)
                            })
                            .child(version_badge),
                    )
                    .when(!tier_badge.is_empty(), |d| {
                        d.child(div().text_color(c(TEXT_MUTED)).child("·")).child(
                            div()
                                .text_color(c(ACCENT_INDIGO))
                                .child(tier_badge),
                        )
                    })
                    .child(div().text_color(c(TEXT_MUTED)).child("·"))
                    .child(div().text_color(c(TEXT_SECONDARY)).child(quota_summary))
                    .child(
                        div()
                            .id("refresh-quota-btn")
                            .ml_1()
                            .px_1p5()
                            .py_0p5()
                            .rounded_sm()
                            .cursor_pointer()
                            .hover(|s| s.bg(c(BG_HOVER)))
                            .text_color(c(ACCENT_CYAN))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(|this, _, _, cx| {
                                let env = this.current_project_env();
                                this.service.spawn_refresh_quota(env);
                                cx.notify();
                            }))
                            .child("刷新"),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .id("toggle-drawer-btn")
                            .px_2()
                            .py_1()
                            .rounded_md()
                            .bg(if self.drawer_open {
                                c(BG_SELECTED)
                            } else {
                                c(BG_ELEVATED)
                            })
                            .border_1()
                            .border_color(c(BORDER_SUBTLE))
                            .cursor_pointer()
                            .hover(|s| s.bg(c(BG_HOVER)))
                            .text_xs()
                            .text_color(c(TEXT_PRIMARY))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.drawer_open = !this.drawer_open;
                                if this.drawer_open {
                                    this.refresh_changed_files(cx);
                                }
                                cx.notify();
                            }))
                            .child(if self.drawer_open {
                                "收起预览"
                            } else {
                                "预览 / Diff"
                            }),
                    )
                    .child(
                        div()
                            .ml_1()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(
                                div()
                                    .id("win-minimize-btn")
                                    .w(px(28.0))
                                    .h(px(26.0))
                                    .rounded_sm()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(c(BG_HOVER)))
                                    .text_xs()
                                    .text_color(c(TEXT_SECONDARY))
                                    .window_control_area(WindowControlArea::Min)
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation();
                                    })
                                    .on_click(|_, window, _| {
                                        window.minimize_window();
                                    })
                                    .child("─"),
                            )
                            .child(
                                div()
                                    .id("win-maximize-btn")
                                    .w(px(28.0))
                                    .h(px(26.0))
                                    .rounded_sm()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(c(BG_HOVER)))
                                    .text_xs()
                                    .text_color(c(TEXT_SECONDARY))
                                    .window_control_area(WindowControlArea::Max)
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation();
                                    })
                                    .on_click(|_, window, _| {
                                        window.zoom_window();
                                    })
                                    .child(if is_maximized { "❐" } else { "□" }),
                            )
                            .child(
                                div()
                                    .id("win-fullscreen-btn")
                                    .w(px(28.0))
                                    .h(px(26.0))
                                    .rounded_sm()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .bg(if is_fullscreen {
                                        c(BG_SELECTED)
                                    } else {
                                        c(BG_SURFACE)
                                    })
                                    .hover(|s| s.bg(c(BG_HOVER)))
                                    .text_xs()
                                    .text_color(if is_fullscreen {
                                        c(ACCENT_CYAN)
                                    } else {
                                        c(TEXT_SECONDARY)
                                    })
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation();
                                    })
                                    .on_click(|_, window, _| {
                                        window.toggle_fullscreen();
                                    })
                                    .child("⛶"),
                            )
                            .child(
                                div()
                                    .id("win-close-btn")
                                    .w(px(28.0))
                                    .h(px(26.0))
                                    .rounded_sm()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(c(DIFF_DEL_BG)).text_color(c(ACCENT_ROSE)))
                                    .text_sm()
                                    .text_color(c(TEXT_SECONDARY))
                                    .window_control_area(WindowControlArea::Close)
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation();
                                    })
                                    .on_click(|_, window, _| {
                                        window.remove_window();
                                    })
                                    .child("×"),
                            ),
                    ),
            )
    }

    fn render_activity_rail(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let items = [
            (DomainTab::Agent, "AG", "Agent 工作台"),
            (DomainTab::Terminal, "TM", "终端 (Phase 2)"),
            (DomainTab::Ssh, "SH", "SSH / SFTP (Phase 3)"),
            (DomainTab::Sql, "DB", "SQL (Phase 4)"),
            (DomainTab::Settings, "CF", "设置与观测"),
        ];

        div()
            .w(px(52.0))
            .h_full()
            .bg(c(BG_VOID))
            .border_r_1()
            .border_color(c(BORDER_SUBTLE))
            .py_3()
            .flex()
            .flex_col()
            .items_center()
            .gap_2()
            .children(items.into_iter().map(|(tab, code, _tip)| {
                let active = self.domain == tab;
                div()
                    .id(SharedString::from(format!("rail-{code}")))
                    .w(px(36.0))
                    .h(px(36.0))
                    .rounded_md()
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .bg(if active { c(BG_SELECTED) } else { c(BG_VOID) })
                    .border_1()
                    .border_color(if active {
                        c(ACCENT_CYAN)
                    } else {
                        c(BORDER_SUBTLE)
                    })
                    .hover(|s| s.bg(c(BG_HOVER)))
                    .text_xs()
                    .font_weight(gpui::FontWeight::BOLD)
                    .text_color(if active {
                        c(ACCENT_CYAN)
                    } else {
                        c(TEXT_MUTED)
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.domain = tab;
                        cx.notify();
                    }))
                    .child(code)
            }))
    }

    fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let projects = self.service.list_projects();
        let sessions = self
            .service
            .list_sessions(self.selected_project_id.as_deref());

        div()
            .w(px(272.0))
            .h_full()
            .bg(c(BG_SURFACE))
            .border_r_1()
            .border_color(c(BORDER_SUBTLE))
            .flex()
            .flex_col()
            .child(
                // Projects header
                div()
                    .px_3()
                    .py_2()
                    .border_b_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(c(TEXT_SECONDARY))
                            .child("项目"),
                    )
                    .child(
                        div()
                            .id("add-project-toggle")
                            .px_2()
                            .py_0p5()
                            .rounded_sm()
                            .bg(c(BG_ELEVATED))
                            .cursor_pointer()
                            .hover(|s| s.bg(c(BG_HOVER)))
                            .text_xs()
                            .text_color(c(ACCENT_CYAN))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.show_add_project = !this.show_add_project;
                                cx.notify();
                            }))
                            .child("+ 添加"),
                    ),
            )
            .when(self.show_add_project, |d| {
                d.child(
                    div()
                        .p_2()
                        .border_b_1()
                        .border_color(c(BORDER_SUBTLE))
                        .flex()
                        .flex_col()
                        .gap_1p5()
                        .child(Input::new(&self.project_path_input))
                        .child(
                            div()
                                .id("confirm-add-project")
                                .px_2()
                                .py_1()
                                .rounded_sm()
                                .bg(c(BG_SELECTED))
                                .cursor_pointer()
                                .text_xs()
                                .text_color(c(ACCENT_CYAN))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.confirm_add_project(window, cx);
                                }))
                                .child("确认添加"),
                        ),
                )
            })
            .child(
                // Project list
                div()
                    .max_h(px(150.0))
                    .id("project-list-scroll")
                    .overflow_y_scroll()
                    .border_b_1()
                    .border_color(c(BORDER_SUBTLE))
                    .p_1p5()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .children(projects.into_iter().map(|proj| {
                        let selected = self.selected_project_id.as_deref() == Some(&proj.id);
                        let pid = proj.id.clone();
                        div()
                            .id(SharedString::from(format!("proj-{}", proj.id)))
                            .px_2()
                            .py_1p5()
                            .rounded_md()
                            .cursor_pointer()
                            .bg(if selected {
                                c(BG_SELECTED)
                            } else {
                                c(BG_SURFACE)
                            })
                            .hover(|s| s.bg(c(BG_HOVER)))
                            .flex()
                            .items_center()
                            .justify_between()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.selected_project_id = Some(pid.clone());
                                this.selected_session_id = this
                                    .service
                                    .list_sessions(Some(&pid))
                                    .into_iter()
                                    .next()
                                    .map(|s| s.id);
                                if let Some(sid) = this.selected_session_id.clone() {
                                    this.connect_session(sid, cx);
                                }
                                cx.notify();
                            }))
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(c(TEXT_PRIMARY))
                                    .child(proj.name),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(c(TEXT_MUTED))
                                    .child(proj.env.label()),
                            )
                    })),
            )
            .child(
                // Sessions action header
                div()
                    .px_3()
                    .py_2()
                    .border_b_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(c(TEXT_SECONDARY))
                                    .child(format!("会话 ({})", sessions.len())),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .child(
                                        div()
                                            .id("toggle-wt-btn")
                                            .px_1p5()
                                            .py_0p5()
                                            .rounded_sm()
                                            .cursor_pointer()
                                            .bg(if self.use_worktree_for_new {
                                                c(BG_SELECTED)
                                            } else {
                                                c(BG_ELEVATED)
                                            })
                                            .border_1()
                                            .border_color(if self.use_worktree_for_new {
                                                c(ACCENT_GREEN)
                                            } else {
                                                c(BORDER_SUBTLE)
                                            })
                                            .text_xs()
                                            .text_color(if self.use_worktree_for_new {
                                                c(ACCENT_GREEN)
                                            } else {
                                                c(TEXT_MUTED)
                                            })
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.use_worktree_for_new =
                                                    !this.use_worktree_for_new;
                                                cx.notify();
                                            }))
                                            .child("WT"),
                                    )
                                    .child(
                                        div()
                                            .id("new-session-btn")
                                            .px_2()
                                            .py_0p5()
                                            .rounded_sm()
                                            .bg(c(BG_SELECTED))
                                            .cursor_pointer()
                                            .hover(|s| s.bg(c(BG_HOVER)))
                                            .text_xs()
                                            .text_color(c(ACCENT_CYAN))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.create_new_session(cx);
                                            }))
                                            .child("+ 新建"),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .id("import-native-btn")
                            .px_2()
                            .py_1()
                            .rounded_sm()
                            .bg(c(BG_ELEVATED))
                            .cursor_pointer()
                            .hover(|s| s.bg(c(BG_HOVER)))
                            .text_xs()
                            .text_color(c(TEXT_SECONDARY))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.toggle_native_import(cx);
                            }))
                            .child(if self.show_native_import {
                                "收起本机 agy 历史会话"
                            } else {
                                "导入 / 续接本机 agy 历史会话"
                            }),
                    ),
            )
            .when(self.show_native_import, |d| {
                d.child(
                    div()
                        .max_h(px(180.0))
                        .id("native-import-scroll")
                        .overflow_y_scroll()
                        .bg(c(BG_ELEVATED))
                        .border_b_1()
                        .border_color(c(BORDER_STRONG))
                        .p_2()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .when(self.native_loading, |inner| {
                            inner.child(
                                div()
                                    .text_xs()
                                    .text_color(c(TEXT_MUTED))
                                    .child("正在通过 ACP 查询原生会话..."),
                            )
                        })
                        .children(self.native_sessions.iter().take(12).cloned().map(|item| {
                            let label = item.title.clone();
                            let sid_key = item.session_id.clone();
                            div()
                                .id(SharedString::from(format!("native-{sid_key}")))
                                .px_2()
                                .py_1()
                                .rounded_sm()
                                .bg(c(BG_CARD))
                                .cursor_pointer()
                                .hover(|s| s.bg(c(BG_HOVER)))
                                .text_xs()
                                .text_color(c(TEXT_PRIMARY))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.import_native_session(item.clone(), cx);
                                }))
                                .child(label)
                        })),
                )
            })
            .child(
                // Session list
                div()
                    .flex_1()
                    .id("session-list-scroll")
                    .overflow_y_scroll()
                    .p_1p5()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .children(sessions.into_iter().map(|sess| {
                        let selected = self.selected_session_id.as_deref() == Some(&sess.id);
                        let sid = sess.id.clone();
                        let sid_del = sess.id.clone();
                        let has_wt = sess.worktree_branch.is_some();
                        let ctx_pct = if sess.context_size > 0 {
                            format!(
                                " · {}%",
                                ((sess.context_used as f64 / sess.context_size as f64) * 100.0)
                                    .round() as u32
                            )
                        } else {
                            String::new()
                        };
                        div()
                            .id(SharedString::from(format!("sess-{}", sess.id)))
                            .p_2()
                            .rounded_md()
                            .cursor_pointer()
                            .bg(if selected {
                                c(BG_SELECTED)
                            } else {
                                c(BG_SURFACE)
                            })
                            .border_1()
                            .border_color(if selected {
                                c(BORDER_STRONG)
                            } else {
                                c(BG_SURFACE)
                            })
                            .hover(|s| s.bg(c(BG_HOVER)))
                            .flex()
                            .flex_col()
                            .gap_1()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.selected_session_id = Some(sid.clone());
                                this.connect_session(sid.clone(), cx);
                                if this.drawer_open {
                                    this.refresh_changed_files(cx);
                                }
                            }))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_1()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_1p5()
                                            .child(
                                                div()
                                                    .w(px(7.0))
                                                    .h(px(7.0))
                                                    .rounded_full()
                                                    .bg(status_color(sess.status)),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .font_weight(gpui::FontWeight::MEDIUM)
                                                    .text_color(c(TEXT_PRIMARY))
                                                    .child(sess.title),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .id(SharedString::from(format!("del-{}", sess.id)))
                                            .px_1()
                                            .rounded_sm()
                                            .text_xs()
                                            .text_color(c(TEXT_MUTED))
                                            .hover(|s| s.text_color(c(ACCENT_ROSE)))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                this.delete_session(sid_del.clone(), has_wt, cx);
                                            }))
                                            .child("×"),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .text_xs()
                                    .text_color(c(TEXT_MUTED))
                                    .child(format!("{}{}", sess.status.display_zh(), ctx_pct))
                                    .when_some(sess.worktree_branch, |d, br| {
                                        d.child(
                                            div()
                                                .px_1()
                                                .rounded_sm()
                                                .bg(c(BG_CARD))
                                                .text_color(c(ACCENT_GREEN))
                                                .child(br),
                                        )
                                    }),
                            )
                    })),
            )
    }

    fn render_agent_stage(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let snap = self.current_snapshot();
        let banner = self.banner_message.clone();

        div()
            .flex_1()
            .h_full()
            .bg(c(BG_VOID))
            .flex()
            .flex_col()
            .when_some(banner, |d, msg| {
                d.child(
                    div()
                        .px_4()
                        .py_1p5()
                        .bg(c(DIFF_DEL_BG))
                        .border_b_1()
                        .border_color(c(ACCENT_ROSE))
                        .text_xs()
                        .text_color(c(TEXT_PRIMARY))
                        .child(msg),
                )
            })
            .child(match snap {
                Some(snap) => self.render_active_session(snap, cx).into_any_element(),
                None => div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap_3()
                    .child(
                        div()
                            .text_base()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(c(TEXT_PRIMARY))
                            .child("All-in-One · Agy ACP 原生工作台"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(c(TEXT_MUTED))
                            .child("在左侧点击「+ 新建」开启新会话（可勾选 WT 隔离 Worktree），或导入本机 agy 历史会话。"),
                    )
                    .child(
                        div()
                            .id("empty-new-session")
                            .px_3()
                            .py_1p5()
                            .rounded_md()
                            .bg(c(BG_SELECTED))
                            .border_1()
                            .border_color(c(ACCENT_CYAN))
                            .cursor_pointer()
                            .text_xs()
                            .text_color(c(ACCENT_CYAN))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.create_new_session(cx);
                            }))
                            .child("+ 立即新建 Agy 会话"),
                    )
                    .into_any_element(),
            })
    }

    fn render_active_session(
        &self,
        snap: SessionViewSnapshot,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let is_running = matches!(
            snap.record.status,
            SessionStatus::Running | SessionStatus::Connecting | SessionStatus::WaitingPermission
        );
        let needs_reconnect = !snap.connected
            || matches!(
                snap.record.status,
                SessionStatus::Interrupted | SessionStatus::Error
            );
        let sid_reconnect = snap.record.id.clone();

        let mode_label = snap
            .config
            .mode
            .clone()
            .or_else(|| snap.record.mode_id.clone())
            .unwrap_or_else(|| "default".to_string());
        let model_label = snap
            .config
            .model
            .clone()
            .or_else(|| snap.record.model_id.clone())
            .unwrap_or_else(|| "connecting...".to_string());
        let thought_label = snap
            .config
            .thought_level
            .clone()
            .or_else(|| snap.record.thought_level.clone())
            .unwrap_or_else(|| "high".to_string());

        let ctx_text = if snap.record.context_size > 0 {
            let pct = ((snap.record.context_used as f64 / snap.record.context_size as f64) * 100.0)
                .round() as u32;
            format!(
                "上下文 {} / {} ({}%)",
                format_tokens(snap.record.context_used),
                format_tokens(snap.record.context_size),
                pct
            )
        } else {
            "上下文 --".to_string()
        };
        let total_tok_text = format!(
            "累计 In {} · Out {} · 思考 {} · 缓存 {}",
            format_tokens(snap.record.total_input_tokens),
            format_tokens(snap.record.total_output_tokens),
            format_tokens(snap.record.total_thought_tokens),
            format_tokens(snap.record.total_cached_tokens),
        );

        div()
            .flex_1()
            .h_full()
            .flex()
            .flex_col()
            .child(
                // Session header
                div()
                    .px_4()
                    .py_2()
                    .bg(c(BG_SURFACE))
                    .border_b_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_0p5()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .w(px(8.0))
                                            .h(px(8.0))
                                            .rounded_full()
                                            .bg(status_color(snap.record.status)),
                                    )
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_weight(gpui::FontWeight::SEMIBOLD)
                                            .text_color(c(TEXT_PRIMARY))
                                            .child(snap.record.title.clone()),
                                    )
                                    .when_some(snap.record.worktree_branch.clone(), |d, br| {
                                        d.child(
                                            div()
                                                .px_1p5()
                                                .py_0p5()
                                                .rounded_sm()
                                                .bg(c(BG_CARD))
                                                .text_xs()
                                                .text_color(c(ACCENT_GREEN))
                                                .child(format!("WT: {br}")),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(c(TEXT_MUTED))
                                    .child(snap.record.cwd.clone()),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .when(needs_reconnect, |d| {
                                d.child(
                                    div()
                                        .id("reconnect-session-btn")
                                        .px_2p5()
                                        .py_1()
                                        .rounded_md()
                                        .bg(c(BG_SELECTED))
                                        .border_1()
                                        .border_color(c(ACCENT_AMBER))
                                        .cursor_pointer()
                                        .text_xs()
                                        .text_color(c(ACCENT_AMBER))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.connect_session(sid_reconnect.clone(), cx);
                                        }))
                                        .child("连接 / 原会话续接"),
                                )
                            })
                            .child(
                                div()
                                    .id("open-diff-btn")
                                    .px_2()
                                    .py_1()
                                    .rounded_md()
                                    .bg(c(BG_ELEVATED))
                                    .border_1()
                                    .border_color(c(BORDER_SUBTLE))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(c(BG_HOVER)))
                                    .text_xs()
                                    .text_color(c(TEXT_SECONDARY))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.drawer_open = true;
                                        this.drawer_tab = DrawerTab::Changes;
                                        this.refresh_changed_files(cx);
                                        cx.notify();
                                    }))
                                    .child("变更文件"),
                            ),
                    ),
            )
            .child(
                // Rich scrollable timeline
                div()
                    .flex_1()
                    .id("timeline-scroll")
                    .overflow_y_scroll()
                    .px_5()
                    .py_4()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .when(snap.timeline.is_empty(), |d| {
                        d.child(
                            div()
                                .p_4()
                                .rounded_lg()
                                .bg(c(BG_SURFACE))
                                .border_1()
                                .border_color(c(BORDER_SUBTLE))
                                .text_xs()
                                .text_color(c(TEXT_MUTED))
                                .child(if snap.connected {
                                    "已连接 Agy ACP，直接输入任务即可开始；支持点击文件路径预览、内联 Diff 与实时审批。"
                                } else {
                                    "正在建立 Agy ACP 连接..."
                                }),
                        )
                    })
                    .children(snap.timeline.iter().enumerate().map(|(idx, item)| {
                        self.render_timeline_item(idx, item, &snap.record.cwd, cx)
                            .into_any_element()
                    })),
            )
            .child(
                // Composer + Bottom status strip
                div()
                    .bg(c(BG_SURFACE))
                    .border_t_1()
                    .border_color(c(BORDER_SUBTLE))
                    .px_4()
                    .py_2p5()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .items_end()
                            .gap_2()
                            .child(div().flex_1().child(Textarea::new(&self.composer)))
                            .when(is_running, |d| {
                                d.child(
                                    div()
                                        .id("cancel-turn-btn")
                                        .px_3()
                                        .py_2()
                                        .rounded_md()
                                        .bg(c(DIFF_DEL_BG))
                                        .border_1()
                                        .border_color(c(ACCENT_ROSE))
                                        .cursor_pointer()
                                        .text_xs()
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                        .text_color(c(ACCENT_ROSE))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.cancel_current_turn(cx);
                                        }))
                                        .child("中断"),
                                )
                            })
                            .child(
                                div()
                                    .id("send-prompt-btn")
                                    .px_3p5()
                                    .py_2()
                                    .rounded_md()
                                    .bg(c(BG_SELECTED))
                                    .border_1()
                                    .border_color(c(ACCENT_CYAN))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(c(BG_HOVER)))
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(c(ACCENT_CYAN))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.submit_prompt(window, cx);
                                    }))
                                    .child("发送"),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .text_xs()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_3()
                                    .text_color(c(TEXT_MUTED))
                                    .child(ctx_text)
                                    .child(total_tok_text),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .child(
                                        div()
                                            .id("cycle-mode-btn")
                                            .px_2()
                                            .py_0p5()
                                            .rounded_sm()
                                            .bg(c(BG_ELEVATED))
                                            .border_1()
                                            .border_color(c(BORDER_SUBTLE))
                                            .cursor_pointer()
                                            .hover(|s| s.bg(c(BG_HOVER)))
                                            .text_color(c(ACCENT_AMBER))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.cycle_config("mode", cx);
                                            }))
                                            .child(mode_label),
                                    )
                                    .child(
                                        div()
                                            .id("cycle-model-btn")
                                            .px_2()
                                            .py_0p5()
                                            .rounded_sm()
                                            .bg(c(BG_ELEVATED))
                                            .border_1()
                                            .border_color(c(BORDER_SUBTLE))
                                            .cursor_pointer()
                                            .hover(|s| s.bg(c(BG_HOVER)))
                                            .text_color(c(ACCENT_CYAN))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.cycle_config("model", cx);
                                            }))
                                            .child(model_label),
                                    )
                                    .child(
                                        div()
                                            .id("cycle-thought-btn")
                                            .px_2()
                                            .py_0p5()
                                            .rounded_sm()
                                            .bg(c(BG_ELEVATED))
                                            .border_1()
                                            .border_color(c(BORDER_SUBTLE))
                                            .cursor_pointer()
                                            .hover(|s| s.bg(c(BG_HOVER)))
                                            .text_color(c(ACCENT_INDIGO))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.cycle_config("thought_level", cx);
                                            }))
                                            .child(thought_label),
                                    ),
                            ),
                    ),
            )
    }

    fn render_timeline_item(
        &self,
        idx: usize,
        item: &TimelineItem,
        cwd: &str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        match item {
            TimelineItem::UserMessage {
                text, image_paths, ..
            } => div()
                .p_3()
                .rounded_lg()
                .bg(c(BG_SELECTED))
                .border_1()
                .border_color(c(BORDER_STRONG))
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .text_xs()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(c(ACCENT_CYAN))
                        .child("> 你"),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(c(TEXT_PRIMARY))
                        .child(text.clone()),
                )
                .when(!image_paths.is_empty(), |d| {
                    d.child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_2()
                            .children(image_paths.iter().map(|p| {
                                img(PathBuf::from(p))
                                    .max_h(px(160.0))
                                    .rounded_md()
                            })),
                    )
                })
                .into_any_element(),

            TimelineItem::Thought { id, text } => {
                let key = format!("{idx}-{id}");
                let expanded = self.expanded_thoughts.contains(&key);
                let toggle_key = key.clone();
                let preview: String = text.lines().next().unwrap_or("").chars().take(90).collect();

                div()
                    .px_3()
                    .py_2()
                    .rounded_md()
                    .bg(c(BG_SURFACE))
                    .border_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .child(
                        div()
                            .id(SharedString::from(format!("thought-{key}")))
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .justify_between()
                            .text_xs()
                            .text_color(c(TEXT_MUTED))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if !this.expanded_thoughts.remove(&toggle_key) {
                                    this.expanded_thoughts.insert(toggle_key.clone());
                                }
                                cx.notify();
                            }))
                            .child(format!("◆ 思考过程 · {preview}"))
                            .child(if expanded { "收起" } else { "展开" }),
                    )
                    .when(expanded, |d| {
                        d.child(
                            div()
                                .text_xs()
                                .text_color(c(TEXT_SECONDARY))
                                .child(text.clone()),
                        )
                    })
                    .into_any_element()
            }

            TimelineItem::AssistantMessage { text, .. } => {
                let inline_images = extract_existing_image_paths(text, cwd);
                let weak_app = cx.entity().downgrade();

                div()
                    .p_3()
                    .rounded_lg()
                    .bg(c(BG_SURFACE))
                    .border_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        TextView::markdown(
                            SharedString::from(format!("md-{idx}")),
                            text.clone(),
                        )
                        .selectable(true)
                        .on_link_click(move |href, _ev, _window, cx| {
                            let target = href.to_string();
                            if target.starts_with("http://") || target.starts_with("https://") {
                                cx.open_url(&target);
                                return;
                            }
                            if let Some(app) = weak_app.upgrade() {
                                app.update(cx, |this, cx| {
                                    this.open_preview(target, false, cx);
                                });
                            }
                        }),
                    )
                    .when(!inline_images.is_empty(), |d| {
                        d.child(
                            div()
                                .flex()
                                .flex_wrap()
                                .gap_2()
                                .pt_1()
                                .children(inline_images.into_iter().enumerate().map(|(i, p)| {
                                    let click_p = p.clone();
                                    div()
                                        .id(SharedString::from(format!("inline-img-{idx}-{i}")))
                                        .cursor_pointer()
                                        .rounded_md()
                                        .border_1()
                                        .border_color(c(BORDER_STRONG))
                                        .p_1()
                                        .bg(c(BG_CARD))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.open_preview(click_p.clone(), false, cx);
                                        }))
                                        .child(
                                            img(PathBuf::from(p))
                                                .max_h(px(220.0))
                                                .rounded_sm(),
                                        )
                                })),
                        )
                    })
                    .into_any_element()
            }

            TimelineItem::ToolCall(tc) => self.render_tool_card(idx, tc, cx).into_any_element(),

            TimelineItem::Permission {
                request,
                resolved_option,
            } => {
                let req_id = request.request_id.clone();
                div()
                    .p_3()
                    .rounded_lg()
                    .bg(c(BG_CARD))
                    .border_1()
                    .border_color(if resolved_option.is_some() {
                        c(BORDER_SUBTLE)
                    } else {
                        c(ACCENT_AMBER)
                    })
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::BOLD)
                                    .text_color(c(ACCENT_AMBER))
                                    .child(format!(
                                        "需要审批 · {} {}",
                                        request.tool_call.name,
                                        request.tool_call.title.clone().unwrap_or_default()
                                    )),
                            )
                            .when_some(resolved_option.clone(), |d, chosen| {
                                d.child(
                                    div()
                                        .text_xs()
                                        .text_color(c(ACCENT_GREEN))
                                        .child(format!("已选择: {chosen}")),
                                )
                            }),
                    )
                    .when_some(request.tool_call.raw_input.as_ref(), |d, inp| {
                        let summary = serde_json::to_string_pretty(inp).unwrap_or_default();
                        d.child(
                            div()
                                .p_2()
                                .rounded_md()
                                .bg(c(BG_VOID))
                                .text_xs()
                                .text_color(c(TEXT_SECONDARY))
                                .child(summary),
                        )
                    })
                    .when(resolved_option.is_none(), |d| {
                        d.child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .children(request.options.iter().map(|opt| {
                                    let opt_id = opt.option_id.clone();
                                    let req_id_btn = req_id.clone();
                                    let is_deny = opt
                                        .kind
                                        .as_deref()
                                        .is_some_and(|k| k.contains("reject"))
                                        || opt.option_id.contains("deny");
                                    div()
                                        .id(SharedString::from(format!(
                                            "perm-{idx}-{}",
                                            opt.option_id
                                        )))
                                        .px_3()
                                        .py_1()
                                        .rounded_md()
                                        .cursor_pointer()
                                        .bg(if is_deny {
                                            c(DIFF_DEL_BG)
                                        } else {
                                            c(DIFF_ADD_BG)
                                        })
                                        .border_1()
                                        .border_color(if is_deny {
                                            c(ACCENT_ROSE)
                                        } else {
                                            c(ACCENT_GREEN)
                                        })
                                        .text_xs()
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                        .text_color(if is_deny {
                                            c(ACCENT_ROSE)
                                        } else {
                                            c(ACCENT_GREEN)
                                        })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.respond_permission(
                                                req_id_btn.clone(),
                                                opt_id.clone(),
                                                cx,
                                            );
                                        }))
                                        .child(opt.name.clone())
                                })),
                        )
                    })
                    .into_any_element()
            }

            TimelineItem::SystemNotice { level, message } => {
                let border = match level {
                    NoticeLevel::Info => c(ACCENT_CYAN),
                    NoticeLevel::Warning => c(ACCENT_AMBER),
                    NoticeLevel::Error => c(ACCENT_ROSE),
                };
                div()
                    .px_3()
                    .py_2()
                    .rounded_md()
                    .bg(c(BG_ELEVATED))
                    .border_1()
                    .border_color(border)
                    .text_xs()
                    .text_color(c(TEXT_PRIMARY))
                    .child(message.clone())
                    .into_any_element()
            }
        }
    }

    fn render_tool_card(
        &self,
        idx: usize,
        tc: &ToolCallState,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let key = format!("{idx}-{}", tc.tool_call_id);
        let expanded = self.expanded_tools.contains(&key);
        let toggle_key = key.clone();
        let dot_color = match tc.status.as_str() {
            "completed" => c(ACCENT_GREEN),
            "failed" | "error" => c(ACCENT_ROSE),
            _ => c(ACCENT_CYAN),
        };
        let header_title = tc
            .title
            .clone()
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| tc.name.clone());

        div()
            .p_2p5()
            .rounded_md()
            .bg(c(BG_CARD))
            .border_1()
            .border_color(c(BORDER_SUBTLE))
            .flex()
            .flex_col()
            .gap_1p5()
            .child(
                div()
                    .id(SharedString::from(format!("tool-hdr-{key}")))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_between()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.expanded_tools.remove(&toggle_key) {
                            this.expanded_tools.insert(toggle_key.clone());
                        }
                        cx.notify();
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(div().w(px(7.0)).h(px(7.0)).rounded_full().bg(dot_color))
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(c(ACCENT_CYAN))
                                    .child(tc.name.clone()),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(c(TEXT_PRIMARY))
                                    .child(header_title),
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(c(TEXT_MUTED))
                            .child(format!(
                                "{} · {}",
                                tc.status,
                                if expanded { "收起" } else { "详情" }
                            )),
                    ),
            )
            .when(!tc.locations.is_empty(), |d| {
                d.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_1()
                        .children(tc.locations.iter().enumerate().map(|(li, loc)| {
                            let path_click = loc.path.clone();
                            let label = match loc.line {
                                Some(ln) => format!("{}:{ln}", loc.path),
                                None => loc.path.clone(),
                            };
                            div()
                                .id(SharedString::from(format!("loc-{key}-{li}")))
                                .px_1p5()
                                .py_0p5()
                                .rounded_sm()
                                .bg(c(BG_VOID))
                                .cursor_pointer()
                                .hover(|s| s.bg(c(BG_HOVER)))
                                .text_xs()
                                .text_color(c(ACCENT_CYAN))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.open_preview(path_click.clone(), false, cx);
                                }))
                                .child(label)
                        })),
                )
            })
            .when_some(tc.diff_preview.as_ref(), |d, diff| {
                d.child(render_diff_block(diff))
            })
            .when(expanded, |d| {
                d.when_some(tc.raw_output.as_ref(), |inner, out| {
                    let clipped: String = out.chars().take(2000).collect();
                    inner.child(
                        div()
                            .p_2()
                            .rounded_sm()
                            .bg(c(BG_VOID))
                            .text_xs()
                            .text_color(c(TEXT_SECONDARY))
                            .child(clipped),
                    )
                })
            })
    }

    fn render_right_drawer(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .w(px(380.0))
            .h_full()
            .bg(c(BG_SURFACE))
            .border_l_1()
            .border_color(c(BORDER_SUBTLE))
            .flex()
            .flex_col()
            .child(
                div()
                    .px_3()
                    .py_2()
                    .border_b_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .id("drawer-tab-preview")
                                    .px_2()
                                    .py_0p5()
                                    .rounded_sm()
                                    .cursor_pointer()
                                    .bg(if self.drawer_tab == DrawerTab::Preview {
                                        c(BG_SELECTED)
                                    } else {
                                        c(BG_SURFACE)
                                    })
                                    .text_xs()
                                    .text_color(c(TEXT_PRIMARY))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.drawer_tab = DrawerTab::Preview;
                                        cx.notify();
                                    }))
                                    .child("文件 / 图片预览"),
                            )
                            .child(
                                div()
                                    .id("drawer-tab-changes")
                                    .px_2()
                                    .py_0p5()
                                    .rounded_sm()
                                    .cursor_pointer()
                                    .bg(if self.drawer_tab == DrawerTab::Changes {
                                        c(BG_SELECTED)
                                    } else {
                                        c(BG_SURFACE)
                                    })
                                    .text_xs()
                                    .text_color(c(TEXT_PRIMARY))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.drawer_tab = DrawerTab::Changes;
                                        this.refresh_changed_files(cx);
                                        cx.notify();
                                    }))
                                    .child(format!("变更 ({})", self.changed_files.len())),
                            ),
                    )
                    .child(
                        div()
                            .id("close-drawer-btn")
                            .cursor_pointer()
                            .text_xs()
                            .text_color(c(TEXT_MUTED))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.drawer_open = false;
                                cx.notify();
                            }))
                            .child("×"),
                    ),
            )
            .child(match self.drawer_tab {
                DrawerTab::Preview => div()
                    .flex_1()
                    .id("preview-scroll")
                    .overflow_y_scroll()
                    .p_3()
                    .child(match &self.preview {
                        None => div()
                            .text_xs()
                            .text_color(c(TEXT_MUTED))
                            .child("点击对话中的任意文件路径、图片或变更文件即可在此预览。")
                            .into_any_element(),
                        Some(PreviewContent::Image { path, host_path }) => div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(c(ACCENT_CYAN))
                                    .child(path.clone()),
                            )
                            .child(img(host_path.clone()).w_full().rounded_md())
                            .into_any_element(),
                        Some(PreviewContent::Text {
                            path,
                            content,
                            is_diff,
                        }) => div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(c(ACCENT_CYAN))
                                    .child(path.clone()),
                            )
                            .child(if *is_diff {
                                render_diff_block(content).into_any_element()
                            } else {
                                div()
                                    .p_2()
                                    .rounded_md()
                                    .bg(c(BG_VOID))
                                    .text_xs()
                                    .text_color(c(TEXT_SECONDARY))
                                    .child(content.clone())
                                    .into_any_element()
                            })
                            .into_any_element(),
                        Some(PreviewContent::Error { path, message }) => div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(div().text_xs().text_color(c(ACCENT_ROSE)).child(path.clone()))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(c(TEXT_MUTED))
                                    .child(message.clone()),
                            )
                            .into_any_element(),
                    })
                    .into_any_element(),

                DrawerTab::Changes => div()
                    .flex_1()
                    .id("changes-scroll")
                    .overflow_y_scroll()
                    .p_2()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .when(self.changed_files.is_empty(), |d| {
                        d.child(
                            div()
                                .p_2()
                                .text_xs()
                                .text_color(c(TEXT_MUTED))
                                .child("当前工作区暂无未提交变更。"),
                        )
                    })
                    .children(self.changed_files.iter().enumerate().map(|(i, f)| {
                        let rel = f.path.clone();
                        div()
                            .id(SharedString::from(format!("chg-{i}")))
                            .px_2()
                            .py_1p5()
                            .rounded_md()
                            .bg(c(BG_CARD))
                            .cursor_pointer()
                            .hover(|s| s.bg(c(BG_HOVER)))
                            .flex()
                            .items_center()
                            .gap_2()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.open_preview(rel.clone(), true, cx);
                            }))
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::BOLD)
                                    .text_color(c(ACCENT_AMBER))
                                    .child(f.status.clone()),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(c(TEXT_PRIMARY))
                                    .child(f.path.clone()),
                            )
                    }))
                    .into_any_element(),
            })
    }

    fn render_settings_view(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let health = self.service.cli_health();
        let quota = self.service.quota();
        let commands = self
            .current_snapshot()
            .map(|s| s.commands)
            .unwrap_or_default();

        div()
            .flex_1()
            .h_full()
            .id("settings-scroll")
            .overflow_y_scroll()
            .bg(c(BG_VOID))
            .p_6()
            .flex()
            .flex_col()
            .gap_4()
            .child(
                div()
                    .text_lg()
                    .font_weight(gpui::FontWeight::BOLD)
                    .text_color(c(TEXT_PRIMARY))
                    .child("Agy CLI 健康状态、配额与原生配置概览"),
            )
            .child(
                div()
                    .p_4()
                    .rounded_lg()
                    .bg(c(BG_SURFACE))
                    .border_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(c(TEXT_PRIMARY))
                                    .child("1. 本机 / WSL Agy CLI 探测"),
                            )
                            .child(
                                div()
                                    .id("settings-reprobe-btn")
                                    .px_2p5()
                                    .py_1()
                                    .rounded_md()
                                    .bg(c(BG_SELECTED))
                                    .cursor_pointer()
                                    .text_xs()
                                    .text_color(c(ACCENT_CYAN))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        let env = this.current_project_env();
                                        this.service.spawn_refresh_cli_health(env);
                                        cx.notify();
                                    }))
                                    .child("重新探测"),
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(c(TEXT_SECONDARY))
                            .child(format!(
                                "状态: {} · 路径: {} · 版本: {} · 订阅: {}",
                                if health.installed { "已就绪" } else { "未找到" },
                                health.binary_path.as_deref().unwrap_or("--"),
                                health.version.as_deref().unwrap_or("--"),
                                health.tier_name.as_deref().unwrap_or("--"),
                            )),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(c(TEXT_MUTED))
                            .child("配置策略：完全复用本机 agy 登录态、MCP、Skills 与 Rules（~/.gemini/antigravity-cli/）。"),
                    ),
            )
            .child(
                div()
                    .p_4()
                    .rounded_lg()
                    .bg(c(BG_SURFACE))
                    .border_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(c(TEXT_PRIMARY))
                            .child("2. 账号配额快照（5h / Weekly）"),
                    )
                    .children(quota.into_iter().flat_map(|q| q.groups).map(|g| {
                        div()
                            .p_2p5()
                            .rounded_md()
                            .bg(c(BG_CARD))
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(c(ACCENT_CYAN))
                                    .child(g.name),
                            )
                            .children(g.buckets.into_iter().map(|b| {
                                div()
                                    .text_xs()
                                    .text_color(c(TEXT_SECONDARY))
                                    .child(format!(
                                        "{}: 剩余 {}  {}",
                                        b.name,
                                        format_pct(b.remaining_fraction),
                                        b.reset_time
                                            .map(|t| format!("(重置: {t})"))
                                            .unwrap_or_default()
                                    ))
                            }))
                    })),
            )
            .child(
                div()
                    .p_4()
                    .rounded_lg()
                    .bg(c(BG_SURFACE))
                    .border_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(c(TEXT_PRIMARY))
                            .child(format!("3. 已透传斜杠命令与 Skills ({})", commands.len())),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_1p5()
                            .children(commands.into_iter().map(|cmd| {
                                div()
                                    .px_2()
                                    .py_0p5()
                                    .rounded_sm()
                                    .bg(c(BG_CARD))
                                    .text_xs()
                                    .text_color(c(TEXT_SECONDARY))
                                    .child(format!("/{}", cmd.name))
                            })),
                    ),
            )
    }

    fn render_roadmap_placeholder(&self, title: &str, desc: &str) -> impl IntoElement {
        div()
            .flex_1()
            .h_full()
            .bg(c(BG_VOID))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_2()
            .child(
                div()
                    .text_base()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(c(TEXT_PRIMARY))
                    .child(title.to_string()),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(c(TEXT_MUTED))
                    .child(desc.to_string()),
            )
    }
}

impl Render for AioApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        window_border().child(
            div()
                .size_full()
                .bg(c(BG_VOID))
                .text_color(c(TEXT_PRIMARY))
                .flex()
                .flex_col()
                .on_key_down(|ev: &KeyDownEvent, window, _cx| {
                    if ev.keystroke.key == "f11" {
                        window.toggle_fullscreen();
                    }
                })
                .child(self.render_top_bar(window, cx))
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .flex()
                        .child(self.render_activity_rail(cx))
                        .child(match self.domain {
                            DomainTab::Agent => div()
                                .flex_1()
                                .min_w_0()
                                .h_full()
                                .flex()
                                .child(self.render_sidebar(cx))
                                .child(self.render_agent_stage(cx))
                                .when(self.drawer_open, |d| d.child(self.render_right_drawer(cx)))
                                .into_any_element(),
                            DomainTab::Terminal => self
                                .render_roadmap_placeholder(
                                    "本地 / WSL 原生终端（Phase 2）",
                                    "将基于 alacritty_terminal + portable-pty 落地，并支持报错一键发给 Agy。",
                                )
                                .into_any_element(),
                            DomainTab::Ssh => self
                                .render_roadmap_placeholder(
                                    "SSH / SFTP / 隧道工作区（Phase 3）",
                                    "参考 iShell：基于纯 Rust russh + Keychain 凭证管理，直接复用终端画布与端口转发隧道。",
                                )
                                .into_any_element(),
                            DomainTab::Sql => self
                                .render_roadmap_placeholder(
                                    "SQL 数据库工作区（Phase 4）",
                                    "参考 iShell：支持 MySQL / PostgreSQL / SQLite、虚拟滚动结果集与一键复用 SSH 隧道。",
                                )
                                .into_any_element(),
                            DomainTab::Settings => self.render_settings_view(cx).into_any_element(),
                        }),
                ),
        )
    }
}

fn render_diff_block(diff: &str) -> impl IntoElement {
    div()
        .p_2()
        .rounded_md()
        .bg(c(BG_VOID))
        .border_1()
        .border_color(c(BORDER_SUBTLE))
        .flex()
        .flex_col()
        .gap_0p5()
        .children(diff.lines().take(120).map(|line| {
            let (bg, fg) = if line.starts_with('+') && !line.starts_with("+++") {
                (c(DIFF_ADD_BG), c(ACCENT_GREEN))
            } else if line.starts_with('-') && !line.starts_with("---") {
                (c(DIFF_DEL_BG), c(ACCENT_ROSE))
            } else if line.starts_with("@@") {
                (c(BG_VOID), c(ACCENT_CYAN))
            } else {
                (c(BG_VOID), c(TEXT_SECONDARY))
            };
            div()
                .px_1p5()
                .bg(bg)
                .text_xs()
                .text_color(fg)
                .child(line.to_string())
        }))
}

fn extract_existing_image_paths(markdown: &str, cwd: &str) -> Vec<String> {
    let mut found = Vec::new();
    for token in markdown.split_whitespace() {
        let cleaned = token.trim_matches(|ch: char| {
            matches!(ch, '(' | ')' | '[' | ']' | '"' | '\'' | '`' | ',' | ';' | '<' | '>')
        });
        let candidate = cleaned.strip_prefix("file://").unwrap_or(cleaned);
        if !is_image_path(candidate) {
            continue;
        }
        let full = if candidate.starts_with('/') {
            candidate.to_string()
        } else {
            format!("{}/{}", cwd.trim_end_matches('/'), candidate)
        };
        if std::path::Path::new(&full).exists() && !found.contains(&full) {
            found.push(full);
        }
    }
    found
}
