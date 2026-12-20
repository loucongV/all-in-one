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
    pub fn select_domain(
        &mut self,
        domain: DomainTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.domain == DomainTab::Code && domain != DomainTab::Code {
            self.code.update(cx, |view, cx| view.persist_state(cx));
        }
        self.domain = domain;
        if domain == DomainTab::Agent && self.dock_open {
            self.open_terminal_dock(window, cx);
        } else if domain == DomainTab::Terminal {
            self.terminal.update(cx, |view, cx| {
                view.dock_launch = None;
                if view.workspace.tabs.is_empty() {
                    view.new_tab(None, window, cx);
                } else {
                    view.focus_grid(window, cx);
                }
            });
        }
        cx.notify();
    }

    pub fn toggle_terminal_dock(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.dock_open {
            self.dock_open = false;
            self.composer.update(cx, |st, cx| st.focus(window, cx));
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
        self.dock_open = true;
        self.terminal.update(cx, |view, cx| {
            let project = Launch {
                target: Target::Shell(shell),
                cwd: cwd.clone(),
                agent_session: sid.clone(),
            };
            view.dock_launch = Some(project.clone());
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
                view.open(project, None, window, cx);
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
        self.domain = DomainTab::Terminal;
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
            TerminalEvent::Hosts => self.select_domain(DomainTab::Ssh, window, cx),
            TerminalEvent::Connections(active) => self
                .hosts
                .update(cx, |view, cx| view.connections(active, cx)),
            TerminalEvent::Expand => self.select_domain(DomainTab::Terminal, window, cx),
            TerminalEvent::Hide => self.toggle_terminal_dock(window, cx),
            TerminalEvent::Settings => {
                self.terminal_settings_open = true;
                self.domain = DomainTab::Settings;
            }
            TerminalEvent::Preferences => {
                self.terminal_prefs = self.terminal.read(cx).settings.clone();
                self.save_ui_prefs();
            }
            TerminalEvent::Agent {
                session,
                directory,
                environment,
                text,
            } => {
                let Some(sid) = session.clone().or_else(|| self.selected_session_id.clone()) else {
                    self.select_domain(DomainTab::Agent, window, cx);
                    self.show_toast("请先新建或选择一个 Agent 会话", cx);
                    return;
                };
                if self
                    .service
                    .session_snapshot(&sid)
                    .is_none_or(|s| s.record.archived)
                {
                    self.show_toast("关联的 Agent 会话已删除或归档", cx);
                    return;
                }
                if Some(&sid) != self.selected_session_id.as_ref() {
                    self.select_session(sid, cx);
                }
                self.select_domain(DomainTab::Agent, window, cx);
                let output = format!(
                    "请帮我分析以下终端输出。\n环境 {environment}  目录 {directory}\n\n{text}"
                );
                self.composer.update(cx, |st, cx| {
                    let draft = st.value();
                    let prompt = if draft.is_empty() {
                        output
                    } else {
                        format!("{draft}\n\n{output}")
                    };
                    st.set_value(prompt, window, cx);
                    st.focus(window, cx);
                });
            }
        }
        cx.notify();
    }

    pub fn terminal_toggle(&self, cx: &mut Context<Self>) -> AnyElement {
        div()
            .id("status-terminal")
            .flex()
            .items_center()
            .gap_1()
            .px_2()
            .h(px(19.))
            .rounded_sm()
            .when(self.dock_open, |d| d.bg(c(ACCENT_BLUE_BG)))
            .hover(|d| d.bg(c(BG_HOVER)))
            .cursor_pointer()
            .text_color(c(if self.dock_open {
                ACCENT_BLUE
            } else {
                TEXT_SECONDARY
            }))
            .tooltip(tip("切换项目终端"))
            .child(icon(IconName::Terminal, 13.))
            .child("终端")
            .on_click(cx.listener(|this, _, w, cx| this.toggle_terminal_dock(w, cx)))
            .into_any_element()
    }

    pub fn agent_with_terminal(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let height = self
            .dock_height
            .min((f32::from(window.viewport_size().height) - 290.).max(162.));
        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .min_h_0()
                    .flex_1()
                    .flex()
                    .overflow_hidden()
                    .child(self.render_agent_stage(cx)),
            )
            .when(self.dock_open, |d| {
                d.child(
                    div()
                        .id("resize-dock")
                        .h(px(4.))
                        .w_full()
                        .flex_shrink_0()
                        .cursor_row_resize()
                        .bg(c(BORDER_SUBTLE))
                        .hover(|d| d.bg(c(ACCENT_BLUE)))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.resizing = Some(ResizeTarget::Terminal);
                                cx.stop_propagation();
                            }),
                        ),
                )
                .child(
                    div()
                        .h(px(height))
                        .flex_shrink_0()
                        .overflow_hidden()
                        .child(self.terminal.clone()),
                )
            })
            .into_any_element()
    }
}

impl TerminalView {
    fn fill_command(&mut self, command: String, window: &Window, cx: &mut Context<Self>) {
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
                        view.notice = term.insert_command(&command).err().map(|e| e.to_string());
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
            .bg(c(BG_CHROME))
            .px_3()
            .flex()
            .items_center()
            .gap_3()
            .text_size(px(11.))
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
                        .child(icon(IconName::GitBranch, 13.))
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
