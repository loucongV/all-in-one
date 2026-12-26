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
        self.show_editor(self.category.new_host(), w, cx);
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

    fn show_editor(&mut self, mut host: Host, w: &mut Window, cx: &mut Context<Self>) {
        self.error = None;
        host.env = ExecutionEnv::Local;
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
            if !self.category.matches(saved) {
                self.category = Category::All;
            }
        }
        self.selected = Some(id);
        if connect {
            self.connect(id, temporary, cx);
        } else {
            self.maybe_auto_fetch_metrics(id, cx);
            self.sync_metrics_poll_for_selection(cx);
        }
    }

    pub(super) fn editor_probe_bar(&self, e: &Editor, cx: &mut Context<Self>) -> Div {
        let check = compact_button("test-editor")
            .h(px(30.))
            .icon(IconName::Activity)
            .label("测试连接")
            .tooltip("检测服务响应，不验证登录")
            .on_click(cx.listener(|this, _, _, cx| this.test_editor(cx)));
        let result = self
            .probes
            .get(&e.host.id)
            .filter(|probe| e.read(cx).is_ok_and(|host| host.same_login(&probe.host)));
        row()
            .min_w_0()
            .gap_2p5()
            .child(check)
            .when_some(result, |d, probe| {
                d.child(
                    self.probe_label(&probe.host)
                        .min_w_0()
                        .flex_1()
                        .truncate()
                        .text_size(crate::theme::text_caption()),
                )
            })
    }

    pub(super) fn editor_view(&self, e: &Editor, height: f32, cx: &mut Context<Self>) -> Div {
        let gap_tight = height < 700.;
        let mut connection_section = column()
            .gap_3()
            .when(gap_tight, |d| d.gap_2())
            .flex_shrink_0()
            .child(form_row("显示名称", form_input(&e.name, false)))
            .child(form_row(
                "主机地址",
                row()
                    .w_full()
                    .gap_2p5()
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .child(form_input(&e.address, false)),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(crate::theme::text_caption())
                            .text_color(c(TEXT_SECONDARY))
                            .child("端口"),
                    )
                    .child(
                        div()
                            .w(px(84.))
                            .flex_shrink_0()
                            .child(form_input(&e.port, false)),
                    ),
            ))
            .child(form_row("登录用户", form_input(&e.user, false)))
            .child(form_row("认证方式", self.auth_selector(e.host.auth, cx)));

        if e.host.auth == Auth::Key {
            connection_section =
                connection_section.child(form_row("私钥文件", self.identity_picker(e, cx)));
        }
        if e.host.auth != Auth::Agent {
            connection_section = connection_section.child(self.credential_row(e, cx));
        }

        let profile_section = column()
            .gap_3()
            .when(gap_tight, |d| d.gap_2())
            .flex_shrink_0()
            .child(
                row()
                    .gap_2p5()
                    .pt_1()
                    .child(
                        div()
                            .text_size(crate::theme::text_micro())
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(c(TEXT_MUTED))
                            .child("更多资料"),
                    )
                    .child(div().flex_1().h(px(1.)).bg(c(BORDER_SUBTLE))),
            )
            .child(form_row("主机分组", self.group_picker(e, cx)))
            .child(form_row("标签", self.tag_editor(e, cx)))
            .child(form_row("备注", form_input(&e.notes, false)));

        column()
            .gap_3()
            .when(gap_tight, |d| d.gap_2())
            .flex_shrink_0()
            .child(connection_section)
            .child(profile_section)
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
        let names: Vec<String> = std::iter::once(String::new())
            .chain(self.groups.iter().cloned())
            .collect();
        let view = cx.entity().downgrade();
        let label = filters::group_label(&selected).to_owned();
        Popover::new("host-pick-group-popover")
            .anchor(Anchor::TopLeft)
            .appearance(false)
            .trigger(selector(
                "pick-group",
                format!("主机分组，{label}"),
                div().min_w_0().flex_1().truncate().child(label),
            ))
            .content(move |_, w, cx| {
                let pop = cx.entity();
                let width = menu_width(w);
                let new_view = view.clone();
                let new_pop = pop.clone();
                crate::ui::menu_panel()
                    .w(width)
                    .child(
                        div()
                            .id("host-group-picker-scroll")
                            .max_h(px(220.))
                            .overflow_y_scroll()
                            .child(
                                div()
                                    .w_full()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.))
                                    .children(names.iter().enumerate().map(|(i, name)| {
                                        let is_sel = *name == selected;
                                        let item_name = name.clone();
                                        let view = view.clone();
                                        let pop = pop.clone();
                                        crate::ui::menu_item_row(("pick-group-item", i), is_sel)
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .truncate()
                                                    .child(
                                                        filters::group_label(&item_name).to_owned(),
                                                    ),
                                            )
                                            .when(is_sel, |d| {
                                                d.child(
                                                    icon(IconName::Check, 13.)
                                                        .text_color(c(ACCENT_BLUE)),
                                                )
                                            })
                                            .on_click(move |_, w, cx| {
                                                pop.update(cx, |st, cx| st.dismiss(w, cx));
                                                let _ = view.update(cx, |this, cx| {
                                                    if let Some(Dialog::Edit(editor)) =
                                                        &mut this.dialog
                                                    {
                                                        editor.host.group = item_name.clone();
                                                        cx.notify();
                                                    }
                                                });
                                            })
                                    })),
                            ),
                    )
                    .child(crate::ui::menu_divider())
                    .child(
                        crate::ui::menu_item_row("pick-group-new", false)
                            .child(crate::ui::menu_label(
                                IconName::Plus,
                                ACCENT_BLUE,
                                "新建分组",
                            ))
                            .on_click(move |_, w, cx| {
                                new_pop.update(cx, |st, cx| st.dismiss(w, cx));
                                let _ = new_view.update(cx, |this, cx| {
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
        let known: Vec<String> = self
            .hosts
            .iter()
            .flat_map(|h| h.tags.iter())
            .filter(|t| !editor.host.tags.contains(t))
            .cloned()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        crate::ui::render_tag_editor(
            "remove-host-tag",
            "choose-tag",
            &editor.host.tags,
            known,
            &editor.tag_input,
            |this, tag, cx| {
                if let Some(Dialog::Edit(editor)) = &mut this.dialog {
                    editor.host.tags.retain(|name| name != &tag);
                    cx.notify();
                }
            },
            |this, tag, cx| {
                if let Some(Dialog::Edit(editor)) = &mut this.dialog
                    && !editor.host.tags.contains(&tag)
                {
                    editor.host.tags.push(tag);
                    cx.notify();
                }
            },
            cx,
        )
    }

    fn auth_selector(&self, selected: Auth, cx: &mut Context<Self>) -> AnyElement {
        let view = cx.entity().downgrade();
        let (name, description) = auth_text(selected);
        Popover::new("ssh-auth-type-popover")
            .anchor(Anchor::TopLeft)
            .appearance(false)
            .trigger(selector(
                "ssh-auth-type",
                format!("认证方式，{name}，{description}"),
                row()
                    .flex_1()
                    .min_w_0()
                    .gap_2p5()
                    .child(title(name).flex_shrink_0())
                    .child(muted(description).truncate().min_w_0().flex_1()),
            ))
            .content(move |_, w, cx| {
                let pop = cx.entity();
                let width = menu_width(w);
                crate::ui::menu_panel().w(width).children(
                    [Auth::Password, Auth::Key, Auth::Agent]
                        .into_iter()
                        .enumerate()
                        .map(|(i, method)| {
                            let is_sel = selected == method;
                            let view = view.clone();
                            let pop = pop.clone();
                            let (name, description) = auth_text(method);
                            crate::ui::menu_item_row(("ssh-auth-opt", i), is_sel)
                                .child(
                                    row()
                                        .flex_1()
                                        .min_w_0()
                                        .gap_2p5()
                                        .child(
                                            div()
                                                .w(px(68.))
                                                .flex_shrink_0()
                                                .font_weight(FontWeight::MEDIUM)
                                                .child(name),
                                        )
                                        .child(
                                            muted(description)
                                                .min_w_0()
                                                .flex_1()
                                                .text_size(crate::theme::text_caption())
                                                .truncate(),
                                        ),
                                )
                                .when(is_sel, |d| {
                                    d.child(icon(IconName::Check, 13.).text_color(c(ACCENT_BLUE)))
                                })
                                .on_click(move |_, w, cx| {
                                    pop.update(cx, |st, cx| st.dismiss(w, cx));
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
                                                st.set_placeholder(
                                                    credential_hint(method, saved),
                                                    w,
                                                    cx,
                                                );
                                            });
                                            this.error = None;
                                            cx.notify();
                                        }
                                    });
                                })
                        }),
                )
            })
            .into_any_element()
    }

    fn credential_row(&self, e: &Editor, cx: &mut Context<Self>) -> Div {
        let key = e.host.auth == Auth::Key;
        let label = if key { "私钥口令" } else { "登录密码" };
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
                    Popover::new("identity-discovered-popover")
                        .anchor(Anchor::TopRight)
                        .appearance(false)
                        .trigger(
                            compact_button("identity-discovered")
                                .h(px(34.))
                                .w(px(32.))
                                .px_0()
                                .icon(IconName::ChevronDown)
                                .tooltip("已探测的私钥"),
                        )
                        .content(move |_, _, cx| {
                            let pop = cx.entity();
                            crate::ui::menu_panel().min_w(px(260.)).children(
                                keys.iter().enumerate().map(|(i, key)| {
                                    let input = input.clone();
                                    let path = key.clone();
                                    let pop = pop.clone();
                                    crate::ui::menu_item_row(("identity-key-opt", i), false)
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .font_family("JetBrains Mono")
                                                .text_size(crate::theme::text_caption())
                                                .truncate()
                                                .child(key.clone()),
                                        )
                                        .on_click(move |_, w, cx| {
                                            pop.update(cx, |st, cx| st.dismiss(w, cx));
                                            input.update(cx, |state, cx| {
                                                state.set_value(path.clone(), w, cx)
                                            });
                                        })
                                }),
                            )
                        }),
                )
            })
            .child(
                compact_button("pick-identity")
                    .h(px(34.))
                    .icon(IconName::FolderOpen)
                    .label("选择文件")
                    .on_click(cx.listener(|this, _, w, cx| this.pick_key(w, cx))),
            )
    }
}

const LABEL_WIDTH: f32 = 72.;

fn append_tags(tags: &mut Vec<String>, value: &str) {
    crate::ui::append_unique_tags(tags, value);
}

fn selector(id: &'static str, label: String, value: impl IntoElement) -> Button {
    crate::ui::select_trigger_button(id)
        .px_2p5()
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
    let modal = (f32::from(window.viewport_size().width) - 40.).min(ModalSize::Md.width_px());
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
                .text_size(crate::theme::text_caption())
                .text_color(c(TEXT_SECONDARY))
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
