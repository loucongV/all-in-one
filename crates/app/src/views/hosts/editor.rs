use super::*;
use crate::views::modals::form_input_frame;
use anyhow::{Context as _, Result, ensure};
use gpui_component::{checkbox::Checkbox, input::Input};

enum CredentialAction {
    None,
    Remember(String),
    Once(Arc<ssh::OneTimeCredential>),
}

fn credential_action(
    host: &Host,
    secret: &str,
    remember_passphrase: bool,
    connect: bool,
    runtime: &tokio::runtime::Handle,
) -> Result<CredentialAction> {
    if host.auth == Auth::Key && remember_passphrase {
        ensure!(host.can_remember(), "请先选择私钥文件，再保存口令");
        ensure!(
            !secret.is_empty() || host.credential.is_some(),
            "请填写私钥口令，或取消勾选「保存口令」"
        );
    }
    if secret.is_empty() {
        return Ok(CredentialAction::None);
    }
    match host.auth {
        Auth::Password => Ok(CredentialAction::Remember(secret.to_owned())),
        Auth::Key if remember_passphrase => Ok(CredentialAction::Remember(secret.to_owned())),
        Auth::Key if connect => Ok(CredentialAction::Once(Arc::new(
            ssh::OneTimeCredential::start(host, secret, runtime)?,
        ))),
        Auth::Key => Ok(CredentialAction::None),
        Auth::Agent => anyhow::bail!("SSH Agent 无需填写凭据"),
    }
}

pub(super) struct Editor {
    pub host: Host,
    name: Entity<InputState>,
    address: Entity<InputState>,
    port: Entity<InputState>,
    user: Entity<InputState>,
    identity: Entity<InputState>,
    secret: Entity<InputState>,
    new_group: Option<Entity<InputState>>,
    tag_input: Entity<InputState>,
    notes: Entity<InputState>,
    keys: Vec<String>,
    remember_passphrase: bool,
    forget_password: bool,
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
        let mut editor = Self {
            _watch_inputs: Vec::new(),
            new_group: None,
            address: input("主机名或 IP 地址", &host.address),
            port: input("22", &host.port.to_string()),
            user: input("留空使用当前系统用户名", &host.user),
            identity: input("留空使用 OpenSSH 默认私钥", &host.identity),
            name: input("留空使用主机地址", &host.name),
            tag_input: input("输入标签后按回车", ""),
            notes: input("添加备注", &host.notes),
            secret: cx.new(|cx| {
                InputState::new(window, cx)
                    .masked(true)
                    .placeholder(credential_hint(host.auth, host.credential.is_some()))
            }),
            forget_password: false,
            remember_passphrase: host.auth == Auth::Key && host.credential.is_some(),
            host,
            keys: vec![],
        };
        // A previous probe must not appear to validate a different endpoint.
        for field in [
            &editor.address,
            &editor.port,
            &editor.user,
            &editor.identity,
            &editor.secret,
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
        editor._watch_inputs.push(cx.subscribe_in(
            &editor.tag_input,
            window,
            |this, _, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.add_tags(window, cx);
                }
            },
        ));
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
        if let Some(group) = &self.new_group {
            h.group = value(group);
            groups::validate_name(&h.group)?;
        }
        append_tags(&mut h.tags, &value(&self.tag_input));
        h.identity = if h.auth == Auth::Key {
            value(&self.identity)
        } else {
            String::new()
        };
        h.notes = value(&self.notes);
        h.credential = None;
        h.validate()?;
        Ok(h)
    }
}

impl HostsView {
    pub(super) fn new_host(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.show_editor(self.category.new_host(), false, w, cx);
    }

    pub(super) fn edit(
        &mut self,
        id: Uuid,
        duplicate: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(h) = self.hosts.iter().find(|h| h.id == id) {
            self.show_editor(
                if duplicate { h.duplicate() } else { h.clone() },
                false,
                w,
                cx,
            );
        }
    }

    pub(super) fn edit_tags(&mut self, id: Uuid, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(host) = self.hosts.iter().find(|h| h.id == id) {
            self.show_editor(host.clone(), true, w, cx);
        }
    }

    fn show_editor(
        &mut self,
        host: Host,
        focus_tags: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.error = None;
        let editor = Editor::new(host, w, cx);
        self.dialog = Some(Dialog::Edit(Box::new(editor)));
        cx.on_next_frame(w, move |this, w, cx| {
            if let Some(Dialog::Edit(editor)) = &this.dialog {
                let field = if focus_tags {
                    &editor.tag_input
                } else {
                    &editor.address
                };
                field.update(cx, |input, cx| input.focus(w, cx));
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
            let original = self
                .hosts
                .iter()
                .find(|h| h.id == host.id && h.same_login(&host));
            host.last_connected = original.and_then(|h| h.last_connected);
            if (host.auth == Auth::Password && !e.forget_password)
                || (host.auth == Auth::Key && e.remember_passphrase)
            {
                host.credential = original.and_then(|h| h.credential);
            }
            let action = credential_action(
                &host,
                &e.secret.read(cx).value(),
                e.remember_passphrase,
                connect,
                self.service.runtime(),
            )?;
            Ok((host, action))
        })();
        match result {
            Err(err) => self.error = Some(err.to_string()),
            Ok((host, CredentialAction::None)) => self.finish_save(host, connect, None, w, cx),
            Ok((host, CredentialAction::Once(credential))) => {
                self.finish_save(host, connect, Some(credential), w, cx)
            }
            Ok((mut host, CredentialAction::Remember(secret))) => {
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
                                this.finish_save(host, connect, None, w, cx);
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
        temporary: Option<Arc<ssh::OneTimeCredential>>,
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
            if new != old {
                cx.emit(CredentialsChanged(saved.clone()));
            }
            self.group_expansion.reveal(&saved.group);
            if !self.category.matches(saved, || self.offline(saved)) {
                self.category = Category::All;
            }
        }
        self.selected = Some(id);
        if connect {
            self.connect_with_credential(id, None, temporary, cx);
        }
    }

    pub(super) fn editor_view(&self, e: &Editor, height: f32, cx: &mut Context<Self>) -> Div {
        let mut body = column()
            .gap_3()
            .when(height < 700., |d| d.gap_2())
            .flex_shrink_0();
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
                                    e.remember_passphrase = false;
                                    e.forget_password = false;
                                    e.secret.update(cx, |st, cx| {
                                        st.set_value("", w, cx);
                                        st.set_placeholder(
                                            credential_hint(e.host.auth, false),
                                            w,
                                            cx,
                                        );
                                    });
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
        let result = self
            .probes
            .get(&e.host.id)
            .filter(|probe| e.read(cx).is_ok_and(|host| host.same_login(&probe.host)));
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
                row()
                    .gap_3()
                    .pt_1()
                    .child(title("主机资料"))
                    .child(div().flex_1().h(px(1.)).bg(c(BORDER_STRONG))),
            )
            .child(form_row("显示名称", form_input(&e.name, false)))
            .child(form_row("主机分组", self.group_picker(e, cx)))
            .child(form_row("标签", self.tag_editor(e, cx)))
            .child(form_row("备注", form_input(&e.notes, false)));
        body
    }

    fn group_picker(&self, editor: &Editor, cx: &mut Context<Self>) -> AnyElement {
        if let Some(input) = &editor.new_group {
            return row()
                .child(div().flex_1().min_w_0().child(form_input(input, false)))
                .child(
                    tool("cancel-new-group", IconName::X, "返回分组列表").on_click(cx.listener(
                        |this, _, _, cx| {
                            if let Some(Dialog::Edit(editor)) = &mut this.dialog {
                                editor.new_group = None;
                                this.error = None;
                                cx.notify();
                            }
                        },
                    )),
                )
                .into_any_element();
        }
        let selected = editor.host.group.clone();
        let names = self.groups.clone();
        let view = cx.entity().downgrade();
        let label = filters::group_label(&selected).to_owned();
        selector(
            "pick-group",
            format!("主机分组，{label}"),
            div().min_w_0().flex_1().truncate().child(label),
        )
        .dropdown_menu(move |mut menu, w, _| {
            for name in std::iter::once(String::new()).chain(names.iter().cloned()) {
                let view = view.clone();
                menu = menu.item(
                    PopupMenuItem::new(filters::group_label(&name).to_owned())
                        .checked(name == selected)
                        .on_click(move |_, _, cx| {
                            let _ = view.update(cx, |this, cx| {
                                if let Some(Dialog::Edit(editor)) = &mut this.dialog {
                                    editor.host.group = name.clone();
                                    cx.notify();
                                }
                            });
                        }),
                );
            }
            let view = view.clone();
            let width = menu_width(w);
            menu.separator()
                .item(
                    PopupMenuItem::new("新建分组…")
                        .icon(IconName::Plus)
                        .on_click(move |_, w, cx| {
                            let _ = view.update(cx, |this, cx| {
                                if let Some(Dialog::Edit(editor)) = &mut this.dialog {
                                    let input = cx.new(|cx| {
                                        InputState::new(w, cx)
                                            .placeholder("输入分组名称，随主机一同保存")
                                    });
                                    editor.new_group = Some(input.clone());
                                    cx.on_next_frame(w, move |_, w, cx| {
                                        input.update(cx, |state, cx| state.focus(w, cx));
                                    });
                                    cx.notify();
                                }
                            });
                        }),
                )
                .min_w(width)
                .max_w(width)
                .max_h(px(260.))
                .scrollable(true)
        })
        .into_any_element()
    }

    fn add_tags(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(Dialog::Edit(editor)) = &mut self.dialog {
            let value = editor.tag_input.read(cx).value();
            append_tags(&mut editor.host.tags, &value);
            editor.tag_input.update(cx, |input, cx| {
                input.set_value("", window, cx);
                input.focus(window, cx);
            });
            cx.notify();
        }
    }

    fn tag_editor(&self, editor: &Editor, cx: &mut Context<Self>) -> Div {
        let known = self
            .hosts
            .iter()
            .flat_map(|h| h.tags.iter())
            .filter(|t| !editor.host.tags.contains(t))
            .cloned()
            .collect::<BTreeSet<_>>();
        let view = cx.entity().downgrade();
        let input = editor.tag_input.clone();
        let tags = row()
            .flex_1()
            .min_w_0()
            .flex_wrap()
            .gap_1p5()
            .children(editor.host.tags.iter().enumerate().map(|(i, tag)| {
                let tag = tag.clone();
                Button::new(("remove-host-tag", i))
                    .xsmall()
                    .ghost()
                    .bg(c(BG_ACTIVE))
                    .tooltip(format!("移除标签「{tag}」"))
                    .accessibility_label(format!("移除标签「{tag}」"))
                    .child(
                        row()
                            .gap_1()
                            .child(div().max_w(px(190.)).truncate().child(tag.clone()))
                            .child(icon(IconName::X, 12.)),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(Dialog::Edit(editor)) = &mut this.dialog {
                            editor.host.tags.retain(|name| name != &tag);
                            cx.notify();
                        }
                    }))
            }))
            .child(
                div()
                    .min_w(px(118.))
                    .flex_1()
                    .child(Input::new(&editor.tag_input).small().appearance(false)),
            );
        form_input_frame(false)
            .min_h(px(34.))
            .py_1()
            .gap_1()
            .when(!editor.host.tags.is_empty(), |d| d.pl_1p5())
            .cursor_text()
            .on_mouse_down(MouseButton::Left, move |_, w, cx| {
                input.update(cx, |state, cx| state.focus(w, cx));
            })
            .child(tags)
            .when(!known.is_empty(), |d| {
                d.pr_1().child(
                    tool("choose-tag", IconName::ChevronDown, "选择已有标签")
                        .xsmall()
                        .dropdown_menu(move |mut menu, _, _| {
                            for tag in &known {
                                let view = view.clone();
                                let tag = tag.clone();
                                menu = menu.item(PopupMenuItem::new(tag.clone()).on_click(
                                    move |_, _, cx| {
                                        let _ = view.update(cx, |this, cx| {
                                            if let Some(Dialog::Edit(editor)) = &mut this.dialog
                                                && !editor.host.tags.contains(&tag)
                                            {
                                                editor.host.tags.push(tag.clone());
                                                cx.notify();
                                            }
                                        });
                                    },
                                ));
                            }
                            menu.min_w(px(160.)).max_h(px(230.)).scrollable(true)
                        }),
                )
            })
    }

    fn auth_selector(&self, selected: Auth, cx: &mut Context<Self>) -> AnyElement {
        let view = cx.entity().downgrade();
        let (name, description) = auth_text(selected);
        selector(
            "ssh-auth-type",
            format!("认证方式，{name}，{description}"),
            row()
                .flex_1()
                .min_w_0()
                .gap_3()
                .child(title(name).flex_shrink_0())
                .child(muted(description).truncate().min_w_0().flex_1()),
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
                                let saved = this.hosts.iter().any(|h| {
                                    h.id == e.host.id
                                        && h.env == e.host.env
                                        && h.auth == method
                                        && h.credential.is_some()
                                });
                                e.remember_passphrase = method == Auth::Key && saved;
                                e.forget_password = false;
                                e.secret.update(cx, |st, cx| {
                                    st.set_value("", w, cx);
                                    st.set_placeholder(credential_hint(method, saved), w, cx);
                                });
                                this.error = None;
                                cx.notify();
                            }
                        });
                    }),
                );
            }
            let menu_width = menu_width(w);
            menu.min_w(menu_width).max_w(menu_width)
        })
        .into_any_element()
    }

    fn credential_row(&self, e: &Editor, cx: &mut Context<Self>) -> Div {
        let key = e.host.auth == Auth::Key;
        let label = if key { "私钥口令" } else { "登录密码" };
        if e.host.env.is_wsl() {
            return form_row(label, muted("连接时在 WSL 终端输入"));
        }
        if !key {
            let saved = self.hosts.iter().any(|h| {
                h.id == e.host.id
                    && h.env == e.host.env
                    && h.auth == Auth::Password
                    && h.credential.is_some()
            });
            if !saved {
                return form_row(label, form_input(&e.secret, false));
            }
            let (symbol, hint) = if e.forget_password {
                (IconName::RefreshCw, "撤销移除密码")
            } else {
                (IconName::X, "保存时移除原密码")
            };
            return form_row(
                label,
                form_input_frame(false)
                    .h(px(34.))
                    .pr_1()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Input::new(&e.secret).small().appearance(false)),
                    )
                    .child(
                        tool("forget-password", symbol, hint)
                            .xsmall()
                            .on_click(cx.listener(|this, _, window, cx| {
                                if let Some(Dialog::Edit(e)) = &mut this.dialog {
                                    e.forget_password = !e.forget_password;
                                    e.secret.update(cx, |input, cx| {
                                        input.set_placeholder(
                                            if e.forget_password {
                                                "保存时移除原密码，输入新密码可替换"
                                            } else {
                                                credential_hint(Auth::Password, true)
                                            },
                                            window,
                                            cx,
                                        );
                                    });
                                    cx.notify();
                                }
                            })),
                    ),
            );
        }
        let remember = Checkbox::new("remember-ssh-key")
            .small()
            .label("保存口令")
            .tooltip("勾选后存入本机系统凭据管理器。未勾选时仅用于本次「保存并连接」。")
            .checked(e.remember_passphrase)
            .on_change(cx.listener(|this, checked: &bool, w, cx| {
                if let Some(Dialog::Edit(e)) = &mut this.dialog {
                    e.remember_passphrase = *checked;
                    let saved = this.hosts.iter().any(|h| {
                        h.id == e.host.id
                            && h.credential.is_some()
                            && h.env == e.host.env
                            && h.auth == e.host.auth
                    });
                    e.secret.update(cx, |st, cx| {
                        st.set_placeholder(
                            if saved && !*checked {
                                "保存后清除已记住的凭据"
                            } else {
                                credential_hint(Auth::Key, saved)
                            },
                            w,
                            cx,
                        )
                    });
                    this.error = None;
                    cx.notify();
                }
            }));
        form_row(
            label,
            row()
                .w_full()
                .gap_3()
                .child(div().min_w_0().flex_1().child(form_input(&e.secret, false)))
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

fn append_tags(tags: &mut Vec<String>, value: &str) {
    for tag in value
        .split([',', '，'])
        .map(|tag| tag.trim().trim_start_matches('#').trim_start())
        .filter(|t| !t.is_empty())
    {
        if !tags.iter().any(|existing| existing == tag) {
            tags.push(tag.to_owned());
        }
    }
}

fn selector(id: &'static str, label: String, value: impl IntoElement) -> Button {
    Button::new(id)
        .ghost()
        .small()
        .w_full()
        .h(px(34.))
        .px_2p5()
        .rounded_md()
        .border_1()
        .border_color(c(BORDER_STRONG))
        .bg(c(BG_INPUT))
        .accessibility_label(label)
        .child(
            row()
                .w_full()
                .gap_3()
                .child(value)
                .child(icon(IconName::ChevronDown, 14.).text_color(c(TEXT_SECONDARY))),
        )
}

fn menu_width(window: &Window) -> Pixels {
    let modal =
        (f32::from(window.viewport_size().width) - RAIL_WIDTH - 40.).min(ModalSize::Md.width_px());
    px(modal - 42. - LABEL_WIDTH - 12.)
}

fn form_row(label: &'static str, control: impl IntoElement) -> Div {
    row()
        .w_full()
        .gap_3()
        .when(!label.is_empty(), |d| d.items_start())
        .child(
            div()
                .w(px(LABEL_WIDTH))
                .flex_shrink_0()
                .when(!label.is_empty(), |d| d.h(px(34.)).flex().items_center())
                .child(label),
        )
        .child(div().min_w_0().flex_1().child(control))
}

fn credential_hint(auth: Auth, saved: bool) -> &'static str {
    match (auth, saved) {
        (Auth::Password, true) => "已保存，留空保留，输入新密码可替换",
        (Auth::Password, false) => "输入后随主机保存，留空时在终端输入",
        (_, true) => "已保存，留空保留原凭据",
        (_, false) => "可选，留空时在终端输入",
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

#[cfg(test)]
mod tests {
    use super::{Auth, CredentialAction, Host, append_tags, credential_action};

    #[tokio::test]
    async fn password_is_remembered_for_both_save_actions_and_blank_never_overwrites_it() {
        let runtime = tokio::runtime::Handle::current();
        let host = Host {
            auth: Auth::Password,
            ..Host::default()
        };
        for connect in [false, true] {
            assert!(matches!(
                credential_action(&host, "test", false, connect, &runtime).unwrap(),
                CredentialAction::Remember(_)
            ));
            assert!(matches!(
                credential_action(&host, "", false, connect, &runtime).unwrap(),
                CredentialAction::None
            ));
        }
    }

    #[test]
    fn adding_tags_keeps_order_and_ignores_empty_or_duplicate_names() {
        let mut tags = vec!["API".to_owned()];
        append_tags(&mut tags, "  #API, 生产，,  # 华东, 生产, # ,C# ");
        append_tags(&mut tags, "华东，缓存");
        assert_eq!(tags, ["API", "生产", "华东", "C#", "缓存"]);
    }
}
