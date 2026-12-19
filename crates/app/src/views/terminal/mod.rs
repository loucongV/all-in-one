mod controls;
mod files;
mod grid;
mod input;
mod integration;
mod settings;
pub(super) use integration::shell_blocks;

use std::collections::HashMap;
use std::time::Duration;

use aio_platform::ssh::Host;
use aio_terminal::{SftpDock, Shell, TerminalSettings};
use aio_workbench::terminal::{Axis, Launch, Layout, PaneId, TabId, Target, TerminalWorkspace};
use gpui::prelude::FluentBuilder as _;
use gpui::*;
use gpui_component::{
    Sizable,
    button::{Button, ButtonVariants},
    input::{InputEvent, InputState},
    menu::{ContextMenuExt, DropdownMenu, PopupMenuItem},
};

use crate::theme::*;

const GRID_CONTEXT: &str = "TerminalGrid";

// GPUI dispatches focus navigation before on_key_down. Leave these keys
// unbound in the grid so the existing terminal encoder receives them.
pub fn tab_bindings() -> [KeyBinding; 2] {
    ["tab", "shift-tab"].map(|key| KeyBinding::new(key, NoAction, Some(GRID_CONTEXT)))
}

pub struct TerminalView {
    workspace: TerminalWorkspace,
    files: files::FilePanels,
    pub settings: TerminalSettings,
    pub profiles: Vec<Shell>,
    dock_launch: Option<Launch>,
    focus: FocusHandle,
    search: Entity<InputState>,
    rename: Entity<InputState>,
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
    _inputs: Vec<Subscription>,
}

struct BranchLookup {
    pane: PaneId,
    cwd: String,
    revision: u64,
    name: Option<String>,
    _task: Task<()>,
}

pub enum TerminalEvent {
    Connections(Vec<(PaneId, Host)>),
    Hosts,
    Expand,
    Hide,
    Settings,
    Preferences,
    Agent {
        session: Option<String>,
        directory: String,
        environment: String,
        text: String,
    },
}

impl EventEmitter<TerminalEvent> for TerminalView {}

enum Dialog {
    Close(Vec<PaneId>),
    Paste(PaneId, String),
    RemoteCommand(PaneId, String),
    Rename(TabId),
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

    pub fn new(
        settings: TerminalSettings,
        runtime: tokio::runtime::Handle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("搜索终端输出"));
        let rename = cx.new(|cx| InputState::new(window, cx).placeholder("标签名称"));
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
        Self {
            workspace: TerminalWorkspace::default(),
            files: files::FilePanels::default(),
            settings,
            profiles: aio_terminal::native_shells(),
            dock_launch: None,
            focus: cx.focus_handle(),
            search,
            rename,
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
            _inputs: vec![search_input, rename_input],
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

    fn send_selection_to_agent(&mut self, cx: &mut Context<Self>) {
        if let Some(pane) = self.workspace.pane()
            && let Ok(term) = &pane.terminal
            && let Some(text) = term.selected_text()
        {
            if pane.launch.target.host().is_some() && sensitive_output(&text) {
                self.notice = Some("选区可能包含凭据或私钥，请移除敏感行后重试".into());
                cx.notify();
                return;
            }
            cx.emit(TerminalEvent::Agent {
                session: pane.launch.agent_session.clone(),
                directory: pane.launch.cwd.clone().unwrap_or_else(|| "未报告".into()),
                environment: pane.launch.target.environment_label(),
                text,
            });
        } else {
            self.notice = Some("请先选中需要交给 Agent 的输出".into());
        }
        cx.notify();
    }
}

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
            .bg(c(BG_CANVAS))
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
                cx.listener(|this, _, _, _| {
                    this.drag = None;
                    this.files.resize = None;
                }),
            )
            .child(self.toolbar(window, cx))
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
            content = content.child(
                div().flex_1().flex().items_center().justify_center().child(
                    action_button("new-terminal")
                        .primary()
                        .icon(IconName::Plus)
                        .label("新建终端")
                        .on_click(
                            cx.listener(|this, _, window, cx| this.new_tab(None, window, cx)),
                        ),
                ),
            );
        }
        root.child(content.when_some(panel, |d, panel| d.child(panel)))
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
            .when(self.dock_launch.is_none(), |d| d.child(self.status_bar(cx)))
            .when(self.dialog.is_some(), |d| d.child(self.render_dialog(cx)))
    }
}
