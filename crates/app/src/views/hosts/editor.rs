use super::*;
use anyhow::{Context as _, Result, ensure};

pub(super) struct Editor {
    pub host: Host,
    name: Entity<InputState>,
    address: Entity<InputState>,
    port: Entity<InputState>,
    user: Entity<InputState>,
    identity: Entity<InputState>,
    secret: Entity<InputState>,
    timeout: Entity<InputState>,
    keepalive: Entity<InputState>,
    jump: Entity<InputState>,
    group: Entity<InputState>,
    tags: Entity<InputState>,
    notes: Entity<InputState>,
    keys: Vec<String>,
    remember: bool,
}

impl Editor {
    fn new(host: Host, window: &mut Window, cx: &mut Context<HostsView>) -> Self {
        let mut input = |hint: &'static str, value: &str| {
            cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(hint)
                    .default_value(value.to_owned())
            })
        };
        Self {
            name: input("例如 生产 API 01", &host.name),
            address: input("主机名或 IP 地址", &host.address),
            port: input("22", &host.port.to_string()),
            user: input("留空使用当前用户", &host.user),
            identity: input("自动尝试 OpenSSH 默认私钥", &host.identity),
            timeout: input("10", &host.timeout.to_string()),
            keepalive: input("0 表示关闭", &host.keepalive.to_string()),
            jump: input("可选 · [用户@]主机[:端口]", &host.jump),
            group: input("留空则不分组", &host.group),
            tags: input("多个标签用逗号分隔", &host.tags.join(", ")),
            notes: input("可选", &host.notes),
            secret: cx.new(|cx| {
                InputState::new(window, cx)
                    .masked(true)
                    .placeholder(if host.credential.is_some() {
                        "已保存，留空保留原凭据"
                    } else {
                        "只保存在系统凭据管理器中"
                    })
            }),
            remember: host.credential.is_some(),
            host,
            keys: vec![],
        }
    }

    fn read(&self, cx: &App) -> Result<Host> {
        let value = |input: &Entity<InputState>| input.read(cx).value().trim().to_string();
        let mut h = self.host.clone();
        h.address = value(&self.address);
        h.name = value(&self.name);
        if h.name.is_empty() {
            h.name = h.address.clone();
        }
        h.user = value(&self.user);
        h.port = value(&self.port).parse().context("端口应为 1 到 65535")?;
        h.timeout = value(&self.timeout)
            .parse()
            .context("连接超时应为 1 到 300 秒")?;
        h.keepalive = value(&self.keepalive)
            .parse()
            .context("保活间隔应为 0 到 65535 秒")?;
        h.group = value(&self.group);
        h.tags = value(&self.tags)
            .split([',', '，'])
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        h.identity = if h.auth == Auth::Key {
            value(&self.identity)
        } else {
            String::new()
        };
        h.jump = value(&self.jump);
        h.notes = value(&self.notes);
        h.credential = None;
        h.validate()?;
        Ok(h)
    }
}

impl HostsView {
    pub(super) fn new_host(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let mut host = Host::default();
        match &self.filter {
            Filter::Project(pid) => host.projects.push(pid.clone()),
            Filter::Tag(t) => host.tags.push(t.clone()),
            Filter::Group(g) => host.group = g.clone(),
            _ => {}
        }
        self.show_editor(host, w, cx);
    }

    pub(super) fn edit(
        &mut self,
        id: Uuid,
        duplicate: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(h) = self.hosts.iter().find(|h| h.id == id) {
            self.show_editor(if duplicate { h.duplicate() } else { h.clone() }, w, cx);
        }
    }

    fn show_editor(&mut self, host: Host, w: &mut Window, cx: &mut Context<Self>) {
        self.error = None;
        let editor = Editor::new(host, w, cx);
        self.dialog = Some(Dialog::Edit(Box::new(editor)));
        cx.on_next_frame(w, |this, w, cx| {
            if let Some(Dialog::Edit(editor)) = &this.dialog {
                editor.name.update(cx, |input, cx| input.focus(w, cx));
            }
        });
        self.discover_keys(cx);
        cx.notify();
    }

    fn discover_keys(&mut self, cx: &mut Context<Self>) {
        let Some(Dialog::Edit(editor)) = &self.dialog else {
            return;
        };
        let env = editor.host.env.clone();
        let target = env.clone();
        let job = self
            .service
            .runtime()
            .spawn(async move { ssh::discover(&target).await });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(keys)) = job.await {
                let _ = this.update(cx, |this, cx| {
                    if let Some(Dialog::Edit(editor)) = &mut this.dialog
                        && editor.host.env == env
                    {
                        editor.keys = keys;
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    fn pick_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Dialog::Edit(editor)) = &self.dialog else {
            return;
        };
        let field = editor.identity.clone();
        let env = editor.host.env.clone();
        let result = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("选择 SSH 私钥".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let selection = result.await;
            let _ = this.update_in(cx, |this, w, cx| {
                let Some(Dialog::Edit(editor)) = &this.dialog else {
                    return;
                };
                if editor.identity != field || env != editor.host.env {
                    return;
                }
                match selection {
                    Ok(Ok(Some(paths))) => {
                        if let Some(path) = paths.first() {
                            field.update(cx, |st, cx| st.set_value(env.to_env_path(path), w, cx));
                        }
                    }
                    Ok(Ok(None)) => {}
                    _ => {
                        this.error =
                            Some("文件选择器不可用，请选择已探测的私钥或填写绝对路径".into())
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn test_editor(&mut self, cx: &mut Context<Self>) {
        if let Some(Dialog::Edit(e)) = &self.dialog {
            match e.read(cx) {
                Ok(h) => self.probe(h, cx),
                Err(err) => self.error = Some(err.to_string()),
            }
            cx.notify();
        }
    }

    pub(super) fn save_editor(&mut self, connect: bool, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(Dialog::Edit(e)) = &self.dialog else {
            return;
        };
        let result = (|| -> Result<_> {
            let mut host = e.read(cx)?;
            let original = self.hosts.iter().find(|h| h.id == host.id);
            host.projects
                .retain(|pid| self.service.get_project(pid).is_some());
            if original.is_some_and(|h| h.same_login(&host)) {
                host.last_connected = original.and_then(|h| h.last_connected);
                host.credential = original.and_then(|h| h.credential);
            } else {
                host.last_connected = None;
            }
            let mut secret = None;
            if e.remember {
                ensure!(
                    host.can_remember(),
                    "保存凭据需要本地直连并指定用户名或私钥绝对路径"
                );
                let input = e.secret.read(cx).value();
                if !input.is_empty() {
                    secret = Some(input.to_string());
                }
                ensure!(
                    secret.is_some() || host.credential.is_some(),
                    "请填写新凭据，或取消保存凭据并在终端认证"
                );
            } else {
                host.credential = None;
            }
            Ok((host, secret))
        })();
        match result {
            Err(err) => self.error = Some(err.to_string()),
            Ok((host, None)) => self.finish_save(host, connect, w, cx),
            Ok((mut host, Some(secret))) => {
                self.busy = true;
                self.error = None;
                let profile = host.clone();
                let job = self
                    .service
                    .runtime()
                    .spawn_blocking(move || ssh::remember(&profile, &secret));
                cx.spawn_in(w, async move |this, cx| {
                    let result = job.await;
                    let _ = this.update_in(cx, |this, w, cx| {
                        this.busy = false;
                        match result {
                            Ok(Ok(id)) => {
                                host.credential = Some(id);
                                this.finish_save(host, connect, w, cx);
                            }
                            Ok(Err(err)) => this.error = Some(err.to_string()),
                            Err(_) => this.error = Some("保存系统凭据失败".into()),
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
        }
        cx.notify();
    }

    fn finish_save(
        &mut self,
        mut host: Host,
        connect: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = host.id;
        let mut hosts = self.hosts.clone();
        let mut old = None;
        let new = host.credential;
        if let Some(previous) = hosts.iter_mut().find(|h| h.id == id) {
            old = previous.credential;
            if previous.same_login(&host) {
                host.last_connected = previous.last_connected;
            }
            *previous = host;
        } else {
            hosts.push(host);
        }
        if !self.persist(hosts) {
            if new != old
                && let Some(key) = new
            {
                self.discard_secret(key, cx);
            }
            return;
        }
        if new != old
            && let Some(key) = old
        {
            self.discard_secret(key, cx);
        }
        self.dismiss(cx);
        self.reset(w, cx);
        self.selected = Some(id);
        if connect {
            self.connect(id, None, cx);
        }
    }

    pub(super) fn editor_view(&self, e: &Editor, cx: &mut Context<Self>) -> Div {
        let mut body = column()
            .gap_3()
            .flex_shrink_0()
            .child(
                row()
                    .child(field("主机名称", &e.name))
                    .child(field("分组", &e.group)),
            )
            .child(
                row()
                    .child(field("地址", &e.address))
                    .child(div().w(px(84.)).child(field("端口", &e.port)))
                    .child(field("用户名", &e.user)),
            );
        if self.environments().len() > 1 || e.host.env.is_wsl() {
            body = body.child(row().flex_wrap().child(muted("运行环境")).children(
                self.environments().into_iter().enumerate().map(|(i, env)| {
                    choice(("ssh-env", i), env.label(), env == e.host.env).on_click(cx.listener(
                        move |this, _, w, cx| {
                            if let Some(Dialog::Edit(e)) = &mut this.dialog
                                && env != e.host.env
                            {
                                e.host.env = env.clone();
                                e.identity.update(cx, |st, cx| st.set_value("", w, cx));
                                e.keys.clear();
                                e.remember = false;
                                e.secret.update(cx, |st, cx| st.set_value("", w, cx));
                                this.discover_keys(cx);
                                cx.notify();
                            }
                        },
                    ))
                }),
            ));
        }
        body = body.child(
            row().child(muted("认证方式")).children(
                [Auth::Key, Auth::Agent, Auth::Password]
                    .into_iter()
                    .map(|auth| {
                        choice(auth.label(), auth.label(), auth == e.host.auth).on_click(
                            cx.listener(move |this, _, w, cx| {
                                if let Some(Dialog::Edit(e)) = &mut this.dialog
                                    && auth != e.host.auth
                                {
                                    e.host.auth = auth;
                                    e.remember = false;
                                    e.secret.update(cx, |st, cx| st.set_value("", w, cx));
                                    this.error = None;
                                    cx.notify();
                                }
                            }),
                        )
                    }),
            ),
        );
        if e.host.auth == Auth::Key {
            let keys = e.keys.clone();
            let input = e.identity.clone();
            body = body.child(
                row()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(form_input(&e.identity, false)),
                    )
                    .when(!keys.is_empty(), |d| {
                        d.child(
                            tool("identity-discovered", IconName::ChevronDown, "已探测的私钥")
                                .dropdown_menu(move |mut menu, _, _| {
                                    for key in &keys {
                                        let input = input.clone();
                                        let path = key.clone();
                                        menu = menu.item(PopupMenuItem::new(key.clone()).on_click(
                                            move |_, w, cx| {
                                                input.update(cx, |state, cx| {
                                                    state.set_value(path.clone(), w, cx)
                                                });
                                            },
                                        ));
                                    }
                                    menu
                                }),
                        )
                    })
                    .child(
                        tool("pick-identity", IconName::FolderOpen, "选择私钥")
                            .on_click(cx.listener(|this, _, w, cx| this.pick_key(w, cx))),
                    ),
            );
        }
        if e.host.auth != Auth::Agent {
            if !e.host.env.is_wsl() {
                body = body.child(
                    row()
                        .child(
                            choice(
                                "remember-ssh",
                                if e.remember {
                                    "✓ 保存到系统凭据管理器"
                                } else {
                                    "保存到系统凭据管理器"
                                },
                                e.remember,
                            )
                            .on_click(cx.listener(|this, _, w, cx| {
                                if let Some(Dialog::Edit(e)) = &mut this.dialog {
                                    e.remember = !e.remember;
                                    if !e.remember {
                                        e.secret.update(cx, |st, cx| st.set_value("", w, cx));
                                    }
                                    this.error = None;
                                    cx.notify();
                                }
                            })),
                        )
                        .when(!e.remember, |d| {
                            d.child(muted(if e.host.credential.is_some() {
                                "保存时清除旧凭据"
                            } else {
                                "需要时在终端输入"
                            }))
                        })
                        .when(e.remember, |d| {
                            d.child(field(
                                if e.host.auth == Auth::Key {
                                    "私钥口令"
                                } else {
                                    "登录密码"
                                },
                                &e.secret,
                            ))
                        }),
                );
            } else {
                body = body.child(muted("在 WSL 终端中完成认证"));
            }
        }
        let projects = self.service.list_projects();
        body.child(
            row()
                .child(field("跳板机", &e.jump))
                .child(div().w(px(114.)).child(field("超时（秒）", &e.timeout)))
                .child(div().w(px(114.)).child(field("保活（秒）", &e.keepalive))),
        )
        .child(
            row()
                .child(field("标签", &e.tags))
                .child(field("备注", &e.notes)),
        )
        .when(!projects.is_empty(), |d| {
            d.child(row().flex_wrap().child(muted("关联项目")).children(
                projects.into_iter().enumerate().map(|(i, project)| {
                    let pid = project.id;
                    choice(("link", i), project.name, e.host.projects.contains(&pid)).on_click(
                        cx.listener(move |this, _, _, cx| {
                            if let Some(Dialog::Edit(e)) = &mut this.dialog {
                                if e.host.projects.contains(&pid) {
                                    e.host.projects.retain(|id| *id != pid);
                                } else {
                                    e.host.projects.push(pid.clone());
                                }
                                cx.notify();
                            }
                        }),
                    )
                }),
            ))
        })
    }
}

fn field(label: &'static str, input: &Entity<InputState>) -> Div {
    column()
        .flex_1()
        .gap_1()
        .child(muted(label))
        .child(form_input(input, false))
}

fn choice(
    id: impl Into<ElementId>,
    text: impl Into<SharedString>,
    selected: bool,
) -> Stateful<Div> {
    div()
        .id(id)
        .px_2()
        .py_1()
        .rounded_md()
        .border_1()
        .max_w(px(185.))
        .truncate()
        .cursor_pointer()
        .border_color(c(if selected { ACCENT_BLUE } else { BORDER_STRONG }))
        .bg(c(if selected { ACCENT_BLUE_BG } else { BG_CARD }))
        .hover(|s| s.bg(c(BG_HOVER)))
        .child(text.into())
}
