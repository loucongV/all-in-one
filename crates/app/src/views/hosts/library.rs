use super::*;

impl HostsView {
    fn reachable(&self, host: &Host) -> bool {
        self.connected(host) || self.delay(host).is_some()
    }
    fn offline(&self, host: &Host) -> bool {
        !self.connected(host)
            && self
                .result(host)
                .is_some_and(|p| matches!(p.result, Some(Err(_))))
    }
    fn state(&self, h: &Host) -> (&'static str, u32) {
        if self.connected(h) {
            ("已连接", ACCENT_GREEN)
        } else if self.delay(h).is_some() {
            ("可达", ACCENT_GREEN)
        } else if self.offline(h) {
            ("不可达", ACCENT_RED)
        } else if self.result(h).is_some() {
            ("检测中", ACCENT_BLUE)
        } else {
            ("未检测", TEXT_MUTED)
        }
    }
    fn matches(&self, h: &Host, filter: &Filter) -> bool {
        match filter {
            Filter::All => true,
            Filter::Favorites => h.favorite,
            Filter::Recent => h.last_connected.is_some(),
            Filter::Offline => self.offline(h),
            Filter::Group(g) => h.group == *g,
            Filter::Tag(t) => h.tags.contains(t),
            Filter::Project(pid) => h.projects.contains(pid),
        }
    }
    pub(super) fn filter_name(&self, filter: &Filter) -> String {
        match filter {
            Filter::All => "全部主机".into(),
            Filter::Favorites => "收藏".into(),
            Filter::Recent => "最近使用".into(),
            Filter::Offline => "不可达".into(),
            Filter::Group(g) if g.is_empty() => "未分组".into(),
            Filter::Group(g) | Filter::Tag(g) => g.clone(),
            Filter::Project(pid) => self
                .service
                .get_project(pid)
                .map_or_else(|| "关联项目".into(), |p| p.name),
        }
    }

    fn filters(&self) -> Vec<(&'static str, Vec<Filter>)> {
        let groups: BTreeSet<_> = self.hosts.iter().map(|h| h.group.clone()).collect();
        let tags: BTreeSet<_> = self.hosts.iter().flat_map(|h| h.tags.clone()).collect();
        vec![
            (
                "资料库",
                vec![
                    Filter::All,
                    Filter::Favorites,
                    Filter::Recent,
                    Filter::Offline,
                ],
            ),
            ("分组", groups.into_iter().map(Filter::Group).collect()),
            (
                "项目",
                self.service
                    .list_projects()
                    .into_iter()
                    .map(|p| Filter::Project(p.id))
                    .collect(),
            ),
            ("标签", tags.into_iter().map(Filter::Tag).collect()),
        ]
    }

    fn choose_filter(&mut self, filter: Filter, cx: &mut Context<Self>) {
        self.filter = filter;
        self.selected = None;
        self.status = Reachability::All;
        cx.notify();
    }

    fn sidebar(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut panel = column()
            .id("host-library")
            .h_full()
            .w(px(184.))
            .flex_shrink_0()
            .py_4()
            .px_2()
            .bg(c(BG_PANEL))
            .border_r_1()
            .border_color(c(BORDER_SUBTLE))
            .overflow_y_scroll();
        for (heading, filters) in self.filters() {
            if filters.is_empty() {
                continue;
            }
            panel = panel.child(muted(heading).text_size(px(11.)).px_2().pb_2());
            for (i, filter) in filters.into_iter().enumerate() {
                let active = self.filter == filter;
                let label = self.filter_name(&filter);
                let count = self
                    .hosts
                    .iter()
                    .filter(|h| self.matches(h, &filter))
                    .count();
                let glyph = match &filter {
                    Filter::All => IconName::Server,
                    Filter::Favorites => IconName::Star,
                    Filter::Recent => IconName::Clock,
                    Filter::Offline => IconName::WifiOff,
                    Filter::Group(_) => IconName::Circle,
                    Filter::Tag(_) => IconName::Hash,
                    Filter::Project(_) => IconName::Folder,
                };
                panel = panel.child(
                    row()
                        .id((heading, i))
                        .h(px(31.))
                        .px_2()
                        .flex_shrink_0()
                        .rounded_md()
                        .when(active, |d| d.bg(c(BG_ACTIVE)))
                        .when(!active, |d| d.hover(|s| s.bg(c(BG_HOVER))))
                        .cursor_pointer()
                        .text_color(c(if active { TEXT_PRIMARY } else { TEXT_SECONDARY }))
                        .child(if matches!(filter, Filter::Group(_)) {
                            div()
                                .w(px(14.))
                                .flex()
                                .justify_center()
                                .child(dot(
                                    [ACCENT_BLUE, ACCENT_GREEN, ACCENT_AMBER, ACCENT_RED][i % 4]
                                ))
                                .into_any_element()
                        } else {
                            icon(glyph, 14.)
                                .text_color(c(if active { ACCENT_BLUE } else { TEXT_SECONDARY }))
                                .into_any_element()
                        })
                        .child(div().flex_1().min_w_0().truncate().child(label))
                        .child(muted(count.to_string()).text_size(px(11.)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.choose_filter(filter.clone(), cx)
                        })),
                );
            }
            panel = panel.child(div().h(px(22.)).flex_shrink_0());
        }
        panel.into_any_element()
    }

    pub(super) fn status_bar(&self) -> Div {
        row()
            .h(px(STATUSBAR_HEIGHT))
            .flex_shrink_0()
            .border_t_1()
            .border_color(c(BORDER_SUBTLE))
            .bg(c(BG_CHROME))
            .px_3()
            .text_size(px(11.))
            .text_color(c(TEXT_SECONDARY))
            .child(dot(ACCENT_GREEN))
            .child("本地主机库")
            .child(format!("{} 台主机", self.hosts.len()))
            .child(div().mx_1().h(px(12.)).w(px(1.)).bg(c(BORDER_STRONG)))
            .child(icon(IconName::Terminal, 13.))
            .child(format!("{} 个 SSH 连接", self.active.len()))
            .child(div().flex_1())
            .child("OpenSSH")
    }

    pub(super) fn library(&self, width: f32, cx: &mut Context<Self>) -> AnyElement {
        let query = self.search.read(cx).value().trim().to_lowercase();
        let mut hosts: Vec<_> = self
            .hosts
            .iter()
            .filter(|h| {
                self.matches(h, &self.filter)
                    && match self.status {
                        Reachability::Online => self.reachable(h),
                        Reachability::Offline => self.offline(h),
                        Reachability::All => true,
                    }
                    && (query.is_empty()
                        || [&h.name, &h.address, &h.user, &h.group]
                            .into_iter()
                            .chain(h.tags.iter())
                            .any(|s| s.to_lowercase().contains(&query)))
            })
            .collect();
        let recent = self.filter == Filter::Recent;
        if recent {
            hosts.sort_by_key(|h| std::cmp::Reverse(h.last_connected));
        } else {
            hosts.sort_by_key(|h| (&h.group, !h.favorite, &h.name));
        }
        let selected = hosts.iter().copied().find(|h| Some(h.id) == self.selected);
        let sidebar = width >= 880.;
        let overlay = width < 680.;
        let available = width
            - if sidebar { 184. } else { 0. }
            - if selected.is_some() && !overlay {
                268.
            } else {
                0.
            };
        let compact = available < 610.;
        let cols = ((available - 40.) / 240.).floor().clamp(1., 5.) as u16;
        let view = cx.entity().downgrade();
        let mut body = column()
            .flex_1()
            .h_full()
            .p_4()
            .gap_3()
            .child(
                row()
                    .when(!sidebar, |d| {
                        let filters = self
                            .filters()
                            .into_iter()
                            .flat_map(|(_, list)| list)
                            .map(|f| (self.filter_name(&f), f))
                            .collect::<Vec<_>>();
                        d.child(
                            tool("host-filter", IconName::PanelLeft, "主机分类").dropdown_menu(
                                move |mut menu, _, _| {
                                    for (name, filter) in &filters {
                                        let view = view.clone();
                                        let filter = filter.clone();
                                        menu =
                                            menu.item(PopupMenuItem::new(name.clone()).on_click(
                                                move |_, _, cx| {
                                                    let _ = view.update(cx, |this, cx| {
                                                        this.choose_filter(filter.clone(), cx)
                                                    });
                                                },
                                            ));
                                    }
                                    menu.max_h(px(360.)).scrollable(true)
                                },
                            ),
                        )
                    })
                    .child(
                        column()
                            .flex_1()
                            .gap_1()
                            .child(
                                title(self.filter_name(&self.filter))
                                    .text_size(px(20.))
                                    .truncate(),
                            )
                            .child(muted(format!(
                                "{} 台主机，{} 台可达",
                                hosts.len(),
                                hosts.iter().filter(|h| self.reachable(h)).count()
                            ))),
                    )
                    .when(
                        matches!(self.filter, Filter::Project(_)) && !self.hosts.is_empty(),
                        |d| {
                            d.child(
                                Button::new("manage-project-hosts")
                                    .small()
                                    .ghost()
                                    .icon(IconName::Link)
                                    .tooltip("关联已有主机")
                                    .when(!compact, |b| b.label("关联主机"))
                                    .on_click(cx.listener(|this, _, _, cx| this.manage_links(cx))),
                            )
                        },
                    )
                    .child(self.import_button(compact, cx))
                    .child(
                        Button::new("add-host")
                            .small()
                            .primary()
                            .icon(IconName::Plus)
                            .label("新建主机")
                            .on_click(cx.listener(|this, _, w, cx| this.new_host(w, cx))),
                    ),
            )
            .child(
                row()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .max_w(px(350.))
                            .child(form_input(&self.search, false)),
                    )
                    .child(
                        row()
                            .gap_0p5()
                            .rounded_md()
                            .p_0p5()
                            .bg(c(BG_CARD))
                            .children(
                                [
                                    (Reachability::All, "全部"),
                                    (Reachability::Online, "可达"),
                                    (Reachability::Offline, "不可达"),
                                ]
                                .into_iter()
                                .map(|(status, label)| {
                                    div()
                                        .id(label)
                                        .rounded_sm()
                                        .px_2()
                                        .py_1()
                                        .cursor_pointer()
                                        .when(self.status == status, |d| d.bg(c(BG_ACTIVE)))
                                        .when(self.status != status, |d| {
                                            d.text_color(c(TEXT_SECONDARY))
                                                .hover(|s| s.bg(c(BG_HOVER)))
                                        })
                                        .child(label)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.status = status;
                                            this.selected = None;
                                            cx.notify();
                                        }))
                                }),
                            ),
                    )
                    .child(div().flex_1().when(compact, |d| d.flex_none()))
                    .child(
                        tool(
                            "view-mode",
                            if self.cards {
                                IconName::List
                            } else {
                                IconName::LayoutGrid
                            },
                            if self.cards {
                                "列表视图"
                            } else {
                                "卡片视图"
                            },
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.cards = !this.cards;
                            cx.notify();
                        })),
                    ),
            );
        if hosts.is_empty() {
            let empty = self.hosts.is_empty();
            body = body.child(
                column()
                    .flex_1()
                    .justify_center()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .rounded_xl()
                            .p_3()
                            .bg(c(BG_PANEL))
                            .child(icon(IconName::Server, 28.).text_color(c(TEXT_SECONDARY))),
                    )
                    .child(
                        title(if empty {
                            "添加第一台 SSH 主机"
                        } else {
                            "没有匹配的主机"
                        })
                        .text_size(px(16.)),
                    )
                    .child(muted(if empty {
                        "新建连接或从 ~/.ssh/config 导入，可在多个项目间共用。"
                    } else {
                        "尝试其他关键词或清除筛选条件。"
                    }))
                    .when(!empty, |d| {
                        d.child(
                            Button::new("clear-filters")
                                .small()
                                .outline()
                                .label("清除筛选")
                                .on_click(cx.listener(|this, _, w, cx| this.reset(w, cx))),
                        )
                    }),
            );
        } else {
            let mut list = column()
                .id("host-list")
                .flex_1()
                .overflow_y_scroll()
                .gap_1();
            if !self.cards {
                body = body.child(
                    row()
                        .text_color(c(TEXT_MUTED))
                        .px_3()
                        .h(px(24.))
                        .border_b_1()
                        .border_color(c(BORDER_SUBTLE))
                        .child(div().flex_1().child("名称"))
                        .child(div().flex_1().child("地址"))
                        .when(!compact, |d| d.child(div().w(px(100.)).child("标签")))
                        .child(div().w(px(70.)).child("状态 / 延迟"))
                        .when(!compact, |d| d.child(div().w(px(74.)).child("上次连接")))
                        .child(div().w(px(26.))),
                );
            }
            let mut remaining = &hosts[..];
            while let Some(first) = remaining.first() {
                let n = if recent {
                    remaining.len()
                } else {
                    remaining
                        .iter()
                        .take_while(|h| h.group == first.group)
                        .count()
                };
                let (section, rest) = remaining.split_at(n);
                remaining = rest;
                if !recent {
                    list = list.child(
                        row()
                            .px_2()
                            .h(px(30.))
                            .flex_shrink_0()
                            .text_size(px(11.))
                            .child(icon(IconName::Folder, 13.).text_color(c(TEXT_MUTED)))
                            .child(title(if first.group.is_empty() {
                                "未分组".into()
                            } else {
                                first.group.clone()
                            }))
                            .child(muted(n.to_string())),
                    );
                }
                list = list.child(
                    div()
                        .flex_shrink_0()
                        .when(self.cards, |d| d.grid().grid_cols(cols).gap_2())
                        .when(!self.cards, |d| d.flex().flex_col().gap_0p5())
                        .children(section.iter().map(|h| self.entry(h, compact, cx))),
                );
            }
            body = body.child(list);
        }
        row()
            .relative()
            .flex_1()
            .min_h_0()
            .gap_0()
            .when(sidebar, |d| d.child(self.sidebar(cx)))
            .child(body)
            .when_some(selected, |d, host| d.child(self.details(host, overlay, cx)))
            .into_any_element()
    }

    fn entry(&self, h: &Host, compact: bool, cx: &mut Context<Self>) -> AnyElement {
        let id = h.id;
        let selected = self.selected == Some(id);
        let (state, color) = self.state(h);
        let taglist = row()
            .gap_1()
            .overflow_hidden()
            .children(h.tags.iter().take(2).cloned().map(chip));
        let name = row()
            .min_w_0()
            .child(dot(color))
            .child(title(h.name.clone()).truncate().min_w_0())
            .when(h.favorite, |d| {
                d.child(icon(IconName::Star, 12.).text_color(c(ACCENT_AMBER)))
            });
        let connect = tool(
            SharedString::from(format!("connect-{id}")),
            IconName::Terminal,
            "打开终端",
        )
        .xsmall()
        .on_click(cx.listener(move |this, _, _, cx| {
            cx.stop_propagation();
            this.connect(id, None, cx);
        }));
        let delay = self
            .delay(h)
            .map(|d| format!("{} ms", d.as_millis()))
            .unwrap_or_else(|| state.into());
        let mut entry = div()
            .id(SharedString::from(format!("host-{id}")))
            .min_w_0()
            .flex()
            .rounded_md()
            .cursor_pointer()
            .px_3()
            .when(selected, |d| d.bg(c(ACCENT_BLUE_BG)))
            .when(!selected, |d| {
                d.bg(c(BG_PANEL)).hover(|s| s.bg(c(BG_HOVER)))
            })
            .on_click(cx.listener(move |this, e: &ClickEvent, _, cx| {
                this.selected = Some(id);
                this.error = None;
                if e.click_count() == 2 {
                    this.connect(id, None, cx);
                }
                cx.notify();
            }));
        if self.cards {
            entry = entry
                .flex_col()
                .gap_2()
                .py_3()
                .border_1()
                .border_color(c(if selected { ACCENT_BLUE } else { BORDER_SUBTLE }))
                .child(row().child(name.flex_1()).child(connect))
                .child(muted(h.endpoint()).truncate())
                .child(
                    row()
                        .child(taglist.flex_1())
                        .child(muted(delay).text_size(px(11.))),
                );
        } else {
            entry = entry
                .items_center()
                .gap_2()
                .h(px(49.))
                .flex_shrink_0()
                .child(name.flex_1())
                .child(muted(h.endpoint()).flex_1().min_w_0().truncate())
                .when(!compact, |d| d.child(taglist.w(px(100.))))
                .child(muted(delay).w(px(70.)).text_size(px(11.)))
                .when(!compact, |d| {
                    d.child(muted(last_used(h)).w(px(74.)).text_size(px(11.)))
                })
                .child(div().w(px(26.)).child(connect));
        }
        entry.into_any_element()
    }

    fn details(&self, h: &Host, overlay: bool, cx: &mut Context<Self>) -> AnyElement {
        let id = h.id;
        let (state, color) = self.state(h);
        let view = cx.entity().downgrade();
        let projects = h
            .projects
            .iter()
            .filter_map(|id| self.service.get_project(id))
            .map(|p| p.name)
            .collect::<Vec<_>>()
            .join("、");
        let panel = column()
            .id("host-detail")
            .w(px(268.))
            .flex_shrink_0()
            .h_full()
            .bg(c(BG_PANEL))
            .when(overlay, |d| d.absolute().right_0().top_0().occlude())
            .border_l_1()
            .border_color(c(BORDER_SUBTLE))
            .overflow_y_scroll()
            .p_3()
            .gap_3()
            .child(
                row()
                    .child(
                        Button::new("edit-host")
                            .xsmall()
                            .ghost()
                            .icon(IconName::Pencil)
                            .label("编辑")
                            .on_click(
                                cx.listener(move |this, _, w, cx| this.edit(id, false, w, cx)),
                            ),
                    )
                    .child(div().flex_1())
                    .child(
                        tool("hide-details", IconName::X, "关闭详情").on_click(cx.listener(
                            |this, _, _, cx| {
                                this.selected = None;
                                cx.notify();
                            },
                        )),
                    ),
            )
            .child(
                column()
                    .items_center()
                    .gap_2()
                    .flex_shrink_0()
                    .child(
                        div()
                            .p_3()
                            .rounded_xl()
                            .bg(c(BG_ACTIVE))
                            .child(icon(IconName::Server, 24.).text_color(c(TEXT_SECONDARY))),
                    )
                    .child(
                        title(h.name.clone())
                            .text_size(px(17.))
                            .max_w_full()
                            .truncate(),
                    )
                    .child(
                        row()
                            .child(dot(color))
                            .child(muted(format!("{state} · {}", h.env.label()))),
                    )
                    .child(
                        row()
                            .gap_1()
                            .mt_1()
                            .child(
                                Button::new("open-remote")
                                    .small()
                                    .primary()
                                    .icon(IconName::Terminal)
                                    .label("打开终端")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.connect(id, None, cx)
                                    })),
                            )
                            .child(
                                tool(
                                    "favorite-host",
                                    if h.favorite {
                                        IconName::StarOff
                                    } else {
                                        IconName::Star
                                    },
                                    if h.favorite { "取消收藏" } else { "收藏" },
                                )
                                .on_click(cx.listener(move |this, _, _, cx| this.favorite(id, cx))),
                            )
                            .child(
                                tool("host-actions", IconName::Ellipsis, "更多操作").dropdown_menu(
                                    move |mut menu, _, _| {
                                        for (label, axis) in [
                                            ("在当前终端左右分屏", Axis::Horizontal),
                                            ("在当前终端上下分屏", Axis::Vertical),
                                        ] {
                                            let view = view.clone();
                                            menu = menu.item(PopupMenuItem::new(label).on_click(
                                                move |_, _, cx| {
                                                    let _ = view.update(cx, |this, cx| {
                                                        this.connect(id, Some(axis), cx)
                                                    });
                                                },
                                            ));
                                        }
                                        let duplicate = view.clone();
                                        let delete = view.clone();
                                        menu.separator()
                                            .item(PopupMenuItem::new("复制主机").on_click(
                                                move |_, w, cx| {
                                                    let _ = duplicate.update(cx, |this, cx| {
                                                        this.edit(id, true, w, cx)
                                                    });
                                                },
                                            ))
                                            .item(PopupMenuItem::new("删除主机…").on_click(
                                                move |_, _, cx| {
                                                    let _ = delete.update(cx, |this, cx| {
                                                        this.dialog = Some(Dialog::Delete(id));
                                                        this.error = None;
                                                        cx.notify();
                                                    });
                                                },
                                            ))
                                    },
                                ),
                            ),
                    ),
            )
            .child(
                row()
                    .mt_2()
                    .child(muted("SSH 服务"))
                    .child(div().flex_1())
                    .child(
                        Button::new("probe")
                            .xsmall()
                            .ghost()
                            .icon(IconName::Activity)
                            .label("测试连接")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(host) = this.hosts.iter().find(|h| h.id == id) {
                                    this.probe(host.clone(), cx);
                                }
                            })),
                    ),
            )
            .child(
                self.probe_label(h)
                    .p_3()
                    .bg(c(BG_CARD))
                    .rounded_md()
                    .flex_shrink_0(),
            )
            .child(muted("连接"))
            .child(info(&[
                ("地址", h.address.clone()),
                ("端口", h.port.to_string()),
                (
                    "用户",
                    if h.user.is_empty() {
                        "当前用户".into()
                    } else {
                        h.user.clone()
                    },
                ),
                ("认证", h.auth.label().into()),
                (
                    "跳板机",
                    if h.jump.is_empty() {
                        "直连".into()
                    } else {
                        h.jump.clone()
                    },
                ),
                ("上次连接", last_used(h)),
            ]))
            .child(muted("资料"))
            .child(info(&[
                ("分组", h.group.clone()),
                ("标签", h.tags.join("、")),
                ("项目", projects),
                ("备注", h.notes.clone()),
            ]));
        panel.into_any_element()
    }

    pub(super) fn probe_label(&self, h: &Host) -> Div {
        match self.result(h) {
            None => muted("仅检测服务响应，不验证登录"),
            Some(Probe { result: None, .. }) => muted("正在连接…"),
            Some(Probe {
                result: Some(Ok(delay)),
                ..
            }) => div()
                .text_color(c(ACCENT_GREEN))
                .child(format!("服务可达 · {} ms", delay.as_millis())),
            Some(Probe {
                result: Some(Err(error)),
                ..
            }) => div().text_color(c(ACCENT_AMBER)).child(error.clone()),
        }
    }
}

fn last_used(h: &Host) -> String {
    let Some(ts) = h.last_connected else {
        return "从未连接".into();
    };
    match (chrono::Utc::now().timestamp() - ts).max(0) {
        0..60 => "刚刚".into(),
        s @ 60..3600 => format!("{} 分钟前", s / 60),
        s @ 3600..86400 => format!("{} 小时前", s / 3600),
        s => format!("{} 天前", s / 86400),
    }
}

fn info(entries: &[(&'static str, String)]) -> Div {
    column()
        .bg(c(BG_CARD))
        .rounded_md()
        .px_3()
        .flex_shrink_0()
        .children(entries.iter().enumerate().map(|(i, (key, value))| {
            row()
                .min_h(px(33.))
                .py_1()
                .when(i > 0, |d| d.border_t_1().border_color(c(BORDER_STRONG)))
                .child(muted(*key).w(px(54.)).flex_shrink_0())
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .text_right()
                        .child(if value.is_empty() {
                            "—".into()
                        } else {
                            value.clone()
                        }),
                )
        }))
}
