use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use aio_agent_agy::{ChangedFile, NativeSessionSummary, RpcId, SlashCommandInfo};
use aio_platform::ExecutionEnv;
use aio_workbench::{PreviewContent, SessionViewSnapshot, WorkbenchEvent, WorkbenchService};
use gpui::{
    AppContext, Context, Entity, InteractiveElement, IntoElement, KeyDownEvent, Keystroke,
    ParentElement, Render, ScrollHandle, StatefulInteractiveElement, Styled, Subscription, Window,
    div, prelude::FluentBuilder as _, px,
};
use gpui_component::input::{InputEvent, InputState, TextareaState};
use gpui_component::{window_border, window_corner_radii};

use crate::theme::{
    ACCENT_BLUE, BG_CANVAS, BG_CARD, BG_HOVER, BORDER_STRONG, IconName, SIDEBAR_WIDTH,
    TEXT_PRIMARY, c, icon, tip,
};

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

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActiveModal {
    AddProject,
    NewSession { project_id: String },
    ImportNative { project_id: String },
    CommandPalette,
    Usage,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModalErrorField {
    ProjectName,
    ProjectPath,
    WorktreeRepos,
    General,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModalError {
    pub field: ModalErrorField,
    pub message: String,
}

pub struct AioApp {
    pub service: Arc<WorkbenchService>,
    pub domain: DomainTab,
    pub selected_project_id: Option<String>,
    pub selected_session_id: Option<String>,
    pub expanded_projects: HashSet<String>,

    pub composer: Entity<TextareaState>,
    pub project_path_input: Entity<InputState>,
    pub project_name_input: Entity<InputState>,
    pub session_title_input: Entity<InputState>,
    pub worktree_branch_input: Entity<InputState>,
    pub search_input: Entity<InputState>,
    _subscriptions: Vec<Subscription>,

    pub sidebar_open: bool,
    pub sidebar_seam_hovered: bool,
    pub active_modal: Option<ActiveModal>,
    pub modal_error: Option<ModalError>,
    pub new_project_env: ExecutionEnv,
    pub show_hidden_dirs: bool,
    pub wsl_distros: Vec<String>,
    pub use_worktree_for_new: bool,
    pub selected_worktree_repos: HashSet<String>,
    pub native_sessions: Vec<NativeSessionSummary>,
    pub native_loading: bool,

    pub expanded_thoughts: HashSet<String>,
    pub expanded_tools: HashSet<String>,
    pub slash_selected_idx: usize,
    pub slash_scroll_handle: ScrollHandle,
    pub timeline_scroll_handle: ScrollHandle,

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
        let expanded_projects: HashSet<String> = projects.iter().map(|p| p.id.clone()).collect();
        let selected_project_id = projects.first().map(|p| p.id.clone());
        let selected_session_id = selected_project_id
            .as_deref()
            .and_then(|pid| service.list_sessions(Some(pid)).into_iter().next())
            .map(|s| s.id);

        let composer = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(2, 7)
                .submit_on_enter(true)
                .placeholder("输入任务或 / 命令，Enter 发送 · Shift+Enter 换行")
        });
        let project_path_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("/home/user/repo")
        });
        let project_name_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("例如 all-in-one")
        });
        let session_title_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("自动生成")
        });
        let worktree_branch_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("feat/auth-refactor")
        });
        let search_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("搜索会话或快速操作...")
        });

        let sub_composer = cx.subscribe_in(
            &composer,
            window,
            |this, _state, event: &InputEvent, window, cx| match event {
                InputEvent::Change => {
                    this.slash_selected_idx = 0;
                    this.slash_scroll_handle.scroll_to_item(0);
                    cx.notify();
                }
                InputEvent::PressEnter { shift: false, .. } => {
                    this.submit_prompt(window, cx);
                }
                _ => {}
            },
        );
        let sub_project_path = cx.subscribe_in(
            &project_path_input,
            window,
            |this, _state, event: &InputEvent, window, cx| match event {
                InputEvent::Change => {
                    this.modal_error = None;
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => {
                    this.confirm_add_project(window, cx);
                }
                _ => {}
            },
        );
        let sub_project_name = cx.subscribe_in(
            &project_name_input,
            window,
            |this, _state, event: &InputEvent, _window, cx| {
                if matches!(event, InputEvent::Change) {
                    this.modal_error = None;
                    cx.notify();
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

        let weak_keys = cx.entity().downgrade();
        let sub_keys = cx.intercept_keystrokes(move |ev, window, cx| {
            let Some(app) = weak_keys.upgrade() else {
                return;
            };
            let handled = app.update(cx, |this, cx| {
                this.handle_slash_keystroke(&ev.keystroke, window, cx)
            });
            if handled {
                window.prevent_default();
                cx.stop_propagation();
            }
        });

        // Discover WSL distros asynchronously for the Add Workspace modal
        let svc_wsl = Arc::clone(&service);
        cx.spawn(async move |this, cx| {
            let rt = svc_wsl.runtime().clone();
            let distros = rt
                .spawn(async move { ExecutionEnv::discover_wsl_distros().await })
                .await
                .unwrap_or_default();
            if !distros.is_empty() {
                let _ = this.update(cx, |app, cx| {
                    app.wsl_distros = distros;
                    cx.notify();
                });
            }
        })
        .detach();

        let mut rx = service.subscribe();
        cx.spawn(async move |this, cx| {
            loop {
                match rx.try_recv() {
                    Ok(ev) => {
                        let refresh_changes = matches!(ev, WorkbenchEvent::SessionUpdated { .. });
                        let _ = this.update(cx, |app, cx| {
                            if refresh_changes {
                                // Auto-follow bottom during streaming unless user scrolled up
                                let cur_y = f32::from(app.timeline_scroll_handle.offset().y);
                                let max_y = f32::from(app.timeline_scroll_handle.max_offset().y);
                                if max_y <= 1.0 || (-cur_y) >= (max_y - 96.0) {
                                    app.timeline_scroll_handle.scroll_to_bottom();
                                }
                                if app.inspector_open && app.inspector_tab == InspectorTab::Changes
                                {
                                    app.refresh_changed_files(cx);
                                }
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
            expanded_projects,
            composer,
            project_path_input,
            project_name_input,
            session_title_input,
            worktree_branch_input,
            search_input,
            _subscriptions: vec![
                sub_composer,
                sub_project_path,
                sub_project_name,
                sub_search,
                sub_keys,
            ],
            sidebar_open: true,
            sidebar_seam_hovered: false,
            active_modal: None,
            modal_error: None,
            new_project_env: ExecutionEnv::Local,
            show_hidden_dirs: false,
            wsl_distros: Vec::new(),
            use_worktree_for_new: false,
            selected_worktree_repos: HashSet::new(),
            native_sessions: Vec::new(),
            native_loading: false,
            expanded_thoughts: HashSet::new(),
            expanded_tools: HashSet::new(),
            slash_selected_idx: 0,
            slash_scroll_handle: ScrollHandle::new(),
            timeline_scroll_handle: ScrollHandle::new(),
            inspector_open: false,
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

    pub fn close_modal(&mut self, cx: &mut Context<Self>) {
        self.active_modal = None;
        self.modal_error = None;
        cx.notify();
    }

    pub fn open_command_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.modal_error = None;
        self.active_modal = Some(ActiveModal::CommandPalette);
        self.search_input.update(cx, |st, cx| {
            st.set_value("", window, cx);
        });
        cx.notify();
    }

    pub fn open_usage_modal(&mut self, cx: &mut Context<Self>) {
        let env = self.current_project_env();
        self.service.spawn_refresh_quota(env);
        self.modal_error = None;
        self.active_modal = Some(ActiveModal::Usage);
        cx.notify();
    }

    pub fn open_add_project_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let start_dir = self
            .selected_project_id
            .as_deref()
            .and_then(|pid| self.service.get_project(pid))
            .and_then(|p| Path::new(&p.root_path).parent().map(|d| d.to_string_lossy().into_owned()))
            .or_else(|| std::env::var("HOME").ok())
            .unwrap_or_else(|| "/".to_string());

        self.modal_error = None;
        self.new_project_env = ExecutionEnv::Local;
        self.active_modal = Some(ActiveModal::AddProject);
        self.project_path_input.update(cx, |st, cx| {
            st.set_value(start_dir, window, cx);
        });
        self.project_name_input.update(cx, |st, cx| {
            st.set_value("", window, cx);
        });
        cx.notify();
    }

    pub fn set_browse_dir(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        self.modal_error = None;
        self.project_path_input.update(cx, |st, cx| {
            st.set_value(path, window, cx);
        });
        cx.notify();
    }

    pub fn browse_home_dir(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let home = std::env::var("HOME").unwrap_or_else(|_| "/".to_string());
        self.set_browse_dir(home, window, cx);
    }

    pub fn browse_parent_dir(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let cur = self.project_path_input.read(cx).value().to_string();
        let parent = Path::new(cur.trim())
            .parent()
            .map(|p| p.to_string_lossy().into_owned())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "/".to_string());
        self.set_browse_dir(parent, window, cx);
    }

    pub fn open_new_session_modal(
        &mut self,
        project_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.selected_project_id = Some(project_id.clone());
        self.expanded_projects.insert(project_id.clone());
        self.modal_error = None;
        self.selected_worktree_repos.clear();
        self.active_modal = Some(ActiveModal::NewSession { project_id });
        self.session_title_input.update(cx, |st, cx| {
            st.set_value("", window, cx);
        });
        self.worktree_branch_input.update(cx, |st, cx| {
            st.set_value("", window, cx);
        });
        cx.notify();
    }

    pub fn open_new_session_modal_for_current(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(pid) = self.selected_project_id.clone() {
            self.open_new_session_modal(pid, window, cx);
        } else {
            self.open_add_project_modal(window, cx);
        }
    }

    pub fn open_import_native_modal(&mut self, project_id: String, cx: &mut Context<Self>) {
        self.selected_project_id = Some(project_id.clone());
        self.expanded_projects.insert(project_id.clone());
        self.modal_error = None;
        self.active_modal = Some(ActiveModal::ImportNative {
            project_id: project_id.clone(),
        });
        self.native_loading = true;
        self.native_sessions.clear();
        cx.notify();

        let svc = Arc::clone(&self.service);
        cx.spawn(async move |this, cx| {
            let rt = svc.runtime().clone();
            let res = rt
                .spawn(async move { svc.list_native_sessions(&project_id).await })
                .await;
            let _ = this.update(cx, |app, cx| {
                app.native_loading = false;
                match res {
                    Ok(Ok(list)) => app.native_sessions = list,
                    Ok(Err(err)) => {
                        app.modal_error = Some(ModalError {
                            field: ModalErrorField::General,
                            message: format!("读取历史对话失败: {err}"),
                        });
                    }
                    Err(err) => {
                        app.modal_error = Some(ModalError {
                            field: ModalErrorField::General,
                            message: format!("读取历史对话异常: {err}"),
                        });
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn confirm_add_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.project_name_input.read(cx).value().trim().to_string();
        if name.is_empty() {
            self.modal_error = Some(ModalError {
                field: ModalErrorField::ProjectName,
                message: "请输入项目名称".to_string(),
            });
            cx.notify();
            return;
        }
        let path = self.project_path_input.read(cx).value().trim().to_string();
        if path.is_empty() {
            self.modal_error = Some(ModalError {
                field: ModalErrorField::ProjectPath,
                message: "请选择或输入项目目录".to_string(),
            });
            cx.notify();
            return;
        }
        if matches!(self.new_project_env, ExecutionEnv::Local) && !Path::new(&path).is_dir() {
            self.modal_error = Some(ModalError {
                field: ModalErrorField::ProjectPath,
                message: "目录不存在或不是有效文件夹".to_string(),
            });
            cx.notify();
            return;
        }

        match self
            .service
            .add_project(name, path, self.new_project_env.clone())
        {
            Ok(proj) => {
                self.selected_project_id = Some(proj.id.clone());
                self.expanded_projects.insert(proj.id);
                self.active_modal = None;
                self.modal_error = None;
                self.project_name_input.update(cx, |st, cx| {
                    st.set_value("", window, cx);
                });
            }
            Err(err) => {
                self.modal_error = Some(ModalError {
                    field: ModalErrorField::General,
                    message: format!("添加项目失败: {err}"),
                });
            }
        }
        cx.notify();
    }

    pub fn confirm_create_session(
        &mut self,
        project_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let title_raw = self.session_title_input.read(cx).value().trim().to_string();
        let branch_raw = self
            .worktree_branch_input
            .read(cx)
            .value()
            .trim()
            .to_string();
        let title = if title_raw.is_empty() {
            None
        } else {
            Some(title_raw)
        };
        let branch = if branch_raw.is_empty() {
            None
        } else {
            Some(branch_raw)
        };
        let use_wt = self.use_worktree_for_new;
        let mut selected_repos: Vec<String> = self.selected_worktree_repos.iter().cloned().collect();
        selected_repos.sort();

        if use_wt
            && matches!(
                self.service.project_repo_kind(&project_id),
                aio_agent_agy::RepoKind::MultiRepo(_)
            )
            && selected_repos.is_empty()
        {
            self.modal_error = Some(ModalError {
                field: ModalErrorField::WorktreeRepos,
                message: "请至少勾选一个子仓库".to_string(),
            });
            cx.notify();
            return;
        }

        let svc = Arc::clone(&self.service);
        self.modal_error = None;
        self.session_title_input.update(cx, |st, cx| {
            st.set_value("", window, cx);
        });
        self.worktree_branch_input.update(cx, |st, cx| {
            st.set_value("", window, cx);
        });

        cx.spawn(async move |this, cx| {
            let rt = svc.runtime().clone();
            let pid_inner = project_id.clone();
            let handle = rt.spawn(async move {
                let rec = svc
                    .create_session(&pid_inner, title, use_wt, branch, selected_repos)
                    .await?;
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
                        app.active_modal = None;
                        app.modal_error = None;
                        app.domain = DomainTab::Agent;
                        app.selected_project_id = Some(project_id);
                        app.selected_session_id = Some(rec.id);
                        app.refresh_changed_files(cx);
                        cx.notify();
                    });
                }
                Ok(Err(err)) => {
                    let _ = this.update(cx, |app, cx| {
                        app.modal_error = Some(ModalError {
                            field: ModalErrorField::General,
                            message: format!("创建会话失败: {err}"),
                        });
                        cx.notify();
                    });
                }
                Err(err) => {
                    let _ = this.update(cx, |app, cx| {
                        app.modal_error = Some(ModalError {
                            field: ModalErrorField::General,
                            message: format!("创建会话任务异常: {err}"),
                        });
                        cx.notify();
                    });
                }
            }
        })
        .detach();
    }

    pub fn import_native_session(
        &mut self,
        project_id: &str,
        item: NativeSessionSummary,
        cx: &mut Context<Self>,
    ) {
        match self.service.import_native_session(project_id, item) {
            Ok(rec) => {
                self.active_modal = None;
                self.modal_error = None;
                self.domain = DomainTab::Agent;
                self.selected_project_id = Some(project_id.to_string());
                self.expanded_projects.insert(project_id.to_string());
                self.select_session(rec.id, cx);
            }
            Err(err) => {
                self.modal_error = Some(ModalError {
                    field: ModalErrorField::General,
                    message: format!("导入历史对话失败: {err}"),
                });
                cx.notify();
            }
        }
    }

    pub fn delete_project(&mut self, project_id: String, cx: &mut Context<Self>) {
        if let Err(err) = self.service.delete_project(&project_id) {
            self.banner_message = Some(format!("移除工作空间失败: {err}"));
        } else {
            self.expanded_projects.remove(&project_id);
            if self.selected_project_id.as_deref() == Some(&project_id) {
                self.selected_project_id = self
                    .service
                    .list_projects()
                    .into_iter()
                    .next()
                    .map(|p| p.id);
                self.selected_session_id = self
                    .selected_project_id
                    .as_deref()
                    .and_then(|pid| self.service.list_sessions(Some(pid)).into_iter().next())
                    .map(|s| s.id);
            }
        }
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

    pub fn submit_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.composer.read(cx).value().trim().to_string();
        if text.is_empty() {
            return;
        }
        // Intercept ephemeral UI meta-commands so they never pollute chat history
        if text.eq_ignore_ascii_case("/usage") {
            self.slash_selected_idx = 0;
            self.composer.update(cx, |st, cx| {
                st.set_value("", window, cx);
            });
            self.open_usage_modal(cx);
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
        self.timeline_scroll_handle.scroll_to_bottom();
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

    pub fn set_config(&mut self, config_id: &str, value: String, cx: &mut Context<Self>) {
        let Some(sid) = self.selected_session_id.clone() else {
            return;
        };
        self.service
            .spawn_set_config_option(sid, config_id.to_string(), value);
        cx.notify();
    }

    pub fn apply_slash_command(
        &mut self,
        cmd_name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.slash_selected_idx = 0;
        if cmd_name.eq_ignore_ascii_case("usage") {
            self.composer.update(cx, |st, cx| {
                st.set_value("", window, cx);
            });
            self.open_usage_modal(cx);
            return;
        }
        let text = format!("/{cmd_name} ");
        self.composer.update(cx, |st, cx| {
            st.set_value(text, window, cx);
            st.focus(window, cx);
        });
        cx.notify();
    }

    /// Returns filtered, relevance-sorted slash commands when composer starts with `/<prefix>`.
    pub fn current_slash_suggestions(&self, cx: &Context<Self>) -> Vec<SlashCommandInfo> {
        let draft = self.composer.read(cx).value().to_string();
        let Some(prefix) = draft
            .trim_start()
            .strip_prefix('/')
            .filter(|rest| !rest.contains(char::is_whitespace))
        else {
            return Vec::new();
        };

        let q = prefix.to_lowercase();
        let source = self
            .current_snapshot()
            .map(|s| s.commands)
            .filter(|cmds| !cmds.is_empty())
            .unwrap_or_else(default_slash_commands);

        let mut matches: Vec<(u8, SlashCommandInfo)> = source
            .into_iter()
            .filter_map(|cmd| {
                let name_l = cmd.name.to_lowercase();
                if q.is_empty() || name_l.starts_with(&q) {
                    Some((0, cmd))
                } else if name_l.contains(&q) {
                    Some((1, cmd))
                } else if cmd.description.to_lowercase().contains(&q) {
                    Some((2, cmd))
                } else {
                    None
                }
            })
            .collect();

        matches.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.name.cmp(&b.1.name)));
        matches.into_iter().map(|(_, cmd)| cmd).collect()
    }

    /// Handles Up / Down / Tab / Enter / Escape before Textarea keybindings consume them.
    pub fn handle_slash_keystroke(
        &mut self,
        keystroke: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.active_modal.is_some() || self.domain != DomainTab::Agent {
            return false;
        }
        let suggestions = self.current_slash_suggestions(cx);
        if suggestions.is_empty() {
            return false;
        }
        let len = suggestions.len();
        match keystroke.key.as_str() {
            "up" => {
                let cur = self.slash_selected_idx.min(len - 1);
                self.slash_selected_idx = if cur == 0 { len - 1 } else { cur - 1 };
                self.slash_scroll_handle
                    .scroll_to_item(self.slash_selected_idx);
                cx.notify();
                true
            }
            "down" => {
                let cur = self.slash_selected_idx.min(len - 1);
                self.slash_selected_idx = (cur + 1) % len;
                self.slash_scroll_handle
                    .scroll_to_item(self.slash_selected_idx);
                cx.notify();
                true
            }
            "tab" => {
                let idx = self.slash_selected_idx.min(len - 1);
                let name = suggestions[idx].name.clone();
                self.apply_slash_command(&name, window, cx);
                true
            }
            "enter" if !keystroke.modifiers.shift => {
                let idx = self.slash_selected_idx.min(len - 1);
                let selected = &suggestions[idx];
                let draft = self.composer.read(cx).value().to_string();
                let prefix = draft.trim_start().strip_prefix('/').unwrap_or("");
                if !selected.name.eq_ignore_ascii_case(prefix) {
                    let name = selected.name.clone();
                    self.apply_slash_command(&name, window, cx);
                    true
                } else {
                    false
                }
            }
            "escape" => {
                self.slash_selected_idx = 0;
                self.composer.update(cx, |st, cx| {
                    st.set_value("", window, cx);
                });
                cx.notify();
                true
            }
            _ => false,
        }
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
        let radii = window_corner_radii(window, cx);
        window_border()
            .shadow_size(px(0.0))
            .resize_hit_size(px(5.0))
            .child(
                div()
                    .relative()
                    .size_full()
                    .overflow_hidden()
                    .rounded_tl(radii.top_left)
                    .rounded_tr(radii.top_right)
                    .rounded_bl(radii.bottom_left)
                    .rounded_br(radii.bottom_right)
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
                        } else if ev.keystroke.key == "b"
                            && (ev.keystroke.modifiers.control || ev.keystroke.modifiers.platform)
                            && this.domain == DomainTab::Agent
                        {
                            this.sidebar_open = !this.sidebar_open;
                            this.sidebar_seam_hovered = false;
                            cx.notify();
                        } else if ev.keystroke.key == "escape" && this.active_modal.is_some() {
                            this.close_modal(cx);
                        } else if ev.keystroke.key == "escape"
                            && this.composer.read(cx).value().trim_start().starts_with('/')
                        {
                            this.composer.update(cx, |st, cx| {
                                st.set_value("", window, cx);
                            });
                            cx.notify();
                        }
                    }))
                    .child(self.render_titlebar(window, cx))
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .w_full()
                            .overflow_hidden()
                            .flex()
                            .child(self.render_activity_rail(cx))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .h_full()
                                    .overflow_hidden()
                                    .flex()
                                    .child(match self.domain {
                                        DomainTab::Agent => {
                                            let seam_left = if self.sidebar_open {
                                                SIDEBAR_WIDTH - 2.0
                                            } else {
                                                0.0
                                            };
                                            let toggle_tip = if self.sidebar_open {
                                                "收起项目侧栏 (Ctrl+B)"
                                            } else {
                                                "展开项目侧栏 (Ctrl+B)"
                                            };
                                            let toggle_icon = if self.sidebar_open {
                                                IconName::ChevronLeft
                                            } else {
                                                IconName::ChevronRight
                                            };
                                            div()
                                                .relative()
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
                                                .child(
                                                    // Hidden-by-default sidebar collapse/expand handle on the seam
                                                    div()
                                                        .id("sidebar-seam-trigger")
                                                        .absolute()
                                                        .top_0()
                                                        .bottom_0()
                                                        .left(px(seam_left))
                                                        .w(px(14.0))
                                                        .flex()
                                                        .items_center()
                                                        .justify_center()
                                                        .on_hover(cx.listener(|this, hovered, _, cx| {
                                                            if this.sidebar_seam_hovered != *hovered {
                                                                this.sidebar_seam_hovered = *hovered;
                                                                cx.notify();
                                                            }
                                                        }))
                                                        .when(self.sidebar_seam_hovered, |d| {
                                                            d.child(
                                                                div()
                                                                    .id("sidebar-seam-toggle-btn")
                                                                    .relative()
                                                                    .w(px(18.0))
                                                                    .h(px(36.0))
                                                                    .rounded_md()
                                                                    .bg(c(BG_CARD))
                                                                    .border_1()
                                                                    .border_color(c(BORDER_STRONG))
                                                                    .hover(|s| {
                                                                        s.bg(c(BG_HOVER))
                                                                            .border_color(c(
                                                                                ACCENT_BLUE,
                                                                            ))
                                                                    })
                                                                    .cursor_pointer()
                                                                    .flex()
                                                                    .items_center()
                                                                    .justify_center()
                                                                    .tooltip(tip(toggle_tip))
                                                                    .on_click(cx.listener(
                                                                        |this, _, _, cx| {
                                                                            this.sidebar_open =
                                                                                !this.sidebar_open;
                                                                            this.sidebar_seam_hovered =
                                                                                false;
                                                                            cx.notify();
                                                                        },
                                                                    ))
                                                                    .child(
                                                                        icon(toggle_icon, 13.0)
                                                                            .text_color(c(
                                                                                TEXT_PRIMARY,
                                                                            )),
                                                                    ),
                                                            )
                                                        }),
                                                )
                                                .into_any_element()
                                        }
                                        DomainTab::Terminal => self
                                            .render_roadmap_placeholder(
                                                "本地 / WSL 原生终端（Phase 2）",
                                                "基于 alacritty_terminal + portable-pty，支持分屏与报错一键发给 Agent。",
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
                    )
                    .child(self.render_status_bar(window, cx))
                    .when(self.active_modal.is_some(), |d| {
                        d.child(self.render_active_modal(cx))
                    }),
            )
    }
}

fn default_slash_commands() -> Vec<SlashCommandInfo> {
    [
        ("usage", "打开用量与配额弹窗"),
        ("plan", "先拆解步骤与设计方案，再动手实现"),
        ("compact", "压缩并总结当前对话上下文以释放空间"),
        ("grill-me", "通过交互式追问对齐方案细节与边界"),
        ("learn", "将本次经验或规则沉淀为长期记忆"),
        ("boost", "开启深度思考、多视角与严格验证模式"),
        ("goal", "设定长程目标，持续推进直至完全达标"),
    ]
    .into_iter()
    .map(|(name, desc)| SlashCommandInfo {
        name: name.to_string(),
        description: desc.to_string(),
    })
    .collect()
}
