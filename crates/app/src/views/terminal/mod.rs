mod controls;
mod files;
mod grid;
mod input;
mod integration;
mod settings;
pub(super) use integration::shell_blocks;
pub use settings::collect_mono_fonts;

use std::collections::HashMap;
use std::time::Duration;

use aio_platform::ssh::Host;
use aio_terminal::{SftpDock, Shell, TerminalSettings};
use aio_workbench::WorkbenchService;
use aio_workbench::terminal::{Axis, Launch, Layout, PaneId, TabId, Target, TerminalWorkspace};
use std::sync::Arc;
use gpui::prelude::FluentBuilder as _;
use gpui::*;
use gpui_component::{
    Sizable,
    button::{Button, ButtonVariants},
    input::{InputEvent, InputState},
    menu::{ContextMenuExt, DropdownMenu, PopupMenuItem},
};

use crate::theme::*;
use crate::views::modals::ListSelection;

const GRID_CONTEXT: &str = "TerminalGrid";

// GPUI dispatches focus navigation before on_key_down. Leave these keys
// unbound in the grid so the existing terminal encoder receives them.
pub fn tab_bindings() -> [KeyBinding; 2] {
    ["tab", "shift-tab"].map(|key| KeyBinding::new(key, NoAction, Some(GRID_CONTEXT)))
}

pub struct TerminalView {
    service: Arc<WorkbenchService>,
    hosts: Vec<Host>,
    workspace: TerminalWorkspace,
    files: files::FilePanels,
    pub settings: TerminalSettings,
    pub profiles: Vec<Shell>,
    dock_launch: Option<Launch>,
    focus: FocusHandle,
    search: Entity<InputState>,
    rename: Entity<InputState>,
    host_filter: Entity<InputState>,
    host_selection: ListSelection,
    searching: bool,
    dialog: Option<Dialog>,
    notice: Option<String>,
    drag: Option<SplitDrag>,
    bounds: HashMap<PaneId, grid::Geometry>,
    cursor: Option<Bounds<Pixels>>,
    marked: String,
    poll_task: Option<Task<()>>,
    runtime: tokio::runtime::Handle,
    branch: Option<BranchLookup>,
    pending_command: Option<Task<()>>,
    tab_scroll: ScrollHandle,
    latency: HashMap<uuid::Uuid, Duration>,
    connections: Vec<PaneId>,
    dismissed_pw_prompt: Option<(PaneId, String)>,
    pub(super) ai_split_open: bool,
    pub(super) active_session_id: Option<String>,
    pub(super) selecting: bool,
    _inputs: Vec<Subscription>,
}

struct BranchLookup {
    pane: PaneId,
    cwd: String,
    revision: u64,
    name: Option<String>,
    _task: Task<()>,
}

/// Captured terminal text selection and runtime context for one-click AI troubleshooting.
#[derive(Debug, Clone)]
pub struct TerminalSelectionPayload {
    pub text: String,
    pub environment: String,
    pub cwd: Option<String>,
    pub ssh_host: Option<Host>,
}

pub enum TerminalEvent {
    Connections(Vec<(PaneId, Host)>),
    Expand,
    Hide,
    Preferences,
    OpenVaultPicker,
    FillVaultSecret {
        entry_id: String,
        submit_enter: bool,
    },
    ToggleAiSplit,
    QuoteSelectionToAi(Option<Box<TerminalSelectionPayload>>),
    QuoteSelectionToSession {
        payload: Option<Box<TerminalSelectionPayload>>,
        session_id: String,
    },
    QuoteSelectionToNewSession(Option<Box<TerminalSelectionPayload>>),
}

impl EventEmitter<TerminalEvent> for TerminalView {}

enum Dialog {
    Close(Vec<PaneId>),
    Paste(PaneId, String),
    RemoteCommand(PaneId, String),
    Rename(TabId),
    PickHost,
}

struct SplitDrag {
    path: Vec<bool>,
    axis: Axis,
    bounds: Bounds<Pixels>,
}

impl TerminalView {
    pub fn has_focus(&self, window: &Window, cx: &App) -> bool {
        self.focus.contains_focused(window, cx)
    }

    pub fn has_active_terminal(&self) -> bool {
        self.workspace.terminal().is_some()
    }

    pub fn set_ai_split_open(&mut self, open: bool, cx: &mut Context<Self>) {
        if self.ai_split_open != open {
            self.ai_split_open = open;
            cx.notify();
        }
    }

    pub fn set_active_session_id(&mut self, sid: Option<String>) {
        self.active_session_id = sid;
    }

    pub(super) fn extract_selection_payload(&self) -> Option<TerminalSelectionPayload> {
        let pane = self.workspace.pane()?;
        let term = pane.terminal.as_ref().ok()?;
        let raw = term.selected_text()?;
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        let (environment, ssh_host) = match &pane.launch.target {
            Target::Ssh(host) => (
                format!("SSH · {} ({})", host.name, host.endpoint()),
                Some((**host).clone()),
            ),
            Target::Shell(shell) => (shell.label(), None),
        };
        Some(TerminalSelectionPayload {
            text: trimmed.to_owned(),
            environment,
            cwd: pane.launch.cwd.clone().filter(|c| !c.trim().is_empty()),
            ssh_host,
        })
    }

    pub(super) fn trigger_quote_selection_to_ai(&mut self, cx: &mut Context<Self>) {
        let payload = self.extract_selection_payload();
        if payload.is_some()
            && let Some(term) = self.workspace.terminal()
        {
            term.clear_selection();
        }
        cx.emit(TerminalEvent::QuoteSelectionToAi(payload.map(Box::new)));
        cx.notify();
    }

    pub(super) fn trigger_quote_selection_to_session(
        &mut self,
        session_id: String,
        cx: &mut Context<Self>,
    ) {
        let payload = self.extract_selection_payload();
        if payload.is_some()
            && let Some(term) = self.workspace.terminal()
        {
            term.clear_selection();
        }
        cx.emit(TerminalEvent::QuoteSelectionToSession {
            payload: payload.map(Box::new),
            session_id,
        });
        cx.notify();
    }

    pub(super) fn trigger_quote_selection_to_new_session(&mut self, cx: &mut Context<Self>) {
        let payload = self.extract_selection_payload();
        if payload.is_some()
            && let Some(term) = self.workspace.terminal()
        {
            term.clear_selection();
        }
        cx.emit(TerminalEvent::QuoteSelectionToNewSession(
            payload.map(Box::new),
        ));
        cx.notify();
    }

    pub(super) fn render_selection_quote_popover(
        &self,
        pane_id: PaneId,
        left_px: f32,
        top_px: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pane = self.workspace.panes.get(&pane_id);
        let (badge_icon, env_label) = match pane.map(|p| &p.launch.target) {
            Some(Target::Ssh(host)) => (IconName::Server, format!("SSH · {}", host.name)),
            Some(Target::Shell(shell)) => (IconName::Terminal, shell.label()),
            None => (IconName::Terminal, "终端输出".to_string()),
        };
        let selected_lines = pane
            .and_then(|p| p.terminal.as_ref().ok())
            .and_then(|t| t.selected_text())
            .map(|s| s.trim().lines().count().max(1))
            .unwrap_or(1);
        let header_badge = format!("{env_label} · {selected_lines} 行");
        let pane_cwd = pane
            .and_then(|p| p.launch.cwd.clone())
            .filter(|c| !c.trim().is_empty());

        let service_for_pop = Arc::clone(&self.service);
        let active_sid = self.active_session_id.clone();
        let weak_select = cx.entity().downgrade();
        let weak_new = weak_select.clone();

        div()
            .id(("tty-selection-ai-pill", pane_id))
            .absolute()
            .left(px(left_px))
            .top(px(top_px))
            .cursor_default()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_move(|_, _, cx| cx.stop_propagation())
            .child(crate::views::agent_stage::render_quote_to_session_popover(
                crate::views::agent_stage::QuoteSessionPopoverSpec {
                    popover_id: SharedString::from(format!("tty-sel-quote-popover-{pane_id}")),
                    trigger_id: SharedString::from(format!("tty-sel-quote-trigger-{pane_id}")),
                    list_id: SharedString::from(format!("tty-sel-quote-list-{pane_id}")),
                    item_id_prefix: "tty-quote-pick-sess-",
                    new_session_id: SharedString::from(format!("tty-sel-quote-new-{pane_id}")),
                    tooltip: "选择目标会话并引用当前终端输出 (Ctrl+L)",
                    badge_icon,
                    header_badge,
                    matching_group_label: "当前目录关联会话",
                    compact_breadcrumb: false,
                },
                move |_| {
                    let projects = service_for_pop.list_projects();
                    let matching_pid = pane_cwd.as_deref().and_then(|cwd| {
                        let cwd_norm = cwd.trim_end_matches(['/', '\\']).to_ascii_lowercase();
                        projects.iter().find_map(|proj| {
                            let root_norm = proj
                                .root_path
                                .trim_end_matches(['/', '\\'])
                                .to_ascii_lowercase();
                            let host_norm = proj
                                .env
                                .to_host_path(&proj.root_path)
                                .to_string_lossy()
                                .trim_end_matches(['/', '\\'])
                                .to_ascii_lowercase();
                            (cwd_norm == root_norm
                                || cwd_norm.starts_with(&format!("{root_norm}/"))
                                || cwd_norm.starts_with(&format!("{root_norm}\\"))
                                || cwd_norm == host_norm
                                || cwd_norm.starts_with(&format!("{host_norm}/"))
                                || cwd_norm.starts_with(&format!("{host_norm}\\")))
                            .then(|| proj.id.clone())
                        })
                    });
                    let project_names: HashMap<String, String> = projects
                        .into_iter()
                        .map(|p| (p.id, p.name))
                        .collect();
                    service_for_pop
                        .list_sessions(None)
                        .into_iter()
                        .filter(|s| !s.archived)
                        .map(|s| crate::views::agent_stage::QuoteSessionItem {
                            matches_workspace: matching_pid.as_deref()
                                == Some(s.project_id.as_str()),
                            is_active: active_sid.as_deref() == Some(s.id.as_str()),
                            project_name: project_names
                                .get(&s.project_id)
                                .cloned()
                                .unwrap_or_default(),
                            agent_name: s.agent_kind.name(),
                            status: s.status,
                            id: s.id,
                            title: s.title,
                        })
                        .collect()
                },
                move |sid, _, cx| {
                    let _ = weak_select.update(cx, |view, cx| {
                        view.trigger_quote_selection_to_session(sid, cx);
                    });
                },
                move |_, cx| {
                    let _ = weak_new.update(cx, |view, cx| {
                        view.trigger_quote_selection_to_new_session(cx);
                    });
                },
            ))
            .into_any_element()
    }

    pub fn active_terminal_context(&self) -> aio_workbench::VaultTerminalContext {
        match self.workspace.pane().map(|p| &p.launch.target) {
            Some(Target::Ssh(host)) => aio_workbench::VaultTerminalContext::SshHost {
                host_id: host.id.to_string(),
            },
            Some(Target::Shell(Shell::Wsl(distro))) => aio_workbench::VaultTerminalContext::Wsl {
                distro: Some(distro.clone()),
            },
            _ => aio_workbench::VaultTerminalContext::Local,
        }
    }

    pub fn send_secret_to_active(
        &mut self,
        secret: &str,
        submit_enter: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let Some(pane_id) = self.workspace.active_id() else {
            return Err("当前没有活动终端".to_owned());
        };
        let Some(term) = self.workspace.terminal() else {
            return Err("当前终端不可用".to_owned());
        };
        term.send_secret(secret, submit_enter)
            .map_err(|e| e.to_string())?;
        if let Some(prompt) = term.detect_password_prompt() {
            self.dismissed_pw_prompt = Some((pane_id, prompt));
        }
        self.focus_grid(window, cx);
        cx.notify();
        Ok(())
    }

    fn active_password_prompt(&self) -> Option<(PaneId, String)> {
        let pane_id = self.workspace.active_id()?;
        let prompt = self.workspace.terminal()?.detect_password_prompt()?;
        if self
            .dismissed_pw_prompt
            .as_ref()
            .is_some_and(|(id, p)| *id == pane_id && *p == prompt)
        {
            return None;
        }
        Some((pane_id, prompt))
    }

    fn render_password_prompt_bar(
        &self,
        pane_id: PaneId,
        prompt_text: String,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let entries = self.service.list_vault_entries();
        let ctx = self.active_terminal_context();
        let candidates = aio_workbench::rank_terminal_secret_candidates(&entries, &ctx);
        let dismiss_prompt = prompt_text.clone();

        div()
            .id("terminal-password-prompt-bar")
            .px_3()
            .py_1p5()
            .flex_shrink_0()
            .bg(c(BG_PANEL))
            .border_t_1()
            .border_color(c(ACCENT_BLUE))
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(icon(IconName::Lock, 13.0).text_color(c(ACCENT_BLUE)))
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(fs(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(c(TEXT_PRIMARY))
                            .child("检测到密码输入"),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(fs(11.0))
                            .text_color(c(TEXT_MUTED))
                            .child(prompt_text),
                    ),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .children(candidates.into_iter().take(2).enumerate().map(|(i, entry)| {
                        let entry_id = entry.id.clone();
                        let label = format!("填入 {} ↵", entry.title);
                        let is_primary = i == 0;
                        div()
                            .id(SharedString::from(format!("tty-pw-fill-{i}")))
                            .px_2p5()
                            .py(px(3.0))
                            .rounded_md()
                            .cursor_pointer()
                            .bg(if is_primary {
                                c(ACCENT_BLUE_BG)
                            } else {
                                c(BG_CARD)
                            })
                            .border_1()
                            .border_color(if is_primary {
                                c(ACCENT_BLUE)
                            } else {
                                c(BORDER_SUBTLE)
                            })
                            .hover(|s| s.bg(c(BG_HOVER)))
                            .text_size(fs(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(if is_primary {
                                c(crate::theme::ACCENT_BLUE_TEXT)
                            } else {
                                c(TEXT_PRIMARY)
                            })
                            .tooltip(tip("直接写入终端 PTY 并回车（不经过系统剪贴板）"))
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.emit(TerminalEvent::FillVaultSecret {
                                    entry_id: entry_id.clone(),
                                    submit_enter: true,
                                });
                            }))
                            .child(label)
                    }))
                    .child(
                        div()
                            .id("tty-pw-pick-other")
                            .px_2()
                            .py(px(3.0))
                            .rounded_md()
                            .cursor_pointer()
                            .bg(c(BG_CARD))
                            .border_1()
                            .border_color(c(BORDER_SUBTLE))
                            .hover(|s| s.bg(c(BG_HOVER)).border_color(c(BORDER_STRONG)))
                            .text_size(fs(11.5))
                            .text_color(c(TEXT_SECONDARY))
                            .on_click(cx.listener(|_, _, _, cx| {
                                cx.emit(TerminalEvent::OpenVaultPicker);
                            }))
                            .child("选择凭证..."),
                    )
                    .child(
                        div()
                            .id("tty-pw-dismiss")
                            .px_1p5()
                            .py(px(3.0))
                            .rounded_md()
                            .cursor_pointer()
                            .hover(|s| s.bg(c(BG_HOVER)))
                            .text_size(fs(11.5))
                            .text_color(c(TEXT_MUTED))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.dismissed_pw_prompt =
                                    Some((pane_id, dismiss_prompt.clone()));
                                cx.notify();
                            }))
                            .child("忽略"),
                    ),
            )
            .into_any_element()
    }

    pub fn new(
        settings: TerminalSettings,
        service: Arc<WorkbenchService>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let runtime = service.runtime().clone();
        let hosts = service.load_hosts().unwrap_or_default();
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("搜索终端输出"));
        let rename = cx.new(|cx| InputState::new(window, cx).placeholder("标签名称"));
        let host_filter =
            cx.new(|cx| InputState::new(window, cx).placeholder("搜索主机名称、地址、分组或标签..."));
        let search_input =
            cx.subscribe_in(&search, window, |this, _, event: &InputEvent, _, cx| {
                if let InputEvent::PressEnter { shift, .. } = event {
                    this.find(*shift, cx);
                }
            });
        let rename_input = cx.subscribe_in(
            &rename,
            window,
            |this, _, event: &InputEvent, window, cx| {
                if let InputEvent::PressEnter { .. } = event {
                    this.accept(window, cx);
                }
            },
        );
        let host_filter_input = cx.subscribe_in(
            &host_filter,
            window,
            |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::Change => {
                    this.host_selection.reset();
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => {
                    this.confirm_host_picker(window, cx);
                }
                _ => {}
            },
        );
        Self {
            service,
            hosts,
            workspace: TerminalWorkspace::default(),
            files: files::FilePanels::default(),
            settings,
            profiles: aio_terminal::native_shells(),
            dock_launch: None,
            focus: cx.focus_handle(),
            search,
            rename,
            host_filter,
            host_selection: ListSelection::new(),
            searching: false,
            dialog: None,
            notice: None,
            drag: None,
            bounds: HashMap::new(),
            cursor: None,
            marked: String::new(),
            poll_task: None,
            runtime,
            branch: None,
            pending_command: None,
            tab_scroll: ScrollHandle::new(),
            latency: HashMap::new(),
            connections: Vec::new(),
            dismissed_pw_prompt: None,
            ai_split_open: false,
            active_session_id: None,
            selecting: false,
            _inputs: vec![search_input, rename_input, host_filter_input],
        }
    }

    fn poll_panes(cx: &Context<Self>) -> Task<()> {
        cx.spawn(async move |view, cx| {
            let mut clock = std::time::Instant::now();
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(32))
                    .await;
                if view
                    .update(cx, |this, cx| {
                        let current = this.workspace.active_id();
                        let mut changed = false;
                        for (&id, pane) in &mut this.workspace.panes {
                            if pane.poll() {
                                if Some(id) != current {
                                    pane.unread = true;
                                }
                                changed = true;
                            }
                        }
                        if changed {
                            this.report_connections(cx);
                        }
                        if !this.connections.is_empty() && clock.elapsed() >= Duration::from_secs(1)
                        {
                            clock = std::time::Instant::now();
                            cx.notify();
                        }
                        if changed || current != this.branch.as_ref().map(|b| b.pane) {
                            this.refresh_branch(cx);
                        }
                        if changed {
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
    }

    fn report_connections(&mut self, cx: &mut Context<Self>) {
        let mut ids: Vec<_> = self
            .workspace
            .panes
            .iter()
            .filter_map(|(&id, p)| p.connected_since.map(|_| id))
            .collect();
        ids.sort_unstable();
        if ids != self.connections {
            for id in &self.connections {
                if !ids.contains(id) {
                    self.files.disconnect(*id, cx);
                }
            }
            cx.emit(TerminalEvent::Connections(
                ids.iter()
                    .filter_map(|&id| {
                        self.workspace.panes[&id]
                            .launch
                            .target
                            .host()
                            .map(|h| (id, h.clone()))
                    })
                    .collect(),
            ));
            self.connections = ids;
        }
    }

    fn refresh_branch(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.workspace.active_id() else {
            return;
        };
        let pane = &self.workspace.panes[&id];
        let (Target::Shell(shell), Ok(term), Some(dir)) =
            (&pane.launch.target, &pane.terminal, &pane.launch.cwd)
        else {
            self.branch = None;
            return;
        };
        let revision = term.command_revision();
        let previous = self
            .branch
            .as_ref()
            .filter(|b| b.pane == id && b.cwd == *dir);
        if previous.is_some_and(|b| b.revision == revision) {
            return;
        }
        let env = shell.env();
        let cwd = dir.clone();
        let runtime = self.runtime.clone();
        // Replacing the task cancels stale lookups on pane switches and rapid cd commands.
        let task = cx.spawn(async move |view, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(150))
                .await;
            let branch = runtime
                .spawn(async move {
                    tokio::time::timeout(
                        Duration::from_secs(3),
                        aio_platform::worktree::current_branch(&env, &cwd),
                    )
                    .await
                    .ok()
                    .flatten()
                })
                .await;
            if let Ok(name) = branch {
                let _ = view.update(cx, |this, cx| {
                    if let Some(lookup) = &mut this.branch {
                        lookup.name = name;
                        cx.notify();
                    }
                });
            }
        });
        self.branch = Some(BranchLookup {
            pane: id,
            cwd: dir.clone(),
            revision,
            name: previous.and_then(|b| b.name.clone()),
            _task: task,
        });
        cx.notify();
    }

    fn focus_grid(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.files.maximized = false;
        self.pending_command = None;
        self.marked.clear();
        self.searching = false;
        self.dialog = None;
        self.notice = None;
        self.focus.focus(window, cx);
        if let Some(index) = self
            .workspace
            .tabs
            .iter()
            .position(|tab| Some(tab.id) == self.workspace.active)
        {
            self.tab_scroll.scroll_to_item(index);
        }
        cx.notify();
    }

    fn open(
        &mut self,
        launch: Launch,
        split: Option<Axis>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.workspace.open(launch, split, &self.settings);
        self.focus_opened_pane(window, cx);
    }

    fn focus_opened_pane(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.poll_task.get_or_insert_with(|| Self::poll_panes(cx));
        self.focus_grid(window, cx);
    }

    pub fn is_terminal_focused(&self, window: &Window) -> bool {
        self.focus.is_focused(window)
    }

    fn new_tab(&mut self, shell: Option<Shell>, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(project) = &self.dock_launch
            && let Target::Shell(default) = &project.target
            && shell.as_ref().is_none_or(|s| s.env() == default.env())
        {
            let mut launch = project.clone();
            if let Some(shell) = shell {
                launch.target = Target::Shell(shell);
            }
            self.open(launch, None, window, cx);
            return;
        }
        let shell = shell
            .or_else(|| self.settings.default_shell.clone())
            .or_else(|| self.profiles.first().cloned());
        let Some(shell) = shell else {
            self.notice = Some("没有可用的 Shell，请检查终端设置".into());
            cx.notify();
            return;
        };
        let cwd = if matches!(&shell, Shell::Local(_)) {
            std::env::var(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).ok()
        } else {
            None
        };
        self.open(
            Launch {
                target: Target::Shell(shell),
                cwd,
                agent_session: None,
            },
            None,
            window,
            cx,
        );
    }

    fn duplicate(&mut self, axis: Option<Axis>, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(pane) = self.workspace.pane() {
            self.open(pane.launch.clone(), axis, window, cx);
        }
    }

    fn close_panes(&mut self, ids: Vec<PaneId>, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_grid(window, cx);
        if self.files.has_unfinished(&ids, cx)
            || self.settings.confirm_close
                && ids
                    .iter()
                    .any(|id| self.workspace.panes.get(id).is_some_and(|p| p.running()))
        {
            self.dialog = Some(Dialog::Close(ids));
        } else {
            self.remove(&ids, cx);
        }
    }

    fn remove(&mut self, ids: &[PaneId], cx: &mut Context<Self>) {
        for &id in ids {
            self.files.remove(id);
            self.workspace.close(id);
            self.bounds.remove(&id);
        }
        self.report_connections(cx);
        if self.workspace.panes.is_empty() {
            self.poll_task = None;
            self.branch = None;
        }
    }

    fn close_tab(&mut self, tab: TabId, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(tab) = self.workspace.tabs.iter().find(|t| t.id == tab) {
            self.close_panes(tab.layout.ids(), window, cx);
        }
    }

    fn rename_tab(&mut self, tab: TabId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.workspace.tabs.iter().find(|t| t.id == tab) else {
            return;
        };
        let label = tab
            .name
            .clone()
            .unwrap_or_else(|| self.workspace.panes[&tab.active].launch.target.label());
        self.dialog = Some(Dialog::Rename(tab.id));
        self.rename
            .update(cx, |input, cx| input.set_value(label, window, cx));
        // The tab's mouse press can claim focus until the dialog is mounted.
        cx.on_next_frame(window, |this, window, cx| {
            if matches!(this.dialog, Some(Dialog::Rename(_))) {
                this.rename.update(cx, |input, cx| input.focus(window, cx));
            }
        });
        cx.notify();
    }

    fn accept(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let dialog = self.dialog.take();
        self.focus_grid(window, cx);
        match dialog {
            Some(Dialog::Close(ids)) => self.remove(&ids, cx),
            Some(Dialog::Paste(id, text)) => {
                if let Some(pane) = self.workspace.panes.get(&id)
                    && let Ok(term) = &pane.terminal
                {
                    self.notice = term.paste(&text).err().map(|e| e.to_string());
                }
            }
            Some(Dialog::RemoteCommand(id, command)) => {
                self.notice = match self.workspace.panes.get(&id) {
                    Some(pane)
                        if self.workspace.active_id() == Some(id)
                            && pane.connected_since.is_some()
                            && let Ok(term) = &pane.terminal =>
                    {
                        term.insert_command(&command).err().map(|e| e.to_string())
                    }
                    _ => Some("远程连接已变化，请重新选择终端".into()),
                };
            }
            Some(Dialog::Rename(id)) => {
                let name = self.rename.read(cx).value().trim().to_owned();
                if let Some(tab) = self.workspace.tabs.iter_mut().find(|tab| tab.id == id) {
                    tab.name = (!name.is_empty()).then_some(name);
                }
            }
            Some(Dialog::PickHost) => {
                self.confirm_host_picker(window, cx);
            }
            None => {}
        }
    }

    fn zoom(&mut self, cx: &mut Context<Self>) {
        if let Some(tab) = self.workspace.tab_mut()
            && matches!(tab.layout, Layout::Split { .. })
        {
            tab.zoom = !tab.zoom;
            cx.notify();
        }
    }

    fn find(&mut self, backwards: bool, cx: &mut Context<Self>) {
        let query = self.search.read(cx).value();
        if let Some(term) = self.workspace.terminal()
            && !query.is_empty()
        {
            self.notice = (!term.find(&query, backwards)).then(|| "没有匹配项".into());
        }
        cx.notify();
    }

    fn open_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.searching = true;
        self.search.update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    pub fn refresh_hosts(&mut self) {
        self.hosts = self.service.load_hosts().unwrap_or_default();
    }

    pub fn open_ssh_host(&mut self, host: Host, window: &mut Window, cx: &mut Context<Self>) {
        self.workspace.open_with_credential(
            Launch {
                target: Target::Ssh(Box::new(host)),
                cwd: None,
                agent_session: None,
            },
            None,
            &self.settings,
            None,
        );
        self.focus_opened_pane(window, cx);
    }

    pub(super) fn open_host_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.refresh_hosts();
        self.dialog = Some(Dialog::PickHost);
        self.host_selection.reset();
        self.host_filter
            .update(cx, |input, cx| input.set_value("", window, cx));
        cx.defer_in(window, |this, window, cx| {
            if matches!(this.dialog, Some(Dialog::PickHost)) {
                this.host_filter
                    .update(cx, |input, cx| input.focus(window, cx));
            }
        });
        cx.notify();
    }

    pub(super) fn filtered_hosts(&self, cx: &App) -> Vec<&Host> {
        let query = self.host_filter.read(cx).value().trim().to_lowercase();
        let mut items: Vec<&Host> = self
            .hosts
            .iter()
            .filter(|h| {
                if query.is_empty() {
                    return true;
                }
                h.name.to_lowercase().contains(&query)
                    || h.address.to_lowercase().contains(&query)
                    || h.user.to_lowercase().contains(&query)
                    || h.group.to_lowercase().contains(&query)
                    || h.tags.iter().any(|t| t.to_lowercase().contains(&query))
            })
            .collect();
        items.sort_by(|a, b| {
            b.favorite
                .cmp(&a.favorite)
                .then_with(|| b.last_connected.cmp(&a.last_connected))
                .then_with(|| a.name.cmp(&b.name))
        });
        items
    }

    pub(super) fn confirm_host_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let hosts = self.filtered_hosts(cx);
        if hosts.is_empty() {
            return;
        }
        let idx = self.host_selection.clamped(hosts.len());
        let chosen = hosts[idx].clone();
        self.dialog = None;
        self.open_ssh_host(chosen, window, cx);
    }

    fn render_empty_stage(&self, cx: &mut Context<Self>) -> AnyElement {
        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .px_6()
            .py_8()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_5()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .w(px(40.0))
                            .h(px(40.0))
                            .rounded(px(RADIUS_MD))
                            .bg(c(BG_PANEL))
                            .border_1()
                            .border_color(c(BORDER_SUBTLE))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon(IconName::Terminal, 18.0).text_color(c(ACCENT_BLUE))),
                    )
                    .child(
                        div()
                            .text_size(crate::theme::text_title())
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(c(TEXT_PRIMARY))
                            .child("终端工作区"),
                    )
                    .child(
                        div()
                            .text_size(crate::theme::text_caption())
                            .text_color(c(TEXT_MUTED))
                            .child("本地终端与 SSH 远程会话统一管理"),
                    ),
            )
            .child({
                let local_choices = local_terminal_choices(&self.profiles);
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_center()
                    .gap_2p5()
                    .children(local_choices.into_iter().enumerate().map(|(idx, (label, shell))| {
                        action_button(SharedString::from(format!("new-terminal-{idx}")))
                            .secondary()
                            .h(px(34.0))
                            .px_3p5()
                            .border_1()
                            .border_color(c(BORDER_SUBTLE))
                            .icon(IconName::Terminal)
                            .label(if idx == 0 && shell.is_none() {
                                "新建本地终端".to_string()
                            } else {
                                label
                            })
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.new_tab(shell.clone(), window, cx);
                            }))
                    }))
                    .child(
                        action_button("connect-ssh-host")
                            .secondary()
                            .h(px(34.0))
                            .px_3p5()
                            .border_1()
                            .border_color(c(BORDER_SUBTLE))
                            .icon(IconName::Server)
                            .label("连接 SSH 主机")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_host_picker(window, cx);
                            })),
                    )
            })
            .into_any_element()
    }
}

/// Formats a captured terminal text selection into a structured Markdown quote block
/// with runtime context and safe dynamic code fencing.
pub fn format_terminal_selection_prompt(payload: &TerminalSelectionPayload) -> String {
    const MAX_SELECTION_CHARS: usize = 8_000;
    let mut clipped = String::new();
    let mut truncated = false;
    for (idx, ch) in payload.text.chars().enumerate() {
        if idx >= MAX_SELECTION_CHARS {
            truncated = true;
            break;
        }
        clipped.push(ch);
    }
    if truncated {
        clipped.push_str("\n…[内容过长已截断]");
    }
    let mut max_ticks = 0usize;
    let mut run = 0usize;
    for ch in clipped.chars() {
        if ch == '`' {
            run += 1;
            max_ticks = max_ticks.max(run);
        } else {
            run = 0;
        }
    }
    let fence = "`".repeat(max_ticks.max(2) + 1);

    let mut out = format!("终端环境：`{}`", payload.environment);
    if let Some(cwd) = payload.cwd.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        out.push_str(&format!("\n工作目录：`{cwd}`"));
    }
    out.push_str(&format!("\n{fence}text\n{clipped}\n{fence}"));
    out
}

/// Returns the concise local terminal choices for the `+` menu and welcome page.
/// When WSL distributions are available (Windows), exposes PowerShell plus each WSL
/// distribution instead of listing legacy shells like cmd/sh/bash; otherwise keeps a single
/// "本地终端" entry using the default local shell.
pub(crate) fn local_terminal_choices(profiles: &[Shell]) -> Vec<(String, Option<Shell>)> {
    let wsl_shells: Vec<&Shell> = profiles
        .iter()
        .filter(|s| matches!(s, Shell::Wsl(_)))
        .collect();
    if wsl_shells.is_empty() {
        return vec![("本地终端".to_string(), None)];
    }
    let is_powershell = |shell: &&Shell| match shell {
        Shell::Local(p) => {
            let file = p
                .to_string_lossy()
                .rsplit(['/', '\\'])
                .next()
                .unwrap_or_default()
                .to_ascii_lowercase();
            matches!(file.as_str(), "pwsh" | "pwsh.exe" | "powershell" | "powershell.exe")
        }
        Shell::Wsl(_) => false,
    };
    let mut choices = Vec::new();
    if let Some(ps) = profiles.iter().find(is_powershell) {
        choices.push(("PowerShell".to_string(), Some(ps.clone())));
    } else if let Some(local) = profiles.iter().find(|s| matches!(s, Shell::Local(_))) {
        choices.push(("本地终端".to_string(), Some(local.clone())));
    }
    for wsl in wsl_shells {
        choices.push((wsl.label(), Some(wsl.clone())));
    }
    if choices.is_empty() {
        choices.push(("本地终端".to_string(), None));
    }
    choices
}

#[cfg(test)]
fn sensitive_output(text: &str) -> bool {
    let lower = text.to_lowercase();
    let fields: String = lower
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '"' && *c != '\'')
        .collect();
    [
        "privatekey",
        "password",
        "passphrase",
        "密码",
        "口令",
        "authorization:",
        "api_key",
        "api-key",
        "apikey",
        "token=",
        "token:",
        "secret=",
        "secret:",
        "passwd=",
        "passwd:",
    ]
    .iter()
    .any(|key| fields.contains(key))
}

impl Render for TerminalView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let panel = self.file_panel(window, cx);
        let maximized = panel.is_some() && self.files.maximized;
        let grid_focused = !maximized
            && self.focus.is_focused(window)
            && !self.searching
            && self.dialog.is_none()
            && self.workspace.terminal().is_some();
        let root = div()
            .id("terminal-workspace")
            .size_full()
            .min_w_0()
            .min_h_0()
            .relative()
            .overflow_hidden()
            .flex()
            .flex_col()
            .text_xs()
            .text_color(c(TEXT_PRIMARY))
            .track_focus(&self.focus)
            .key_context(if grid_focused {
                GRID_CONTEXT
            } else {
                "Terminal"
            })
            .on_key_down(cx.listener(Self::key))
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, window, cx| {
                if ev.pressed_button != Some(MouseButton::Left) {
                    this.drag = None;
                    this.files.resize = None;
                    if this.selecting {
                        this.selecting = false;
                        cx.notify();
                    }
                    return;
                }
                if this.files.resize.is_some() {
                    this.files.resize_to(ev.position, window);
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
                if let Some(drag) = &this.drag
                    && let Some(tab) = this.workspace.tab_mut()
                {
                    let b = drag.bounds;
                    let ratio = match drag.axis {
                        Axis::Horizontal => {
                            f32::from(ev.position.x - b.left()) / f32::from(b.size.width).max(1.)
                        }
                        Axis::Vertical => {
                            f32::from(ev.position.y - b.top()) / f32::from(b.size.height).max(1.)
                        }
                    };
                    tab.layout.resize(&drag.path, ratio);
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.drag = None;
                    this.files.resize = None;
                    if this.selecting {
                        this.selecting = false;
                        cx.notify();
                    }
                }),
            )
            .when(
                self.dock_launch.is_some() || !self.workspace.tabs.is_empty(),
                |d| d.child(self.toolbar(window, cx)),
            )
            .when(self.searching, |d| d.child(self.search_bar(cx)));
        let side = panel.is_some() && self.settings.sftp_dock == SftpDock::Right;
        let mut content = div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .flex()
            .overflow_hidden()
            .when(!side, |d| d.flex_col());
        if let Some(tab) = self.workspace.tab() {
            let single = tab.zoom || matches!(tab.layout, Layout::Pane(_));
            let layout = if single {
                Layout::Pane(tab.active)
            } else {
                tab.layout.clone()
            };
            content = content.when(!maximized, |d| {
                d.child(
                    div()
                        .min_h_0()
                        .min_w_0()
                        .flex_1()
                        .flex()
                        .overflow_hidden()
                        .child(self.render_layout(&layout, vec![], !single, cx)),
                )
            });
        } else {
            content = content.child(self.render_empty_stage(cx));
        }
        let pw_prompt = self.active_password_prompt();
        root.child(content.when_some(panel, |d, panel| d.child(panel)))
            .when_some(pw_prompt, |d, (pane_id, prompt)| {
                d.child(self.render_password_prompt_bar(pane_id, prompt, cx))
            })
            .when_some(self.notice.clone(), |d, message| {
                d.child(
                    div()
                        .px_3()
                        .py_1()
                        .flex_shrink_0()
                        .bg(c(BG_CARD))
                        .text_color(c(ACCENT_AMBER))
                        .child(message),
                )
            })
            .when(
                self.dock_launch.is_none() && self.workspace.tab().is_some(),
                |d| d.child(self.status_bar(cx)),
            )
            .when(self.dialog.is_some(), |d| d.child(self.render_dialog(cx)))
    }
}

#[cfg(test)]
mod tests {
    use super::{TerminalSelectionPayload, format_terminal_selection_prompt, local_terminal_choices};
    use aio_terminal::Shell;
    use std::path::PathBuf;

    #[test]
    fn terminal_menu_exposes_powershell_and_wsl_on_windows_and_stays_single_without_wsl() {
        let linux_profiles = vec![
            Shell::Local(PathBuf::from("/bin/bash")),
            Shell::Local(PathBuf::from("/bin/sh")),
        ];
        assert_eq!(
            local_terminal_choices(&linux_profiles),
            vec![("本地终端".to_string(), None)]
        );

        let pwsh = Shell::Local(PathBuf::from(r"C:\Program Files\PowerShell\7\pwsh.exe"));
        let cmd = Shell::Local(PathBuf::from(r"C:\Windows\System32\cmd.exe"));
        let ubuntu = Shell::Wsl("Ubuntu-24.04".into());
        let win_profiles = vec![cmd, pwsh.clone(), ubuntu.clone()];
        assert_eq!(
            local_terminal_choices(&win_profiles),
            vec![
                ("PowerShell".to_string(), Some(pwsh)),
                ("WSL · Ubuntu-24.04".to_string(), Some(ubuntu)),
            ]
        );
    }

    #[test]
    fn format_terminal_selection_prompt_uses_safe_fence_and_truncates_utf8() {
        let payload = TerminalSelectionPayload {
            text: "error: ```panic``` in 进程".to_string(),
            environment: "WSL · Ubuntu-24.04".to_string(),
            cwd: Some("/home/liqin/app".to_string()),
            ssh_host: None,
        };
        let quote = format_terminal_selection_prompt(&payload);
        assert!(quote.contains("终端环境：`WSL · Ubuntu-24.04`"));
        assert!(quote.contains("工作目录：`/home/liqin/app`"));
        assert!(quote.contains("````text\nerror: ```panic``` in 进程\n````"));

        let huge = TerminalSelectionPayload {
            text: "错".repeat(8_100),
            environment: "SSH · prod (root@10.0.0.1:22)".to_string(),
            cwd: None,
            ssh_host: None,
        };
        let clipped = format_terminal_selection_prompt(&huge);
        assert!(!clipped.contains("工作目录"));
        assert!(clipped.contains("…[内容过长已截断]"));
    }
}
