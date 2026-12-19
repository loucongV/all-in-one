use super::*;
use anyhow::{Context as _, Result, ensure};
use gpui_component::checkbox::Checkbox;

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
    advanced: bool,
    details: bool,
    pub(super) scroll: ScrollHandle,
    _watch_inputs: Vec<Subscription>,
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
        let defaults = Host::default();
        let advanced = !host.jump.is_empty()
            || host.timeout != defaults.timeout
            || host.keepalive != defaults.keepalive;
        let details = !host.group.is_empty()
            || !host.tags.is_empty()
            || !host.projects.is_empty()
            || !host.notes.is_empty()
            || (!host.name.is_empty() && host.name != host.address);
        let mut editor = Self {
            _watch_inputs: Vec::new(),
            advanced,
            details,
            scroll: ScrollHandle::new(),
            address: input("主机名或 IP 地址", &host.address),
            port: input("22", &host.port.to_string()),
            user: input("留空使用当前系统用户名", &host.user),
            identity: input("留空使用 OpenSSH 默认私钥", &host.identity),
            timeout: input("10", &host.timeout.to_string()),
            keepalive: input("0", &host.keepalive.to_string()),
            jump: input("可选 · [用户@]主机[:端口]", &host.jump),
            name: input("留空使用主机地址", &host.name),
            group: input("选择或输入分组名称，留空为未分组", &host.group),
            tags: input("用逗号分隔，例如 api, linux", &host.tags.join(", ")),
            notes: input("添加备注", &host.notes),
            secret: cx.new(|cx| {
                InputState::new(window, cx)
                    .masked(true)
                    .placeholder(credential_hint(host.credential.is_some()))
            }),
            remember: host.credential.is_some(),
            host,
            keys: vec![],
        };
        // A previous probe must not appear to validate a different endpoint.
        for field in [
            &editor.address,
            &editor.port,
            &editor.user,
            &editor.jump,
            &editor.identity,
            &editor.timeout,
        ] {
            editor
                ._watch_inputs
                .push(cx.subscribe(field, |this, _, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::Change) {
                        this.error = None;
                        cx.notify();
                    }
                }));
        }
        editor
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
        if !h.group.is_empty() && h.group != self.host.group {
            groups::validate_name(&h.group)?;
        }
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
        self.show_editor(self.filter.new_host(), w, cx);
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
                editor.address.update(cx, |input, cx| input.focus(w, cx));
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
                    if !host.jump.is_empty() {
                        "经跳板机连接时，请取消勾选保存凭据，连接时在终端输入"
                    } else if host.auth == Auth::Key {
                        "请先选择私钥文件，再保存口令"
                    } else {
                        "请先填写登录用户，再保存密码"
                    }
                );
                let input = e.secret.read(cx).value();
                if !input.is_empty() {
                    secret = Some(input.to_string());
                }
                ensure!(
                    secret.is_some() || host.credential.is_some(),
                    "请填写凭据，或取消勾选并在连接时输入"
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
        self.clear_search(w, cx);
        if let Some(saved) = self.hosts.iter().find(|h| h.id == id) {
            if !self.filter.matches_project(saved) {
                self.filter.project_id = None;
            }
            if !self
                .filter
                .matches_category(saved, &self.filter.category, || self.offline(saved))
            {
                self.filter.category = Category::All;
            }
        }
        self.selected = Some(id);
        if connect {
            self.connect(id, None, cx);
        }
    }

    pub(super) fn editor_view(&self, e: &Editor, cx: &mut Context<Self>) -> Div {
        let mut body = column().gap_3().flex_shrink_0();
        if self.environments().len() > 1 || e.host.env.is_wsl() {
            body = body.child(form_row(
                "运行环境",
                row()
                    .flex_wrap()
                    .children(self.environments().into_iter().enumerate().map(|(i, env)| {
                        choice(("ssh-env", i), env.label(), env == e.host.env).on_click(
                            cx.listener(move |this, _, w, cx| {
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
                            }),
                        )
                    })),
            ));
        }

        body = body
            .child(form_row(
                "主机地址",
                row()
                    .w_full()
                    .gap_3()
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .child(form_input(&e.address, false)),
                    )
                    .child(muted("端口").flex_shrink_0())
                    .child(
                        div()
                            .w(px(96.))
                            .flex_shrink_0()
                            .child(form_input(&e.port, false)),
                    ),
            ))
            .child(form_row("登录用户", form_input(&e.user, false)))
            .child(form_row("认证方式", self.auth_selector(e.host.auth, cx)));

        if e.host.auth == Auth::Key {
            body = body.child(form_row("私钥文件", self.identity_picker(e, cx)));
        }
        if e.host.auth != Auth::Agent {
            body = body.child(self.credential_row(e, cx));
        }
        let check = Button::new("test-editor")
            .small()
            .outline()
            .icon(IconName::Activity)
            .label("测试连接")
            .tooltip("检测服务响应，不验证登录")
            .on_click(cx.listener(|this, _, _, cx| this.test_editor(cx)));
        let result = self.probes.get(&e.host.id).filter(|probe| {
            e.read(cx).is_ok_and(|host| {
                host.same_login(&probe.host) && host.timeout == probe.host.timeout
            })
        });
        body = body
            .child(form_row(
                "",
                row()
                    .flex_wrap()
                    .gap_3()
                    .child(check)
                    .when_some(result, |d, probe| d.child(self.probe_label(&probe.host))),
            ))
            .child(
                disclosure("ssh-advanced", "连接参数", e.advanced).on_click(cx.listener(
                    |this, _, _, cx| {
                        if let Some(Dialog::Edit(e)) = &mut this.dialog {
                            e.advanced = !e.advanced;
                            if e.advanced && !e.details {
                                e.scroll.scroll_to_bottom();
                            }
                            cx.notify();
                        }
                    },
                )),
            );
        if e.advanced {
            body = body
                .child(form_row("跳板机", form_input(&e.jump, false)))
                .child(form_row("连接超时", duration_input(&e.timeout, "秒")))
                .child(form_row(
                    "保活间隔",
                    duration_input(&e.keepalive, "秒，设为 0 时关闭"),
                ));
        }
        body = body.child(
            disclosure("ssh-details", "主机资料", e.details).on_click(cx.listener(
                |this, _, _, cx| {
                    if let Some(Dialog::Edit(e)) = &mut this.dialog {
                        e.details = !e.details;
                        if e.details {
                            e.scroll.scroll_to_bottom();
                        }
                        cx.notify();
                    }
                },
            )),
        );
        if e.details {
            let projects = self.service.list_projects();
            body = body
                .child(form_row("显示名称", form_input(&e.name, false)))
                .child(form_row("主机分组", self.group_picker(e)))
                .child(form_row("标签", form_input(&e.tags, false)))
                .child(form_row("备注", form_input(&e.notes, false)))
                .when(!projects.is_empty(), |d| {
                    d.child(form_row(
                        "关联项目",
                        column()
                            .gap_1()
                            .child(muted("可多选，项目共享此主机").text_size(px(11.)))
                            .child(row().flex_wrap().children(
                                projects.into_iter().enumerate().map(|(i, project)| {
                                    let pid = project.id;
                                    choice(
                                        ("link", i),
                                        project.name,
                                        e.host.projects.contains(&pid),
                                    )
                                    .on_click(cx.listener(
                                        move |this, _, _, cx| {
                                            if let Some(Dialog::Edit(e)) = &mut this.dialog {
                                                if e.host.projects.contains(&pid) {
                                                    e.host.projects.retain(|id| *id != pid);
                                                } else {
                                                    e.host.projects.push(pid.clone());
                                                }
                                                cx.notify();
                                            }
                                        },
                                    ))
                                }),
                            )),
                    ))
                });
        }
        body
    }

    fn group_picker(&self, editor: &Editor) -> Div {
        let input = editor.group.clone();
        let groups = self.groups.clone();
        row()
            .child(div().flex_1().min_w_0().child(form_input(&input, false)))
            .child(
                tool("pick-group", IconName::ChevronDown, "选择主机分组").dropdown_menu(
                    move |mut menu, _, cx| {
                        let current = input.read(cx).value();
                        for name in std::iter::once(String::new()).chain(groups.iter().cloned()) {
                            let input = input.clone();
                            menu = menu.item(
                                PopupMenuItem::new(filters::group_label(&name).to_owned())
                                    .checked(current.trim() == name)
                                    .on_click(move |_, w, cx| {
                                        input.update(cx, |state, cx| {
                                            state.set_value(name.clone(), w, cx)
                                        });
                                    }),
                            );
                        }
                        menu.min_w(px(180.)).max_h(px(280.)).scrollable(true)
                    },
                ),
            )
    }

    fn auth_selector(&self, selected: Auth, cx: &mut Context<Self>) -> AnyElement {
        let view = cx.entity().downgrade();
        let (name, description) = auth_text(selected);
        Button::new("ssh-auth-type")
            .ghost()
            .small()
            .w_full()
            .h(px(34.))
            .px_2p5()
            .rounded_md()
            .border_1()
            .border_color(c(BORDER_STRONG))
            .bg(c(BG_INPUT))
            .accessibility_label(format!("认证方式，{name}，{description}"))
            .child(
                row()
                    .w_full()
                    .gap_3()
                    .child(title(name).flex_shrink_0())
                    .child(muted(description).truncate().min_w_0().flex_1())
                    .child(icon(IconName::ChevronDown, 14.).text_color(c(TEXT_SECONDARY))),
            )
            .dropdown_menu(move |mut menu, w, _| {
                for method in [Auth::Password, Auth::Key, Auth::Agent] {
                    let view = view.clone();
                    let (name, description) = auth_text(method);
                    menu = menu.item(
                        PopupMenuItem::element(move |_, _| {
                            row()
                                .w_full()
                                .gap_3()
                                .child(div().w(px(80.)).flex_shrink_0().child(name))
                                .child(muted(description).min_w_0().flex_1().truncate())
                        })
                        .accessibility_label(format!("{name}，{description}"))
                        .checked(selected == method)
                        .on_click(move |_, w, cx| {
                            let _ = view.update(cx, |this, cx| {
                                if let Some(Dialog::Edit(e)) = &mut this.dialog
                                    && e.host.auth != method
                                {
                                    e.host.auth = method;
                                    // Never reuse a password as a private key passphrase.
                                    e.remember = this.hosts.iter().any(|h| {
                                        h.id == e.host.id
                                            && h.env == e.host.env
                                            && h.auth == method
                                            && h.credential.is_some()
                                    });
                                    e.secret.update(cx, |st, cx| {
                                        st.set_value("", w, cx);
                                        st.set_placeholder(credential_hint(e.remember), w, cx);
                                    });
                                    this.error = None;
                                    cx.notify();
                                }
                            });
                        }),
                    );
                }
                let width = (f32::from(w.viewport_size().width) - RAIL_WIDTH - 40.)
                    .min(ModalSize::Md.width_px());
                let menu_width = px(width - 42. - LABEL_WIDTH - 12.);
                menu.min_w(menu_width).max_w(menu_width)
            })
            .into_any_element()
    }

    fn credential_row(&self, e: &Editor, cx: &mut Context<Self>) -> Div {
        let key = e.host.auth == Auth::Key;
        let label = if key { "私钥口令" } else { "登录密码" };
        let save = if key { "保存口令" } else { "保存密码" };
        if e.host.env.is_wsl() {
            return form_row(label, muted("连接时在 WSL 终端输入"));
        }
        let remember = Checkbox::new("remember-ssh")
            .small()
            .label(save)
            .tooltip("勾选后在这里填写，凭据仅保存到本机系统凭据管理器")
            .checked(e.remember)
            .on_change(cx.listener(|this, checked: &bool, w, cx| {
                if let Some(Dialog::Edit(e)) = &mut this.dialog {
                    e.remember = *checked;
                    if !e.remember {
                        e.secret.update(cx, |st, cx| st.set_value("", w, cx));
                    } else {
                        cx.on_next_frame(w, |this, w, cx| {
                            if let Some(Dialog::Edit(e)) = &this.dialog
                                && e.remember
                            {
                                e.secret.update(cx, |st, cx| st.focus(w, cx));
                            }
                        });
                    }
                    this.error = None;
                    cx.notify();
                }
            }));
        let input = if e.remember {
            form_input(&e.secret, false).into_any_element()
        } else {
            let hint = if e.host.credential.is_some() {
                "保存后清除原凭据，连接时输入"
            } else if key {
                "私钥已加密时，在终端输入口令"
            } else {
                "连接时在终端输入密码"
            };
            muted(hint)
                .id("credential-on-connect")
                .tooltip(tip("默认在终端中输入。勾选右侧选项后可在这里填写并保存。"))
                .w_full()
                .flex()
                .items_center()
                .h(px(34.))
                .rounded_md()
                .px_3()
                .border_1()
                .border_color(c(BORDER_SUBTLE))
                .bg(c(BG_CHROME))
                .into_any_element()
        };
        form_row(
            label,
            row()
                .w_full()
                .gap_3()
                .child(div().min_w_0().flex_1().child(input))
                .child(remember),
        )
    }

    fn identity_picker(&self, e: &Editor, cx: &mut Context<Self>) -> Div {
        let keys = e.keys.clone();
        let input = e.identity.clone();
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
                Button::new("pick-identity")
                    .small()
                    .outline()
                    .h(px(34.))
                    .icon(IconName::FolderOpen)
                    .label("选择文件")
                    .on_click(cx.listener(|this, _, w, cx| this.pick_key(w, cx))),
            )
    }
}

const LABEL_WIDTH: f32 = 86.;

fn form_row(label: &'static str, control: impl IntoElement) -> Div {
    row()
        .w_full()
        .gap_3()
        .child(div().w(px(LABEL_WIDTH)).flex_shrink_0().child(label))
        .child(div().min_w_0().flex_1().child(control))
}

fn disclosure(id: &'static str, label: &'static str, open: bool) -> Button {
    Button::new(id)
        .ghost()
        .small()
        .w_full()
        .px_0()
        .h(px(26.))
        .accessibility_label(format!("{}{}", if open { "收起" } else { "展开" }, label))
        .child(
            row()
                .w_full()
                .child(icon(
                    if open {
                        IconName::ChevronDown
                    } else {
                        IconName::ChevronRight
                    },
                    14.,
                ))
                .child(title(label))
                .child(div().ml_1().flex_1().h(px(1.)).bg(c(BORDER_STRONG))),
        )
}

fn duration_input(input: &Entity<InputState>, unit: &'static str) -> Div {
    row()
        .gap_3()
        .child(div().w(px(90.)).child(form_input(input, false)))
        .child(muted(unit))
}

fn credential_hint(saved: bool) -> &'static str {
    if saved {
        "已保存，留空保留原凭据"
    } else {
        "仅保存到本机系统凭据管理器"
    }
}

fn auth_text(method: Auth) -> (&'static str, &'static str) {
    match method {
        Auth::Password => ("密码", "使用远程账号的登录密码"),
        Auth::Key => ("私钥文件", "选择 .pem 或 id_ed25519 等私钥文件"),
        Auth::Agent => ("SSH Agent", "使用已通过 ssh-add 等工具加载的密钥"),
    }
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
        .border_color(c(if selected { TEXT_MUTED } else { BORDER_STRONG }))
        .bg(c(if selected { BG_ACTIVE } else { BG_INPUT }))
        .flex()
        .items_center()
        .gap_1()
        .when(selected, |d| d.child(icon(IconName::Check, 12.)))
        .hover(|s| s.bg(c(BG_HOVER)))
        .child(text.into())
}
