use aio_platform::ExecutionEnv;

use super::*;
use crate::app_view::{AioApp, DomainTab, ResizeTarget};

impl TerminalView {
    pub fn refresh_ssh_credentials(&mut self, saved: &Host) {
        // Only future launches change. Never redirect a pane or reuse a password on a different login.
        for pane in self.workspace.panes.values_mut() {
            if let Target::Ssh(host) = &mut pane.launch.target
                && host.id == saved.id
            {
                host.credential = if host.same_login(saved) {
                    saved.credential
                } else {
                    None
                };
            }
        }
    }
}

impl AioApp {
    /// Centralized domain exit invariant helper: persists Code state, exits Wiki context,
    /// clears SSH/SQL transient state, and updates `self.domain` to `next`.
    pub(crate) fn transition_domain_to(&mut self, next: DomainTab, cx: &mut Context<Self>) -> DomainTab {
        self.close_machine_load_popover(cx);
        let prev_domain = self.domain;
        if prev_domain == DomainTab::Code && next != DomainTab::Code {
            self.code.update(cx, |view, cx| view.persist_state(cx));
        }
        if prev_domain == DomainTab::Vault && next != DomainTab::Vault {
            self.leave_wiki_domain(cx);
        }
        if prev_domain == DomainTab::Ssh && next != DomainTab::Ssh {
            self.hosts.update(cx, |view, _| view.on_leave_domain());
            self.invalidate_at_mentions();
        }
        if prev_domain == DomainTab::Sql && next != DomainTab::Sql {
            self.invalidate_at_mentions();
        }
        self.domain = next;
        prev_domain
    }

    pub fn select_domain(
        &mut self,
        domain: DomainTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let prev_domain = self.transition_domain_to(domain, cx);
        if self.bot_dock_open {
            self.close_other_right_splits(crate::app_view::RightSplitSlot::BotDock, cx);
        } else if self.todo_drawer.open {
            self.close_other_right_splits(crate::app_view::RightSplitSlot::TodoDrawer, cx);
        }
        if domain == DomainTab::Vault && prev_domain != DomainTab::Vault {
            self.enter_wiki_domain(cx);
        }
        if domain == DomainTab::Ssh && prev_domain != DomainTab::Ssh {
            self.hosts.update(cx, |view, cx| view.on_enter_domain(cx));
        }
        if domain == DomainTab::Code && prev_domain != DomainTab::Code {
            self.code.update(cx, |view, cx| view.refresh_git(cx));
        }
        if domain == DomainTab::Agent {
            self.scroll_timeline_to_bottom(cx);
            if self.dock_open {
                self.open_terminal_dock(window, cx);
            }
        } else if domain == DomainTab::Terminal {
            let ai_open = self.terminal_ai_open;
            let active_sid = self.selected_session_id.clone();
            self.terminal.update(cx, |view, cx| {
                view.dock_launch = None;
                view.set_ai_split_open(ai_open, cx);
                view.set_active_session_id(active_sid);
                view.refresh_hosts();
                if !view.workspace.tabs.is_empty() {
                    view.focus_grid(window, cx);
                }
            });
        }
        cx.notify();
    }

    pub fn set_terminal_dock_maximized(&mut self, maximized: bool, cx: &mut Context<Self>) {
        if self.dock_maximized == maximized {
            return;
        }
        self.dock_maximized = maximized;
        self.terminal.update(cx, |view, cx| {
            view.dock_maximized = maximized;
            cx.notify();
        });
        cx.notify();
    }

    pub fn toggle_terminal_dock_maximized(&mut self, cx: &mut Context<Self>) {
        if !self.dock_open {
            return;
        }
        self.set_terminal_dock_maximized(!self.dock_maximized, cx);
    }

    pub fn close_terminal_dock(&mut self, cx: &mut Context<Self>) {
        self.dock_open = false;
        if self.dock_maximized {
            self.dock_maximized = false;
            self.terminal.update(cx, |view, cx| {
                view.dock_maximized = false;
                cx.notify();
            });
        }
    }

    pub fn toggle_terminal_dock_side(&mut self, cx: &mut Context<Self>) {
        self.dock_side = match self.dock_side {
            aio_workbench::TerminalDockSide::Bottom => aio_workbench::TerminalDockSide::Right,
            aio_workbench::TerminalDockSide::Right => aio_workbench::TerminalDockSide::Bottom,
        };
        let side = self.dock_side;
        if self.dock_open && side == aio_workbench::TerminalDockSide::Right {
            self.close_other_right_splits(crate::app_view::RightSplitSlot::TerminalRightDock, cx);
        }
        self.dock_maximized = false;
        self.terminal.update(cx, |view, cx| {
            view.dock_side = side;
            view.dock_maximized = false;
            cx.notify();
        });
        self.save_ui_prefs();
        cx.notify();
    }

    pub(crate) fn terminal_dock_width_bounds(stage_width: f32) -> (f32, f32) {
        let min_w = 280.0_f32;
        let max_by_stage = (stage_width - 340.0).min(stage_width * 0.65);
        (min_w, max_by_stage.max(min_w))
    }

    pub fn toggle_terminal_dock(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.dock_open {
            self.close_terminal_dock(cx);
            self.main_slot.input.update(cx, |st, cx| st.focus(window, cx));
            cx.notify();
        } else {
            self.open_terminal_dock(window, cx);
        }
    }

    fn open_terminal_dock(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let sid = self.selected_session_id.clone();
        let env = self.current_project_env();
        let cwd = self.current_snapshot().map(|s| s.record.cwd).or_else(|| {
            self.selected_project_id
                .as_deref()
                .and_then(|pid| self.service.get_project(pid))
                .map(|p| p.root_path)
        });
        let shell = Shell::for_env(
            &env,
            self.terminal_prefs.default_shell.as_ref(),
            &self.terminal.read(cx).profiles,
        );
        let Ok(shell) = shell else {
            self.show_toast("当前项目环境没有可用的 Shell", cx);
            return;
        };
        if self.dock_side == aio_workbench::TerminalDockSide::Right {
            self.close_other_right_splits(crate::app_view::RightSplitSlot::TerminalRightDock, cx);
        }
        self.dock_open = true;
        let viewport = window.viewport_size();
        let win_w = f32::from(viewport.width);
        let win_h = f32::from(viewport.height);
        let sidebar_w = if self.sidebars.agent_open {
            self.sidebars.width
        } else {
            0.0
        };
        let bot_w = if self.bot_dock_open {
            self.right_panes.conversation + 12.0
        } else {
            0.0
        };
        let stage_w = (win_w - sidebar_w - bot_w - 20.0).max(320.0);
        let stage_h = (win_h - crate::theme::TITLEBAR_HEIGHT - 20.0).max(200.0);
        let (pane_w, pane_h) = match self.dock_side {
            aio_workbench::TerminalDockSide::Bottom => {
                let h = self.dock_height.min((win_h - 290.0).max(162.0));
                (stage_w, (h - 36.0).max(80.0))
            }
            aio_workbench::TerminalDockSide::Right => {
                let (min_w, max_w) = Self::terminal_dock_width_bounds(stage_w);
                let w = self.dock_width.clamp(min_w, max_w);
                (w, (stage_h - 36.0).max(80.0))
            }
        };
        let fallback_size =
            grid::estimate_size_for_pixels(pane_w, pane_h, f32::from(self.terminal_prefs.font_size));
        self.terminal.update(cx, |view, cx| {
            let project = Launch {
                target: Target::Shell(shell),
                cwd: cwd.clone(),
                agent_session: sid.clone(),
            };
            view.dock_launch = Some(project.clone());
            view.set_active_session_id(sid.clone());
            if sid
                .as_deref()
                .is_some_and(|sid| view.workspace.focus_agent(sid))
                || (sid.is_none() && view.workspace.pane().is_some_and(|p| {
                    p.launch.agent_session.is_none()
                        && p.launch.cwd == cwd
                        && matches!(&p.launch.target, Target::Shell(shell) if shell.env() == env)
                }))
            {
                view.focus_grid(window, cx);
            } else {
                view.open_with_fallback_size(project, None, Some(fallback_size), window, cx);
            }
        });
        cx.notify();
    }

    pub fn connect_host(
        &mut self,
        request: &crate::views::hosts::Connect,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let host = &request.host;
        self.transition_domain_to(DomainTab::Terminal, cx);
        self.terminal.update(cx, |view, cx| {
            view.dock_launch = None;
            if let Some(delay) = request.latency {
                view.latency.insert(host.id, delay);
            } else {
                view.latency.remove(&host.id);
            }
            view.workspace.open_with_credential(
                Launch {
                    target: Target::Ssh(Box::new(host.clone())),
                    cwd: None,
                    agent_session: None,
                },
                None,
                &view.settings,
                request.temporary.clone(),
            );
            view.focus_opened_pane(window, cx);
        });
        cx.notify();
    }

    pub fn handle_terminal_event(
        &mut self,
        event: &TerminalEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            TerminalEvent::Connections(active) => self
                .hosts
                .update(cx, |view, cx| view.connections(active, cx)),
            TerminalEvent::ToggleDockMaximize => self.toggle_terminal_dock_maximized(cx),
            TerminalEvent::Hide => self.toggle_terminal_dock(window, cx),
            TerminalEvent::ToggleDockSide => self.toggle_terminal_dock_side(cx),
            TerminalEvent::Preferences => {
                self.terminal_prefs = self.terminal.read(cx).settings.clone();
                self.save_ui_prefs();
            }
            TerminalEvent::OpenVaultPicker => {
                self.open_vault_picker(window, cx);
            }
            TerminalEvent::FillVaultSecret {
                entry_id,
                submit_enter,
            } => {
                self.fill_vault_secret_to_terminal(entry_id, *submit_enter, window, cx);
            }
            TerminalEvent::ToggleAiSplit => {
                self.toggle_terminal_ai_split(window, cx);
            }
            TerminalEvent::QuoteSelectionToAi(payload) => {
                self.quote_terminal_selection_to_ai(payload.as_deref().cloned(), window, cx);
            }
            TerminalEvent::QuoteSelectionToSession {
                payload,
                session_id,
            } => {
                self.quote_terminal_selection_to_session(
                    payload.as_deref().cloned(),
                    session_id.clone(),
                    window,
                    cx,
                );
            }
            TerminalEvent::QuoteSelectionToNewSession(payload) => {
                self.quote_terminal_selection_to_new_session(
                    payload.as_deref().cloned(),
                    window,
                    cx,
                );
            }
        }
        cx.notify();
    }

    pub fn toggle_terminal_ai_split(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let open = !self.terminal_ai_open;
        self.set_terminal_ai_open(open, cx);
        if open {
            if self.current_snapshot().is_some() {
                self.scroll_timeline_to_bottom(cx);
                self.focus_composer(window, cx);
            }
        } else {
            self.terminal.update(cx, |view, cx| {
                if !view.workspace.tabs.is_empty() {
                    view.focus_grid(window, cx);
                }
            });
        }
        cx.notify();
    }

    pub fn open_new_session_modal_for_terminal_split(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(pid) = self.selected_project_id.clone().or_else(|| {
            self.service
                .list_projects()
                .into_iter()
                .next()
                .map(|p| p.id)
        }) {
            self.open_new_session_modal(pid, window, cx);
        } else {
            self.open_add_project_modal(window, cx);
        }
    }

    fn apply_terminal_quote_payload(
        &mut self,
        payload: &TerminalSelectionPayload,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(host) = payload.ssh_host.clone() {
            let ctx_ref = crate::views::agent_stage::PendingContextRef::Host(host);
            if !self
                .main_slot
                .pending_context_refs
                .iter()
                .any(|existing| existing.same_target(&ctx_ref))
            {
                self.main_slot.pending_context_refs.push(ctx_ref);
            }
        }
        let term_ref = crate::views::agent_stage::PendingContextRef::Terminal(payload.clone());
        if !self
            .main_slot
            .pending_context_refs
            .iter()
            .any(|existing| existing.same_target(&term_ref))
        {
            self.main_slot.pending_context_refs.push(term_ref);
        }
        self.flush_pending_main_composer_text(window, cx);
        self.main_slot.input.update(cx, |st, cx| {
            st.focus(window, cx);
        });
    }

    fn reveal_quote_target_composer(&mut self, cx: &mut Context<Self>) {
        if self.domain == DomainTab::Terminal {
            self.set_terminal_ai_open(true, cx);
        } else if self.domain == DomainTab::Agent && self.dock_maximized {
            self.set_terminal_dock_maximized(false, cx);
        }
    }

    pub fn quote_terminal_selection_to_ai(
        &mut self,
        payload: Option<TerminalSelectionPayload>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.reveal_quote_target_composer(cx);
        let Some(payload) = payload else {
            if self.current_snapshot().is_some() {
                self.scroll_timeline_to_bottom(cx);
                self.focus_composer(window, cx);
            }
            self.show_toast("请先在终端划选一段输出，或直接在右侧输入提问", cx);
            cx.notify();
            return;
        };

        self.apply_terminal_quote_payload(&payload, window, cx);
        if self.current_snapshot().is_some() {
            self.scroll_timeline_to_bottom(cx);
            self.show_toast("已引用终端输出到 AI 输入框", cx);
        } else {
            self.show_toast("已引用终端输出，请先选择或新建会话后发送", cx);
        }
        cx.notify();
    }

    pub fn quote_terminal_selection_to_session(
        &mut self,
        payload: Option<TerminalSelectionPayload>,
        session_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let session_title = self
            .service
            .session_snapshot(&session_id)
            .map(|s| s.record.title)
            .unwrap_or_else(|| "目标会话".to_string());
        self.select_session(session_id, cx);
        self.reveal_quote_target_composer(cx);
        if let Some(payload) = payload {
            self.apply_terminal_quote_payload(&payload, window, cx);
            self.scroll_timeline_to_bottom(cx);
            self.show_toast(format!("已引用终端输出到「{session_title}」"), cx);
        } else {
            self.scroll_timeline_to_bottom(cx);
            self.focus_composer(window, cx);
        }
        cx.notify();
    }

    pub fn quote_terminal_selection_to_new_session(
        &mut self,
        payload: Option<TerminalSelectionPayload>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.reveal_quote_target_composer(cx);
        if let Some(payload) = payload {
            if let Some(host) = payload.ssh_host.clone() {
                let host_ref = crate::views::agent_stage::PendingContextRef::Host(host);
                if !self
                    .staged_new_session_context_refs
                    .iter()
                    .any(|existing| existing.same_target(&host_ref))
                {
                    self.staged_new_session_context_refs.push(host_ref);
                }
            }
            let term_ref = crate::views::agent_stage::PendingContextRef::Terminal(payload);
            if !self
                .staged_new_session_context_refs
                .iter()
                .any(|existing| existing.same_target(&term_ref))
            {
                self.staged_new_session_context_refs.push(term_ref);
            }
        }
        self.open_new_session_modal_for_terminal_split(window, cx);
        self.show_toast("已暂存终端引用，新建会话后自动带入", cx);
        cx.notify();
    }

    pub fn terminal_toggle(&self, cx: &mut Context<Self>) -> AnyElement {
        let active = self.dock_open;
        crate::ui::toolbar_group_item("subbar-terminal-toggle", active)
            .w(px(26.0))
            .tooltip(tip("展开 / 收起项目内嵌终端"))
            .child(
                icon(IconName::SquareTerminal, 14.0)
                    .flex_shrink_0()
                    .text_color(c(if active { ACCENT_BLUE } else { TEXT_SECONDARY })),
            )
            .on_click(cx.listener(|this, _, w, cx| this.toggle_terminal_dock(w, cx)))
            .into_any_element()
    }

    pub fn agent_with_terminal(
        &self,
        inspector: Option<AnyElement>,
        has_left_sidebar: bool,
        stage_width: f32,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.dock_open && self.dock_maximized {
            return crate::ui::stage_island_row(has_left_sidebar)
                .flex_col()
                .child(
                    crate::ui::island_frame(crate::theme::TERMINAL_BG)
                        .flex_1()
                        .min_w_0()
                        .min_h_0()
                        .w_full()
                        .child(self.terminal.clone()),
                )
                .into_any_element();
        }

        let height = self
            .dock_height
            .min((f32::from(window.viewport_size().height) - 290.).max(162.));
        let (min_w, max_w) = Self::terminal_dock_width_bounds(stage_width);
        let width = self.dock_width.clamp(min_w, max_w);
        let is_right = self.dock_side == aio_workbench::TerminalDockSide::Right;
        let resizing_terminal = self.resizing == Some(ResizeTarget::Terminal);

        let container = crate::ui::stage_island_row(has_left_sidebar)
            .when(is_right, |d| d.flex_row())
            .when(!is_right, |d| d.flex_col())
            .child(
                // Primary Conversation island + peer right File Inspector island (Bento grid)
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .flex()
                    .flex_row()
                    .child(
                        crate::ui::island_frame(BG_CANVAS)
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .child(self.render_agent_stage(cx)),
                    )
                    .when_some(inspector, |d, el| d.child(el)),
            );

        container
            .when(self.dock_open && !is_right, |d| {
                d.child(
                    crate::ui::horizontal_trough_seam(
                        "resize-dock",
                        "resize-dock-seam",
                        resizing_terminal,
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.resizing = Some(ResizeTarget::Terminal);
                            cx.stop_propagation();
                        }),
                    ),
                )
                .child(
                    // Independent bottom rounded Terminal island (Bento multi-island grid)
                    crate::ui::island_frame(crate::theme::TERMINAL_BG)
                        .h(px(height))
                        .w_full()
                        .flex_shrink_0()
                        .child(self.terminal.clone()),
                )
            })
            .when(self.dock_open && is_right, |d| {
                d.child(
                    crate::ui::vertical_trough_seam(
                        "resize-dock",
                        "resize-dock-seam",
                        resizing_terminal,
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.resizing = Some(ResizeTarget::Terminal);
                            cx.stop_propagation();
                        }),
                    ),
                )
                .child(
                    // Independent right rounded Terminal island (side-by-side Bento split)
                    crate::ui::island_frame(crate::theme::TERMINAL_BG)
                        .w(px(width))
                        .min_h_0()
                        .flex_shrink_0()
                        .child(self.terminal.clone()),
                )
            })
            .into_any_element()
    }
}

impl TerminalView {
    /// Opens a fresh shell tab targeting `env` (Local or WSL) and runs `command` once the
    /// prompt is ready (used for interactive CLI login such as `agy login` / `codex login`).
    pub fn open_env_and_run_command(
        &mut self,
        env: &ExecutionEnv,
        command: String,
        execute: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let shell = match env {
            ExecutionEnv::Wsl { distro } => Some(Shell::Wsl(distro.clone())),
            ExecutionEnv::Local => self
                .settings
                .default_shell
                .clone()
                .filter(|s| matches!(s, Shell::Local(_)))
                .or_else(|| {
                    self.profiles
                        .iter()
                        .find(|s| matches!(s, Shell::Local(_)))
                        .cloned()
                }),
        };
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
        self.dispatch_command_when_ready(command, execute, window, cx);
    }

    fn fill_command(&mut self, command: String, window: &Window, cx: &mut Context<Self>) {
        self.dispatch_command_when_ready(command, false, window, cx);
    }

    fn dispatch_command_when_ready(
        &mut self,
        command: String,
        execute: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let Some(id) = self.workspace.active_id() else {
            return;
        };
        // Before the first prompt the PTY may still be echoing in canonical mode.
        // Changing focus or typing cancels this task instead of appending to a new input.
        self.pending_command = Some(cx.spawn_in(window, async move |view, cx| {
            let deadline = std::time::Instant::now() + Duration::from_secs(4);
            loop {
                let waiting = view.update_in(cx, |view, window, cx| {
                    if view.workspace.active_id() != Some(id) || !view.focus.is_focused(window) {
                        return false;
                    }
                    let Some(term) = view.workspace.terminal() else {
                        return false;
                    };
                    if term.awaiting_prompt() {
                        if std::time::Instant::now() < deadline {
                            return true;
                        }
                        view.notice = Some("Shell 尚未就绪，请稍后重试".into());
                    } else {
                        let result = if execute {
                            term.send_command_snippet(&command, true)
                        } else {
                            term.insert_command(&command)
                        };
                        view.notice = result.err().map(|e| e.to_string());
                    }
                    cx.notify();
                    false
                });
                if !matches!(waiting, Ok(true)) {
                    break;
                }
                cx.background_executor()
                    .timer(Duration::from_millis(32))
                    .await;
            }
        }));
    }

    pub(super) fn status_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        let pane = self.workspace.pane();
        let running = pane.is_some_and(|p| p.running());
        let ssh = pane.is_some_and(|p| p.launch.target.host().is_some());
        let connected = pane.is_some_and(|p| p.connected_since.is_some());
        let branch = self
            .branch
            .as_ref()
            .filter(|b| Some(b.pane) == self.workspace.active_id())
            .and_then(|b| b.name.clone());
        let title = pane
            .map(|p| {
                let Target::Shell(shell) = &p.launch.target else {
                    let elapsed = p
                        .connected_since
                        .map(|time| time.elapsed().as_secs())
                        .unwrap_or(0);
                    return format!(
                        "{}    {:02}:{:02}:{:02}    {}",
                        p.launch.target.environment_label(),
                        elapsed / 3600,
                        elapsed / 60 % 60,
                        elapsed % 60,
                        p.launch.cwd.as_deref().unwrap_or("")
                    );
                };
                let environment = match shell {
                    Shell::Local(_) => {
                        format!("{}    {}", shell.environment_label(), shell.label())
                    }
                    Shell::Wsl(_) => shell.environment_label(),
                };
                format!(
                    "{}    {}",
                    environment,
                    p.launch.cwd.as_deref().unwrap_or("~")
                )
            })
            .unwrap_or_default();
        div()
            .flex_shrink_0()
            .h(px(STATUSBAR_HEIGHT))
            .border_t_1()
            .border_color(c(BORDER_SUBTLE))
            .px_3()
            .flex()
            .items_center()
            .gap_3()
            .text_size(crate::theme::text_caption())
            .text_color(c(TEXT_SECONDARY))
            .child(
                div()
                    .size(px(6.))
                    .rounded_full()
                    .bg(c(if ssh && running && !connected {
                        ACCENT_AMBER
                    } else if running {
                        ACCENT_GREEN
                    } else {
                        TEXT_MUTED
                    })),
            )
            .child(if ssh {
                if connected {
                    "已连接"
                } else if running {
                    "连接中"
                } else {
                    "已断开"
                }
            } else if running {
                "运行中"
            } else if pane.is_some() {
                "未运行"
            } else {
                "无终端"
            })
            .when_some(branch, |d, name| {
                d.child(
                    div()
                        .id("terminal-branch")
                        .max_w(px(230.))
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(icon(IconName::GitBranch, 14.))
                        .child(div().truncate().child(name.clone()))
                        .tooltip(move |window, cx| {
                            gpui_component::tooltip::Tooltip::new(name.clone()).build(window, cx)
                        }),
                )
            })
            .child(
                div()
                    .id("terminal-location")
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .child(title.clone())
                    .tooltip(move |window, cx| {
                        gpui_component::tooltip::Tooltip::new(title.clone()).build(window, cx)
                    }),
            )
            .child(format!(
                "{} 个终端     UTF-8     {}px",
                self.workspace.panes.len(),
                self.settings.font_size
            ))
            .when(ssh, |d| d.child(self.files_button(cx)))
            .into_any_element()
    }
}

pub(in crate::views) fn shell_blocks(text: &str) -> Vec<String> {
    if !text.contains("```") && !text.contains("~~~") {
        return Vec::new();
    }
    let Ok(root) = markdown::to_mdast(text, &markdown::ParseOptions::default()) else {
        return Vec::new();
    };
    let mut snippets = Vec::new();
    collect_shell_blocks(&root, &mut snippets);
    snippets
}

fn collect_shell_blocks(node: &markdown::mdast::Node, snippets: &mut Vec<String>) {
    if let markdown::mdast::Node::Code(block) = node
        && matches!(
            block.lang.as_deref(),
            Some("bash" | "zsh" | "sh" | "shell" | "fish" | "powershell" | "pwsh" | "cmd")
        )
        && !block.value.trim().is_empty()
    {
        snippets.push(block.value.trim_end().to_owned());
    } else if let Some(children) = node.children() {
        for child in children {
            collect_shell_blocks(child, snippets);
        }
    }
}

impl AioApp {
    pub fn command_to_terminal(
        &self,
        index: usize,
        snippets: Vec<String>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let view = cx.entity().downgrade();
        let terminals = self.terminal.read(cx);
        let mut remote: Vec<_> = terminals
            .workspace
            .panes
            .iter()
            .filter_map(|(&id, pane)| {
                let host = pane.launch.target.host()?;
                pane.connected_since.map(|_| (id, host.name.clone()))
            })
            .collect();
        remote.sort();
        Button::new(("message-terminal", index))
            .ghost()
            .xsmall()
            .icon(IconName::Terminal)
            .label("填入终端")
            .tooltip("选择 Shell 命令，填入后自行按回车执行")
            .dropdown_menu(move |mut menu, _, _| {
                for snippet in &snippets {
                    let command = snippet.clone();
                    let view = view.clone();
                    let title = command
                        .lines()
                        .next()
                        .unwrap_or_default()
                        .chars()
                        .take(56)
                        .collect::<String>();
                    for (id, name) in &remote {
                        let id = *id;
                        let view = view.clone();
                        let command = command.clone();
                        menu = menu.item(
                            PopupMenuItem::new(format!("SSH · {name} #{id}   {title}")).on_click(
                                move |_, window, cx| {
                                    let _ = view.update(cx, |this, cx| {
                                        this.select_domain(DomainTab::Terminal, window, cx);
                                        this.terminal.update(cx, |view, cx| {
                                            view.workspace.focus(id);
                                            view.focus_grid(window, cx);
                                            if view.workspace.active_id() != Some(id)
                                                || view
                                                    .workspace
                                                    .pane()
                                                    .is_none_or(|p| p.connected_since.is_none())
                                            {
                                                view.notice = Some("远程连接已断开".into());
                                            } else if command.contains(['\n', '\r']) {
                                                view.notice =
                                                    Some("请逐条检查并手动粘贴多行远程命令".into());
                                            } else {
                                                view.dialog = Some(Dialog::RemoteCommand(
                                                    id,
                                                    command.clone(),
                                                ));
                                            }
                                            cx.notify();
                                        });
                                    });
                                },
                            ),
                        );
                    }
                    let title = if remote.is_empty() {
                        title
                    } else {
                        format!("项目终端   {title}")
                    };
                    menu = menu.item(PopupMenuItem::new(title).on_click(move |_, window, cx| {
                        let _ = view.update(cx, |this, cx| {
                            this.open_terminal_dock(window, cx);
                            if !this.dock_open {
                                return;
                            }
                            let sid = this.selected_session_id.clone();
                            this.terminal.update(cx, |view, cx| {
                                if let Some(pane) = view.workspace.pane()
                                    && matches!(pane.launch.target, Target::Shell(_))
                                    && pane.launch.agent_session == sid
                                    && pane.terminal.is_ok()
                                {
                                    view.fill_command(command.clone(), window, cx);
                                }
                            });
                        });
                    }));
                }
                menu.max_h(px(250.)).scrollable(true)
            })
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::shell_blocks;

    #[test]
    fn remote_selection_flags_private_keys_and_common_credential_formats() {
        for sensitive in [
            "-----BEGIN OPENSSH PRIVATE KEY-----",
            "password: example",
            "export API_KEY='example'",
            r#"{"token": "example"}"#,
            "Authorization: Bearer example",
        ] {
            assert!(super::sensitive_output(sensitive));
        }
        assert!(!super::sensitive_output("active (running) since Saturday"));
    }

    #[test]
    fn command_menu_ignores_output_blocks_and_inline_code() {
        let text = "~~~bash\necho hello\n~~~\n\n~~~text\nexample\n~~~\n";
        assert_eq!(shell_blocks(text), vec!["echo hello"]);
        assert!(shell_blocks("ordinary message").is_empty());
    }
}
