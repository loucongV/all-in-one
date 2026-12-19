use super::*;
use groups::GroupDialog;

impl HostsView {
    pub(super) fn import_button(&self, compact: bool, cx: &mut Context<Self>) -> AnyElement {
        let button = Button::new("import-ssh")
            .small()
            .ghost()
            .icon(IconName::Download)
            .tooltip("从 ~/.ssh/config 导入")
            .when(!compact, |b| b.label("导入"));
        if self.distros.is_empty() {
            return button
                .on_click(cx.listener(|this, _, _, cx| this.read_config(ExecutionEnv::Local, cx)))
                .into_any_element();
        }
        let environments = self.environments();
        let view = cx.entity().downgrade();
        button
            .dropdown_menu(move |mut menu, _, _| {
                for env in &environments {
                    let view = view.clone();
                    let env = env.clone();
                    menu = menu.item(PopupMenuItem::new(env.label()).on_click(move |_, _, cx| {
                        let _ = view.update(cx, |view, cx| view.read_config(env.clone(), cx));
                    }));
                }
                menu
            })
            .into_any_element()
    }

    fn read_config(&mut self, env: ExecutionEnv, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.error = None;
        self.dialog = Some(Dialog::Choose(
            Source::Config(Import {
                hosts: vec![],
                skipped: 0,
            }),
            HashSet::new(),
        ));
        let job = self.service.runtime().spawn(async move {
            tokio::time::timeout(Duration::from_secs(10), Import::read(&env)).await
        });
        cx.spawn(async move |view, cx| {
            let result = job.await;
            let _ = view.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    Ok(Ok(Ok(mut preview))) => {
                        let before = preview.hosts.len();
                        preview.hosts.retain(|h| {
                            !this
                                .hosts
                                .iter()
                                .any(|old| old.name == h.name && old.env == h.env)
                        });
                        preview.skipped += before - preview.hosts.len();
                        let ids = preview.hosts.iter().map(|h| h.id).collect();
                        this.dialog = Some(Dialog::Choose(Source::Config(preview), ids));
                    }
                    Ok(Ok(Err(err))) => this.error = Some(err.to_string()),
                    _ => this.error = Some("读取配置超时或中断".into()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn manage_links(&mut self, cx: &mut Context<Self>) {
        let Some(pid) = &self.filter.project_id else {
            return;
        };
        let ids = self
            .hosts
            .iter()
            .filter(|h| h.projects.contains(pid))
            .map(|h| h.id)
            .collect();
        self.dialog = Some(Dialog::Choose(Source::Project(pid.clone()), ids));
        self.error = None;
        cx.notify();
    }

    fn apply_selection(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(Dialog::Choose(Source::Project(pid), ids)) = &self.dialog {
            if self.service.get_project(pid).is_none() {
                self.error = Some("关联的项目已移除".into());
                cx.notify();
                return;
            }
            let mut hosts = self.hosts.clone();
            for host in &mut hosts {
                if ids.contains(&host.id) {
                    if !host.projects.contains(pid) {
                        host.projects.push(pid.clone());
                    }
                } else {
                    host.projects.retain(|p| p != pid);
                }
            }
            if self.persist(hosts) {
                self.dismiss(cx);
            }
            cx.notify();
            return;
        }
        let Some(Dialog::Choose(Source::Config(preview), ids)) = &self.dialog else {
            return;
        };
        if ids.is_empty() {
            return;
        }
        let mut hosts = self.hosts.clone();
        let at = hosts.len();
        hosts.extend(
            preview
                .hosts
                .iter()
                .filter(|h| ids.contains(&h.id))
                .cloned(),
        );
        if self.persist(hosts) {
            self.dismiss(cx);
            self.reset(w, cx);
            self.selected = self.hosts.get(at).map(|h| h.id);
        }
        cx.notify();
    }

    pub(super) fn dialog_view(
        &self,
        dialog: &Dialog,
        width: f32,
        height: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut actions = row().justify_end();
        let mut content = column().gap_3().flex_shrink_0();
        let heading;
        let mut submit = Button::new("submit-host").primary().small();
        let mut show_submit = true;
        match dialog {
            Dialog::Edit(editor) => {
                heading = if self.hosts.iter().any(|h| h.id == editor.host.id) {
                    "编辑主机"
                } else {
                    "新建主机"
                };
                content = content.child(self.editor_view(editor, cx));
                submit = submit
                    .label("保存并连接")
                    .on_click(cx.listener(|this, _, w, cx| this.save_editor(true, w, cx)));
            }
            Dialog::Group(GroupDialog::Edit { original, name }) => {
                heading = if original.is_some() {
                    "重命名主机分组"
                } else {
                    "新建主机分组"
                };
                content = content
                    .child(title("分组名称"))
                    .child(form_input(name, false));
                submit = submit
                    .label(if original.is_some() {
                        "保存"
                    } else {
                        "新建"
                    })
                    .on_click(cx.listener(|this, _, _, cx| this.save_group(cx)));
            }
            Dialog::Group(GroupDialog::Dissolve(name)) => {
                heading = "解散主机分组？";
                let count = self.hosts.iter().filter(|h| &h.group == name).count();
                content = content.child(title(name.clone())).child(muted(format!(
                    "组内 {count} 台主机将移至「未分组」，已有连接和项目关联保持不变。"
                )));
                submit = submit
                    .label("解散分组")
                    .on_click(cx.listener(|this, _, _, cx| this.save_group(cx)));
            }
            Dialog::Delete(id) => {
                heading = "删除主机？";
                let id = *id;
                if let Some(h) = self.hosts.iter().find(|h| h.id == id) {
                    content = content
                        .child(title(h.name.clone()))
                        .child(muted(h.endpoint()))
                        .child(muted(
                            "将移除主机资料、项目关联和已保存的凭据。现有终端会话会继续运行。",
                        ));
                }
                submit = submit
                    .label("删除主机")
                    .on_click(cx.listener(move |this, _, _, cx| this.delete(id, cx)));
            }
            Dialog::Choose(source, ids) => {
                let hosts = match source {
                    Source::Config(preview) => {
                        heading = "导入 SSH 主机";
                        content = content.child(muted(
                            "仅读取 ~/.ssh/config 中明确的 Host 别名和基本连接参数。不会执行脚本。",
                        ));
                        content = content.child(muted(format!(
                            "可导入 {} 台，已跳过 {} 个重复、通配或不支持的配置",
                            preview.hosts.len(),
                            preview.skipped
                        )));
                        show_submit = !ids.is_empty();
                        submit = submit.label(format!("导入 {} 台", ids.len()));
                        &preview.hosts
                    }
                    Source::Project(pid) => {
                        heading = "管理项目关联";
                        let project = self
                            .service
                            .get_project(pid)
                            .map(|p| p.name)
                            .unwrap_or_default();
                        content = content.child(muted(format!(
                            "为项目「{project}」选择主机。更改关联不会移动主机或中断连接。"
                        )));
                        submit = submit.label("保存关联");
                        &self.hosts
                    }
                };
                let all = hosts.len() == ids.len();
                if !hosts.is_empty() {
                    content = content.child(
                        row().child(
                            Button::new("toggle-import-all")
                                .xsmall()
                                .ghost()
                                .label(if all { "取消全选" } else { "全选" })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if let Some(Dialog::Choose(source, ids)) = &mut this.dialog {
                                        let hosts = match source {
                                            Source::Project(_) => &this.hosts,
                                            Source::Config(preview) => &preview.hosts,
                                        };
                                        if hosts.len() == ids.len() {
                                            ids.clear();
                                        } else {
                                            ids.extend(hosts.iter().map(|h| h.id));
                                        }
                                        cx.notify();
                                    }
                                })),
                        ),
                    );
                }
                content = content.children(hosts.iter().enumerate().map(|(i, h)| {
                    let id = h.id;
                    row()
                        .id(("import-row", i))
                        .p_2()
                        .rounded_md()
                        .cursor_pointer()
                        .bg(c(if ids.contains(&id) {
                            ACCENT_BLUE_BG
                        } else {
                            BG_CARD
                        }))
                        .hover(|s| s.bg(c(BG_HOVER)))
                        .child(icon(
                            if ids.contains(&id) {
                                IconName::Check
                            } else {
                                IconName::Plus
                            },
                            14.,
                        ))
                        .child(title(h.name.clone()).flex_1().min_w_0().truncate())
                        .when(matches!(source, Source::Project(_)), |d| {
                            d.child(chip(filters::group_label(&h.group).to_owned()))
                        })
                        .child(muted(h.endpoint()).max_w(px(230.)).truncate())
                        .child(chip(h.auth.label()))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(Dialog::Choose(_, ids)) = &mut this.dialog {
                                if !ids.remove(&id) {
                                    ids.insert(id);
                                }
                                cx.notify();
                            }
                        }))
                }));
                submit = submit.on_click(cx.listener(|this, _, w, cx| this.apply_selection(w, cx)));
            }
        }
        actions = actions
            .child(
                Button::new("cancel-host")
                    .small()
                    .ghost()
                    .label("取消")
                    .on_click(cx.listener(|this, _, _, cx| this.dismiss(cx))),
            )
            .when(matches!(dialog, Dialog::Edit(_)), |d| {
                d.child(
                    Button::new("save-host")
                        .small()
                        .outline()
                        .label("保存")
                        .on_click(cx.listener(|this, _, w, cx| this.save_editor(false, w, cx))),
                )
            })
            .when(show_submit, |d| d.child(submit));
        div()
            .absolute()
            .inset_0()
            .occlude()
            .bg(black().opacity(0.48))
            .flex()
            .items_center()
            .justify_center()
            .child(
                column()
                    .w(px((width - 40.).min(match dialog {
                        Dialog::Edit(_) => ModalSize::Md.width_px(),
                        Dialog::Delete(_) => 420.,
                        Dialog::Group(_) => ModalSize::Sm.width_px(),
                        Dialog::Choose(..) => 610.,
                    })))
                    .max_h(px(height - 106.))
                    .rounded_lg()
                    .border_1()
                    .border_color(c(BORDER_STRONG))
                    .bg(c(BG_PANEL))
                    .shadow(modal_shadow())
                    .child(
                        row()
                            .flex_shrink_0()
                            .justify_between()
                            .py_3()
                            .px_5()
                            .border_b_1()
                            .border_color(c(BORDER_SUBTLE))
                            .child(title(heading).text_sm())
                            .child(
                                tool("close-editor", IconName::X, "关闭")
                                    .on_click(cx.listener(|this, _, _, cx| this.dismiss(cx))),
                            ),
                    )
                    .child(
                        div()
                            .id("ssh-form-scroll")
                            .min_h_0()
                            .overflow_y_scroll()
                            .when_some(
                                match dialog {
                                    Dialog::Edit(e) => Some(&e.scroll),
                                    _ => None,
                                },
                                |d, scroll| d.track_scroll(scroll),
                            )
                            .py_4()
                            .px_5()
                            .child(content),
                    )
                    .when_some(self.error.clone(), |d, msg| {
                        d.child(div().px_5().pb_2().text_color(c(ACCENT_AMBER)).child(msg))
                    })
                    .child(
                        div()
                            .flex_shrink_0()
                            .py_3()
                            .px_5()
                            .border_t_1()
                            .border_color(c(BORDER_SUBTLE))
                            .when(self.busy, |d| d.child(muted("正在处理…")))
                            .when(!self.busy, |d| d.child(actions)),
                    ),
            )
            .into_any_element()
    }
}
