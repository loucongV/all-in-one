use super::*;

const FAVORITE_WIDTH: f32 = 22.;

#[derive(Clone, Copy, PartialEq, Eq)]
enum RowLayout {
    Wide,
    Compact,
    Stacked,
}

impl RowLayout {
    fn for_width(width: f32) -> Self {
        if width < 510. {
            Self::Stacked
        } else if width < 740. {
            Self::Compact
        } else {
            Self::Wide
        }
    }

    fn actions_width(self) -> f32 {
        if self == Self::Wide { 108. } else { 52. }
    }
}

impl HostsView {
    fn reachable(&self, host: &Host) -> bool {
        self.connected(host) || self.delay(host).is_some()
    }
    pub(super) fn offline(&self, host: &Host) -> bool {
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
    fn filters(&self) -> Vec<(&'static str, Vec<Category>)> {
        let groups = self
            .groups
            .iter()
            .cloned()
            .chain(std::iter::once(String::new()));
        let tags: BTreeSet<_> = self.hosts.iter().flat_map(|h| h.tags.clone()).collect();
        vec![
            (
                "资料库",
                vec![
                    Category::All,
                    Category::Favorites,
                    Category::Recent,
                    Category::Offline,
                ],
            ),
            ("主机分组", groups.map(Category::Group).collect()),
            ("标签", tags.into_iter().map(Category::Tag).collect()),
        ]
    }

    fn choose_filter(&mut self, filter: Category, cx: &mut Context<Self>) {
        self.category = filter;
        self.selected = None;
        self.status = Reachability::All;
        cx.notify();
    }

    fn sidebar(&self, layout: SidebarLayout, cx: &mut Context<Self>) -> AnyElement {
        let mut panel = layout
            .panel()
            .id("host-library")
            .py_4()
            .px_2()
            .overflow_y_scroll();
        for (heading, filters) in self.filters() {
            panel = panel.child(
                row()
                    .flex_shrink_0()
                    .pl_2()
                    .pr_1()
                    .pb_1()
                    .justify_between()
                    .child(muted(heading).text_size(px(11.)))
                    .when(matches!(filters.first(), Some(Category::Group(_))), |d| {
                        d.child(
                            tool("add-group", IconName::Plus, "新建主机分组")
                                .xsmall()
                                .on_click(
                                    cx.listener(|this, _, w, cx| this.edit_group(None, w, cx)),
                                ),
                        )
                    }),
            );
            if filters.is_empty() {
                panel = panel.child(
                    muted("在主机资料中添加标签")
                        .px_2()
                        .py_1()
                        .text_size(px(12.)),
                );
            }
            for (i, filter) in filters.into_iter().enumerate() {
                let active = self.category == filter;
                let label = filter.name();
                let count = self
                    .hosts
                    .iter()
                    .filter(|h| filter.matches(h, || self.offline(h)))
                    .count();
                let glyph = match &filter {
                    Category::All => IconName::Server,
                    Category::Favorites => IconName::Star,
                    Category::Recent => IconName::Clock,
                    Category::Offline => IconName::WifiOff,
                    Category::Group(_) => IconName::Circle,
                    Category::Tag(_) => IconName::Hash,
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
                        .child(if matches!(filter, Category::Group(_)) {
                            div()
                                .w(px(14.))
                                .flex()
                                .justify_center()
                                .child(dot(
                                    if matches!(&filter, Category::Group(name) if name.is_empty()) {
                                        TEXT_MUTED
                                    } else {
                                        [ACCENT_BLUE, ACCENT_GREEN, ACCENT_AMBER, ACCENT_RED][i % 4]
                                    },
                                ))
                                .into_any_element()
                        } else {
                            icon(glyph, 14.)
                                .text_color(c(if active { ACCENT_BLUE } else { TEXT_SECONDARY }))
                                .into_any_element()
                        })
                        .child(div().flex_1().min_w_0().truncate().child(label.clone()))
                        .tooltip(move |window, cx| {
                            gpui_component::tooltip::Tooltip::new(label.clone()).build(window, cx)
                        })
                        .child(muted(count.to_string()).text_size(px(11.)))
                        .when(active, |d| match &filter {
                            Category::Group(name) if !name.is_empty() => {
                                d.child(self.group_menu(name.clone(), cx))
                            }
                            _ => d,
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.choose_filter(filter.clone(), cx)
                        })),
                );
            }
            panel = panel.child(div().h(px(22.)).flex_shrink_0());
        }
        panel.into_any_element()
    }

    pub(super) fn status_bar(&self, hosts: &[&Host]) -> Div {
        let total = self.hosts.len();
        let count = if hosts.len() == total {
            format!("{total} 台主机")
        } else {
            format!("显示 {} / {total} 台主机", hosts.len())
        };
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
            .child(count)
            .when(!hosts.is_empty(), |d| {
                let reachable = hosts.iter().filter(|h| self.reachable(h)).count();
                d.child(muted("·")).child(format!("{reachable} 台可达"))
            })
            .child(div().mx_1().h(px(12.)).w(px(1.)).bg(c(BORDER_STRONG)))
            .child(icon(IconName::Terminal, 13.))
            .child(format!("{} 个 SSH 连接", self.active.len()))
            .child(div().flex_1())
            .child("OpenSSH")
    }

    fn category_picker(&self, cx: &mut Context<Self>) -> AnyElement {
        let view = cx.entity().downgrade();
        let filters = self.filters();
        let current = self.category.clone();
        tool("host-filter", IconName::PanelLeft, "主机分类")
            .h_full()
            .when(current != Category::All, |button| {
                button
                    .child(div().max_w(px(104.)).truncate().child(current.title()))
                    .tooltip(current.title())
            })
            .dropdown_menu(move |mut menu, _, _| {
                for filter in filters.iter().flat_map(|(_, list)| list) {
                    let view = view.clone();
                    let filter = filter.clone();
                    menu = menu.item(
                        PopupMenuItem::new(filter.title())
                            .checked(filter == current)
                            .on_click(move |_, _, cx| {
                                let _ = view
                                    .update(cx, |this, cx| this.choose_filter(filter.clone(), cx));
                            }),
                    );
                }
                menu.max_h(px(360.)).scrollable(true)
            })
            .into_any_element()
    }

    fn reachability_filter(&self, cx: &mut Context<Self>) -> Div {
        row()
            .h_full()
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
                        .h_full()
                        .flex()
                        .items_center()
                        .cursor_pointer()
                        .when(self.status == status, |d| d.bg(c(BG_ACTIVE)))
                        .when(self.status != status, |d| {
                            d.text_color(c(TEXT_SECONDARY)).hover(|s| s.bg(c(BG_HOVER)))
                        })
                        .child(label)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.status = status;
                            this.selected = None;
                            cx.notify();
                        }))
                }),
            )
    }

    fn toolbar(&self, available: f32, collapsed: bool, cx: &mut Context<Self>) -> Div {
        let stacked = available < 510. || (collapsed && available < 660.);
        let search = row()
            .h(px(34.))
            .min_w_0()
            .when(stacked, |d| d.w_full())
            .when(!stacked, |d| d.w(px(350.)))
            .when(collapsed, |d| d.child(self.category_picker(cx)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(form_input(&self.search, false)),
            );
        let controls = row()
            .h(px(34.))
            .flex_shrink_0()
            .when(stacked, |d| d.w_full())
            .when(!stacked, |d| d.flex_grow(1.))
            .child(self.reachability_filter(cx))
            .child(div().flex_1())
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
                .h_full()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.cards = !this.cards;
                    cx.notify();
                })),
            )
            .child(self.import_button(available < 610., cx))
            .child(
                Button::new("add-host")
                    .small()
                    .h_full()
                    .primary()
                    .icon(IconName::Plus)
                    .label("新建主机")
                    .on_click(cx.listener(|this, _, w, cx| this.new_host(w, cx))),
            );
        row()
            .w_full()
            .flex_shrink_0()
            .when(stacked, |d| d.flex_col())
            .child(search)
            .child(controls)
    }

    fn matches_filters(&self, host: &Host, query: &str) -> bool {
        self.category.matches(host, || self.offline(host))
            && match self.status {
                Reachability::Online => self.reachable(host),
                Reachability::Offline => self.offline(host),
                Reachability::All => true,
            }
            && (query.is_empty()
                || [&host.name, &host.address, &host.user, &host.group]
                    .into_iter()
                    .chain(host.tags.iter())
                    .any(|s| s.to_lowercase().contains(query)))
    }

    fn search_query(&self, cx: &App) -> String {
        self.search.read(cx).value().trim().to_lowercase()
    }

    pub fn can_resize_details(&self, cx: &App) -> bool {
        let Some(id) = self.selected else {
            return false;
        };
        self.sidebar_available()
            && self
                .hosts
                .iter()
                .find(|host| host.id == id)
                .is_some_and(|host| self.matches_filters(host, &self.search_query(cx)))
    }

    pub(super) fn visible_hosts(&self, cx: &App) -> Vec<&Host> {
        let query = self.search_query(cx);
        let mut hosts: Vec<_> = self
            .hosts
            .iter()
            .filter(|host| self.matches_filters(host, &query))
            .collect();
        if self.category == Category::Recent {
            hosts.sort_by_key(|h| std::cmp::Reverse(h.last_connected));
        } else {
            hosts.sort_by_key(|h| (&h.group, !h.favorite, &h.name));
        }
        hosts
    }

    pub(super) fn library(
        &self,
        hosts: &[&Host],
        width: f32,
        sidebar: Option<SidebarLayout>,
        inspector: InspectorLayout,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let recent = self.category == Category::Recent;
        let selected = hosts.iter().copied().find(|h| Some(h.id) == self.selected);
        let stage_width = width - sidebar.map_or(0., |s| s.width);
        let available = stage_width - selected.map_or(0., |_| inspector.occupied_width());
        let layout = RowLayout::for_width(available);
        let compact = layout != RowLayout::Wide;
        let cols = ((available - 40.) / 240.).floor().clamp(1., 5.) as u16;
        let mut body = column().flex_1().h_full().p_4().gap_3().child(self.toolbar(
            available,
            sidebar.is_none(),
            cx,
        ));
        if hosts.is_empty() {
            let empty = self.hosts.is_empty();
            let empty_group = matches!(&self.category, Category::Group(name)
                if !name.is_empty() && !self.hosts.iter().any(|h| &h.group == name));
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
                        title(if empty_group {
                            "分组内还没有主机"
                        } else if empty {
                            "添加第一台 SSH 主机"
                        } else {
                            "没有匹配的主机"
                        })
                        .text_size(px(16.)),
                    )
                    .child(muted(if empty_group {
                        "新建主机，或在已有主机的资料中选择此分组。"
                    } else if empty {
                        "新建主机，或从 ~/.ssh/config 导入已有连接。"
                    } else {
                        "尝试其他关键词或清除筛选条件。"
                    }))
                    .when(!empty && !empty_group, |d| {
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
                        .child(div().w(px(FAVORITE_WIDTH)).flex_shrink_0())
                        .child(div().flex_1().child("名称"))
                        .when(layout != RowLayout::Stacked, |d| {
                            d.child(div().flex_1().child("地址"))
                        })
                        .when(!compact, |d| {
                            d.child(div().w(px(120.)).flex_shrink_0().child("标签"))
                        })
                        .child(div().w(px(70.)).child("状态 / 延迟"))
                        .when(!compact, |d| d.child(div().w(px(74.)).child("上次连接")))
                        .child(
                            div()
                                .w(px(layout.actions_width()))
                                .flex_shrink_0()
                                .child("操作"),
                        ),
                );
            }
            let mut remaining = hosts;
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
                if !recent && !matches!(self.category, Category::Group(_)) {
                    let collapsed = self.group_expansion.is_collapsed(&first.group);
                    let selected_in_group =
                        section.iter().any(|host| Some(host.id) == self.selected);
                    list = list.child(self.group_header(
                        &first.group,
                        n,
                        collapsed,
                        selected_in_group,
                        cx,
                    ));
                    if collapsed {
                        continue;
                    }
                }
                list = list.child(
                    div()
                        .flex_shrink_0()
                        .when(self.cards, |d| d.grid().grid_cols(cols).gap_2())
                        .when(!self.cards, |d| d.flex().flex_col().gap_0p5())
                        .children(section.iter().map(|h| self.entry(h, layout, cx))),
                );
            }
            body = body.child(list);
        }
        row()
            .relative()
            .flex_1()
            .min_h_0()
            .gap_0()
            .when_some(sidebar, |d, layout| d.child(self.sidebar(layout, cx)))
            .child(body)
            .when_some(selected, |d, host| {
                d.child(self.details(host, inspector, cx))
            })
            .into_any_element()
    }

    fn group_header(
        &self,
        group: &str,
        count: usize,
        collapsed: bool,
        selected_in_group: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let name = group.to_owned();
        let label = filters::group_label(group).to_owned();
        let (arrow, action) = if collapsed {
            (IconName::ChevronRight, "展开")
        } else {
            (IconName::ChevronDown, "收起")
        };
        Button::new(SharedString::from(format!("host-group-{group}")))
            .ghost()
            .small()
            .h(px(30.))
            .w_full()
            .flex_shrink_0()
            .px_1p5()
            .accessibility_label(format!("{action}分组「{label}」，{count} 台主机"))
            .child(
                row()
                    .w_full()
                    .gap_1p5()
                    .text_size(px(11.))
                    .child(icon(arrow, 12.).text_color(c(TEXT_SECONDARY)))
                    .child(icon(IconName::Folder, 13.).text_color(c(TEXT_MUTED)))
                    .child(title(label).min_w_0().truncate())
                    .child(muted(count.to_string()).flex_shrink_0()),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.group_expansion.toggle(&name);
                if selected_in_group {
                    this.selected = None;
                }
                cx.notify();
            }))
    }

    fn probe_host(&mut self, id: Uuid, cx: &mut Context<Self>) {
        if let Some(host) = self.hosts.iter().find(|host| host.id == id) {
            self.probe(host.clone(), cx);
        }
    }

    fn host_actions(
        &self,
        id: Uuid,
        layout: RowLayout,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let compact = layout != RowLayout::Wide;
        let view = cx.entity().downgrade();
        let button = |action: &str, icon, label| {
            tool(SharedString::from(format!("{action}-{id}")), icon, label)
                .xsmall()
                .w(px(24.))
        };
        row()
            .id(SharedString::from(format!("host-actions-{id}")))
            .gap_1()
            .flex_shrink_0()
            .w(px(layout.actions_width()))
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(
                button("connect", IconName::Terminal, "打开终端")
                    .on_click(cx.listener(move |this, _, _, cx| this.connect(id, None, cx))),
            )
            .when(!compact, |d| {
                d.child(
                    button("probe", IconName::Activity, "测试连接")
                        .on_click(cx.listener(move |this, _, _, cx| this.probe_host(id, cx))),
                )
                .child(
                    button("edit", IconName::Pencil, "编辑主机")
                        .on_click(cx.listener(move |this, _, w, cx| this.edit(id, false, w, cx))),
                )
            })
            .child(
                button("more", IconName::Ellipsis, "更多操作").dropdown_menu(
                    move |mut menu, _, _| {
                        if compact {
                            let probe = view.clone();
                            let edit = view.clone();
                            menu = menu
                                .item(
                                    PopupMenuItem::new("测试连接")
                                        .icon(IconName::Activity)
                                        .on_click(move |_, _, cx| {
                                            let _ = probe
                                                .update(cx, |this, cx| this.probe_host(id, cx));
                                        }),
                                )
                                .item(
                                    PopupMenuItem::new("编辑主机")
                                        .icon(IconName::Pencil)
                                        .on_click(move |_, w, cx| {
                                            let _ = edit
                                                .update(cx, |this, cx| this.edit(id, false, w, cx));
                                        }),
                                );
                        }
                        let tags = view.clone();
                        let duplicate = view.clone();
                        let delete = view.clone();
                        menu.item(
                            PopupMenuItem::new("编辑标签")
                                .icon(IconName::Hash)
                                .on_click(move |_, w, cx| {
                                    let _ = tags.update(cx, |this, cx| this.edit_tags(id, w, cx));
                                }),
                        )
                        .item(
                            PopupMenuItem::new("复制主机")
                                .icon(IconName::Copy)
                                .on_click(move |_, w, cx| {
                                    let _ =
                                        duplicate.update(cx, |this, cx| this.edit(id, true, w, cx));
                                }),
                        )
                        .separator()
                        .item(PopupMenuItem::new("删除主机…").on_click(move |_, _, cx| {
                            let _ = delete.update(cx, |this, cx| {
                                this.dialog = Some(Dialog::Delete(id));
                                this.error = None;
                                cx.notify();
                            });
                        }))
                    },
                ),
            )
    }

    fn entry(&self, h: &Host, layout: RowLayout, cx: &mut Context<Self>) -> AnyElement {
        let id = h.id;
        let selected = self.selected == Some(id);
        let (state, color) = self.state(h);
        let compact = layout != RowLayout::Wide;
        let label = if h.favorite { "取消收藏" } else { "收藏" };
        let favorite = Button::new(SharedString::from(format!("favorite-{id}")))
            .xsmall()
            .ghost()
            .w(px(FAVORITE_WIDTH))
            .flex_shrink_0()
            .accessibility_label(label)
            .tooltip(label)
            .child(icon(IconName::Star, 14.).text_color(c(if h.favorite {
                ACCENT_AMBER
            } else {
                TEXT_MUTED
            })))
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.favorite(id, cx);
            }));
        let name = row()
            .min_w_0()
            .child(dot(color))
            .child(title(h.name.clone()).truncate().min_w_0());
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
                .child(
                    row()
                        .child(favorite)
                        .child(name.flex_1())
                        .child(self.host_actions(id, RowLayout::Compact, cx)),
                )
                .child(muted(h.endpoint()).truncate())
                .child(
                    row()
                        .child(tag_list(h, 2).flex_1())
                        .child(muted(delay).text_size(px(11.))),
                );
        } else {
            entry = entry
                .items_center()
                .gap_2()
                .h(px(49.))
                .flex_shrink_0()
                .child(favorite)
                .child(
                    column()
                        .flex_1()
                        .gap_0p5()
                        .child(
                            name.when(layout == RowLayout::Stacked && !h.tags.is_empty(), |d| {
                                d.child(tag_list(h, 1).max_w(px(72.)))
                            }),
                        )
                        .when(layout == RowLayout::Compact && !h.tags.is_empty(), |d| {
                            d.child(tag_list(h, 1).pl(px(14.)))
                        })
                        .when(layout == RowLayout::Stacked, |d| {
                            d.child(
                                muted(h.endpoint())
                                    .text_size(px(11.))
                                    .pl(px(14.))
                                    .truncate(),
                            )
                        }),
                )
                .when(layout != RowLayout::Stacked, |d| {
                    d.child(muted(h.endpoint()).flex_1().min_w_0().truncate())
                })
                .when(!compact, |d| {
                    d.child(tag_list(h, 1).w(px(120.)).flex_shrink_0())
                })
                .child(muted(delay).w(px(70.)).text_size(px(11.)))
                .when(!compact, |d| {
                    d.child(muted(last_used(h)).w(px(74.)).text_size(px(11.)))
                })
                .child(self.host_actions(id, layout, cx));
        }
        entry.into_any_element()
    }

    fn details(&self, h: &Host, layout: InspectorLayout, cx: &mut Context<Self>) -> AnyElement {
        let (state, color) = self.state(h);
        let panel = layout
            .panel()
            .id("host-detail")
            .bg(c(BG_PANEL))
            .overflow_y_scroll()
            .p_3()
            .gap_3()
            .child(row().child(title("主机详情")).child(div().flex_1()).child(
                tool("hide-details", IconName::X, "关闭详情").on_click(cx.listener(
                    |this, _, _, cx| {
                        this.close_details(cx);
                    },
                )),
            ))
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
                    ),
            )
            .child(muted("SSH 服务"))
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
                ("上次连接", last_used(h)),
            ]))
            .child(muted("资料"))
            .child(info(&[
                ("主机分组", filters::group_label(&h.group).to_owned()),
                ("备注", h.notes.clone()),
            ]))
            .child(muted("标签"))
            .when(h.tags.is_empty(), |d| d.child(muted("暂无标签")))
            .when(!h.tags.is_empty(), |d| {
                d.child(row().flex_wrap().flex_shrink_0().gap_1p5().children(
                    h.tags.iter().enumerate().map(|(i, tag)| {
                        let tag = tag.clone();
                        chip(tag.clone())
                            .id(("detail-tag", i))
                            .tooltip(move |window, cx| {
                                gpui_component::tooltip::Tooltip::new(tag.clone()).build(window, cx)
                            })
                    }),
                ))
            });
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

fn tag_list(h: &Host, limit: usize) -> Stateful<Div> {
    let tags = h.tags.join("、");
    row()
        .id(SharedString::from(format!("host-tags-{}", h.id)))
        .gap_1()
        .min_w_0()
        .overflow_hidden()
        .children(
            h.tags
                .iter()
                .take(limit)
                .cloned()
                .map(|tag| chip(tag).min_w_0()),
        )
        .when(h.tags.len() > limit, |d| {
            d.child(
                muted(format!("+{}", h.tags.len() - limit))
                    .text_size(px(11.))
                    .flex_shrink_0(),
            )
        })
        .when(!tags.is_empty(), |d| {
            d.tooltip(move |window, cx| {
                gpui_component::tooltip::Tooltip::new(tags.clone()).build(window, cx)
            })
        })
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
