use super::*;
use crate::ui::{
    BadgeTone, control_inset_shadow, count_pill, icon_action_trigger, menu_danger_row,
    menu_divider, menu_item_row, menu_label, menu_panel, search_filter_input, status_badge,
    subtle_chip, surface_shadow,
};

const FAVORITE_WIDTH: f32 = 22.;
const HOST_SUBBAR_HEIGHT: f32 = 44.;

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
        if self == Self::Wide { 88. } else { 58. }
    }
}

impl HostsView {
    fn state(&self, h: &Host) -> (&'static str, BadgeTone, u32) {
        if self.connected(h) {
            ("已连接", BadgeTone::Green, ACCENT_GREEN)
        } else if self.delay(h).is_some() {
            ("可达", BadgeTone::Green, ACCENT_GREEN)
        } else if self.metrics_for(h).is_some_and(|m| m.data.is_some()) {
            ("在线", BadgeTone::Green, ACCENT_GREEN)
        } else if self
            .result(h)
            .is_some_and(|p| matches!(p.result, Some(Err(_))))
            || self.metrics_for(h).is_some_and(|m| m.error.is_some())
        {
            ("不可达", BadgeTone::Red, ACCENT_RED)
        } else if self.result(h).is_some() || self.metrics_for(h).is_some_and(|m| m.loading) {
            ("检测中", BadgeTone::Blue, ACCENT_BLUE)
        } else {
            ("未检测", BadgeTone::Neutral, TEXT_MUTED)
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
                vec![Category::All, Category::Favorites, Category::Recent],
            ),
            ("主机分组", groups.map(Category::Group).collect()),
            ("标签", tags.into_iter().map(Category::Tag).collect()),
        ]
    }

    fn choose_filter(&mut self, filter: Category, cx: &mut Context<Self>) {
        self.category = filter;
        self.selected = None;
        cx.notify();
    }

    fn sidebar(&self, layout: SidebarLayout, cx: &mut Context<Self>) -> AnyElement {
        let mut content = div()
            .w_full()
            .flex()
            .flex_col()
            .px_2p5()
            .py_3()
            .gap_4();

        for (heading, filters) in self.filters() {
            let is_library_section = matches!(filters.first(), Some(Category::All));
            let active_ssh = self.active.len();
            let mut section = div().w_full().flex().flex_col().gap_0p5().child(
                row()
                    .flex_shrink_0()
                    .h(px(26.))
                    .pl_2()
                    .pr_1p5()
                    .justify_between()
                    .child(
                        div()
                            .text_size(crate::theme::text_caption())
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(c(TEXT_MUTED))
                            .child(heading),
                    )
                    .when(is_library_section && active_ssh > 0, |d| {
                        d.child(status_badge(format!("{active_ssh} SSH"), BadgeTone::Green))
                    })
                    .when(matches!(filters.first(), Some(Category::Group(_))), |d| {
                        d.child(
                            icon_action_trigger("add-group", false)
                                .w(px(22.))
                                .h(px(22.))
                                .tooltip(tip("新建主机分组"))
                                .on_click(
                                    cx.listener(|this, _, w, cx| this.edit_group(None, w, cx)),
                                )
                                .child(icon(IconName::Plus, 13.)),
                        )
                    }),
            );
            if filters.is_empty() {
                section = section.child(
                    div()
                        .px_2()
                        .py_1p5()
                        .text_size(crate::theme::text_caption())
                        .text_color(c(TEXT_MUTED))
                        .child("在主机资料中添加标签"),
                );
            }
            for (i, filter) in filters.into_iter().enumerate() {
                let active = self.category == filter;
                let label = filter.name();
                let count = self.hosts.iter().filter(|h| filter.matches(h)).count();
                let glyph = match &filter {
                    Category::All => IconName::Server,
                    Category::Favorites => IconName::Star,
                    Category::Recent => IconName::Clock,
                    Category::Group(_) => IconName::Circle,
                    Category::Tag(_) => IconName::Hash,
                };
                section = section.child(
                    crate::ui::sidebar_selectable_row((heading, i), active)
                        .h(px(32.))
                        .pl_3()
                        .pr_2()
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .gap_2()
                        .text_size(crate::theme::text_ui())
                        .font_weight(if active {
                            FontWeight::MEDIUM
                        } else {
                            FontWeight::NORMAL
                        })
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
                                .text_color(c(if active { ACCENT_BLUE } else { TEXT_MUTED }))
                                .into_any_element()
                        })
                        .child(div().flex_1().min_w_0().truncate().child(label.clone()))
                        .tooltip(move |window, cx| {
                            gpui_component::tooltip::Tooltip::new(label.clone()).build(window, cx)
                        })
                        .when(count > 0, |d| d.child(count_pill(count, active)))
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
            content = content.child(section);
        }

        layout
            .panel()
            .id("host-library")
            .child(
                div()
                    .id("host-library-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(content),
            )
            .into_any_element()
    }

    fn category_picker(&self, compact: bool, cx: &mut Context<Self>) -> AnyElement {
        let view = cx.entity().downgrade();
        let filters: Vec<Category> = self
            .filters()
            .into_iter()
            .flat_map(|(_, list)| list)
            .collect();
        let current = self.category.clone();
        let trigger = compact_button("host-filter")
            .h(px(32.))
            .icon(IconName::PanelLeft)
            .tooltip(current.title())
            .when(!compact && current != Category::All, |button| {
                button.child(div().max_w(px(104.)).truncate().child(current.title()))
            });
        Popover::new("host-filter-popover")
            .anchor(Anchor::TopLeft)
            .appearance(false)
            .trigger(trigger)
            .content(move |_, _, cx| {
                let pop = cx.entity();
                menu_panel().min_w(px(180.)).child(
                    div()
                        .id("host-filter-list")
                        .max_h(px(340.))
                        .overflow_y_scroll()
                        .child(
                            div()
                                .w_full()
                                .flex()
                                .flex_col()
                                .gap(px(2.))
                                .children(filters.iter().enumerate().map(|(i, filter)| {
                                    let selected = *filter == current;
                                    let view = view.clone();
                                    let pop = pop.clone();
                                    let filter = filter.clone();
                                    menu_item_row(("host-filter-item", i), selected)
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .truncate()
                                                .child(filter.title()),
                                        )
                                        .when(selected, |d| {
                                            d.child(
                                                icon(IconName::Check, 13.)
                                                    .text_color(c(ACCENT_BLUE)),
                                            )
                                        })
                                        .on_click(move |_, w, cx| {
                                            pop.update(cx, |st, cx| st.dismiss(w, cx));
                                            let _ = view.update(cx, |this, cx| {
                                                this.choose_filter(filter.clone(), cx);
                                            });
                                        })
                                })),
                        ),
                )
            })
            .into_any_element()
    }

    fn toolbar(
        &self,
        available: f32,
        collapsed: bool,
        visible_count: usize,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        row()
            .w_full()
            .h(px(HOST_SUBBAR_HEIGHT))
            .px_4()
            .flex_shrink_0()
            .justify_between()
            .gap_3()
            .border_b_1()
            .border_color(c(BORDER_SUBTLE))
            .child(
                row()
                    .flex_1()
                    .min_w_0()
                    .gap_2p5()
                    .when(collapsed, |d| {
                        d.child(self.category_picker(available < 540., cx))
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .max_w(px(360.))
                            .child(search_filter_input(
                                "hosts-search-frame",
                                "hosts-search-clear",
                                &self.search,
                                window,
                                cx,
                            )),
                    )
                    .when(available >= 560., |d| {
                        d.child(
                            subtle_chip()
                                .child(self.category.title())
                                .child(
                                    div()
                                        .font_family("JetBrains Mono")
                                        .text_size(crate::theme::text_micro())
                                        .text_color(c(TEXT_MUTED))
                                        .child(visible_count.to_string()),
                                ),
                        )
                    }),
            )
            .child(
                compact_button("add-host")
                    .h(px(32.))
                    .px_3()
                    .icon(IconName::Plus)
                    .label("新建主机")
                    .on_click(cx.listener(|this, _, w, cx| this.new_host(w, cx))),
            )
    }

    fn matches_filters(&self, host: &Host, query: &str) -> bool {
        self.category.matches(host)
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
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let recent = self.category == Category::Recent;
        let selected = hosts.iter().copied().find(|h| Some(h.id) == self.selected);
        let stage_width = width - sidebar.map_or(0., |s| s.width);
        let available = stage_width - selected.map_or(0., |_| inspector.occupied_width());
        let layout = RowLayout::for_width(available);
        let compact = layout != RowLayout::Wide;
        let mut body = column().flex_1().h_full().overflow_hidden().child(
            self.toolbar(available, sidebar.is_none(), hosts.len(), window, cx),
        );
        if hosts.is_empty() {
            let empty = self.hosts.is_empty();
            let empty_group = matches!(&self.category, Category::Group(name)
                if !name.is_empty() && !self.hosts.iter().any(|h| &h.group == name));
            body = body.child(
                column()
                    .flex_1()
                    .justify_center()
                    .items_center()
                    .p_6()
                    .gap_3()
                    .child(
                        div()
                            .w(px(52.))
                            .h(px(52.))
                            .rounded(px(RADIUS_LG))
                            .bg(c(BG_PANEL))
                            .border_1()
                            .border_color(c(BORDER_SUBTLE))
                            .shadow(surface_shadow())
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon(IconName::Server, 24.).text_color(c(TEXT_SECONDARY))),
                    )
                    .child(
                        title(if empty_group {
                            "分组内还没有主机"
                        } else if empty {
                            "添加第一台 SSH 主机"
                        } else {
                            "没有匹配的主机"
                        })
                        .text_size(crate::theme::text_subtitle()),
                    )
                    .child(muted(if empty_group {
                        "新建主机，或在已有主机的资料中选择此分组。"
                    } else if empty {
                        "点击「新建主机」配置地址和登录方式。"
                    } else {
                        "尝试其他关键词或清除筛选条件。"
                    }))
                    .when(empty || empty_group, |d| {
                        d.child(
                            primary_button("empty-add-host")
                                .icon(IconName::Plus)
                                .label("新建主机")
                                .on_click(cx.listener(|this, _, w, cx| this.new_host(w, cx))),
                        )
                    })
                    .when(!empty && !empty_group, |d| {
                        d.child(
                            compact_button("clear-filters")
                                .label("清除筛选")
                                .on_click(cx.listener(|this, _, w, cx| this.reset(w, cx))),
                        )
                    }),
            );
        } else {
            let mut list_content = div()
                .w_full()
                .flex()
                .flex_col()
                .px_2p5()
                .py_2()
                .gap_1();
            body = body.child(
                row()
                    .text_size(crate::theme::text_micro())
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(c(TEXT_MUTED))
                    .px_5()
                    .h(px(32.))
                    .flex_shrink_0()
                    .border_b_1()
                    .border_color(c(BORDER_SUBTLE))
                    .child(div().w(px(FAVORITE_WIDTH)).flex_shrink_0())
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .whitespace_nowrap()
                            .truncate()
                            .child("名称"),
                    )
                    .when(layout != RowLayout::Stacked, |d| {
                        d.child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .whitespace_nowrap()
                                .truncate()
                                .child("地址"),
                        )
                    })
                    .when(!compact, |d| {
                        d.child(
                            div()
                                .w(gpui::rems(8.0))
                                .flex_shrink_0()
                                .whitespace_nowrap()
                                .truncate()
                                .child("标签"),
                        )
                    })
                    .child(
                        div()
                            .w(gpui::rems(6.75))
                            .flex_shrink_0()
                            .whitespace_nowrap()
                            .truncate()
                            .child("状态 / 延迟"),
                    )
                    .when(!compact, |d| {
                        d.child(
                            div()
                                .w(gpui::rems(5.75))
                                .flex_shrink_0()
                                .whitespace_nowrap()
                                .truncate()
                                .child("上次连接"),
                        )
                    })
                    .child(
                        div()
                            .w(px(layout.actions_width()))
                            .flex_shrink_0()
                            .whitespace_nowrap()
                            .truncate()
                            .child("操作"),
                    ),
            );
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
                    list_content = list_content.child(self.group_header(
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
                list_content = list_content.child(
                    column()
                        .flex_shrink_0()
                        .gap_1()
                        .children(section.iter().map(|h| self.entry(h, layout, cx))),
                );
            }
            body = body.child(
                div()
                    .id("host-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(list_content),
            );
        }
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .overflow_hidden()
            .when_some(sidebar, |d, layout| d.child(self.sidebar(layout, cx)))
            .child(
                crate::ui::stage_island_row(sidebar.is_some())
                    .child(
                        crate::ui::island_frame(BG_CANVAS)
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .child(body),
                    )
                    .when_some(selected, |d, host| {
                        d.child(self.details(host, inspector, cx))
                    }),
            )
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
                    .text_size(crate::theme::text_caption())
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

    fn host_actions(
        &self,
        id: Uuid,
        layout: RowLayout,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let compact = layout != RowLayout::Wide;
        let view = cx.entity().downgrade();
        row()
            .id(SharedString::from(format!("host-actions-{id}")))
            .gap_1()
            .flex_shrink_0()
            .w(px(layout.actions_width()))
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(
                icon_action_trigger(SharedString::from(format!("connect-{id}")), false)
                    .w(px(26.))
                    .h(px(26.))
                    .tooltip(tip("打开终端"))
                    .on_click(cx.listener(move |this, _, _, cx| this.connect(id, None, cx)))
                    .child(icon(IconName::Terminal, 14.)),
            )
            .when(!compact, |d| {
                d.child(
                    icon_action_trigger(SharedString::from(format!("edit-{id}")), false)
                        .w(px(26.))
                        .h(px(26.))
                        .tooltip(tip("编辑主机"))
                        .on_click(cx.listener(move |this, _, w, cx| this.edit(id, false, w, cx)))
                        .child(icon(IconName::Pencil, 13.5)),
                )
            })
            .child(
                Popover::new(SharedString::from(format!("host-more-pop-{id}")))
                    .anchor(Anchor::TopRight)
                    .appearance(false)
                    .trigger(
                        Button::new(SharedString::from(format!("more-{id}")))
                            .xsmall()
                            .ghost()
                            .w(px(26.))
                            .h(px(26.))
                            .rounded(px(RADIUS_MD))
                            .icon(IconName::Ellipsis)
                            .tooltip("更多操作"),
                    )
                    .content(move |_, _, cx| {
                        let pop = cx.entity();
                        let edit_view = view.clone();
                        let edit_pop = pop.clone();
                        let dup_view = view.clone();
                        let dup_pop = pop.clone();
                        let del_view = view.clone();
                        let del_pop = pop.clone();
                        menu_panel()
                            .min_w(px(152.))
                            .when(compact, |m| {
                                m.child(
                                    menu_item_row(
                                        SharedString::from(format!("host-menu-edit-{id}")),
                                        false,
                                    )
                                    .child(menu_label(IconName::Pencil, TEXT_SECONDARY, "编辑主机"))
                                    .on_click(move |_, w, cx| {
                                        edit_pop.update(cx, |st, cx| st.dismiss(w, cx));
                                        let _ = edit_view
                                            .update(cx, |this, cx| this.edit(id, false, w, cx));
                                    }),
                                )
                            })
                            .child(
                                menu_item_row(
                                    SharedString::from(format!("host-menu-dup-{id}")),
                                    false,
                                )
                                .child(menu_label(IconName::Copy, TEXT_SECONDARY, "复制主机"))
                                .on_click(move |_, w, cx| {
                                    dup_pop.update(cx, |st, cx| st.dismiss(w, cx));
                                    let _ = dup_view
                                        .update(cx, |this, cx| this.edit(id, true, w, cx));
                                }),
                            )
                            .child(menu_divider())
                            .child(
                                menu_danger_row(SharedString::from(format!("host-menu-del-{id}")))
                                    .child(menu_label(IconName::Trash, ACCENT_RED, "删除主机"))
                                    .on_click(move |_, w, cx| {
                                        del_pop.update(cx, |st, cx| st.dismiss(w, cx));
                                        let _ = del_view.update(cx, |this, cx| {
                                            this.dialog = Some(Dialog::Delete(id));
                                            this.error = None;
                                            cx.notify();
                                        });
                                    }),
                            )
                    }),
            )
    }

    fn entry(&self, h: &Host, layout: RowLayout, cx: &mut Context<Self>) -> AnyElement {
        let id = h.id;
        let selected = self.selected == Some(id);
        let (state_text, tone, color) = self.state(h);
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
            .child(
                title(h.name.clone())
                    .text_size(crate::theme::text_ui())
                    .truncate()
                    .min_w_0(),
            );
        let delay = self
            .delay(h)
            .map(|d| format!("{} ms", d.as_millis()))
            .unwrap_or_else(|| state_text.into());
        let failure = self
            .result(h)
            .and_then(|probe| probe.result.as_ref()?.as_ref().err());
        let status = div()
            .id(SharedString::from(format!("host-status-{id}")))
            .w(gpui::rems(6.75))
            .flex_shrink_0()
            .flex()
            .items_center()
            .child(status_badge(delay, tone))
            .when_some(failure, |label, error| {
                let error = error.clone();
                label.tooltip(move |window, cx| {
                    gpui_component::tooltip::Tooltip::new(error.clone()).build(window, cx)
                })
            });
        div()
            .id(SharedString::from(format!("host-{id}")))
            .min_w_0()
            .flex()
            .rounded(px(RADIUS_MD))
            .border_1()
            .border_color(gpui::transparent_black())
            .cursor_pointer()
            .px_2p5()
            .when(selected, |d| {
                d.bg(c(BG_ACTIVE))
                    .border_color(c(BORDER_STRONG))
                    .shadow(control_inset_shadow())
            })
            .when(!selected, |d| d.hover(|s| s.bg(c(BG_HOVER))))
            .on_click(cx.listener(move |this, e: &ClickEvent, _, cx| {
                let changed = this.selected != Some(id);
                let uncollected = !this.metrics.contains_key(&id);
                this.selected = Some(id);
                this.error = None;
                if changed || uncollected {
                    this.maybe_auto_fetch_metrics(id, cx);
                }
                if changed {
                    this.sync_metrics_poll_for_selection(cx);
                }
                if e.click_count() == 2 {
                    this.connect(id, None, cx);
                }
                cx.notify();
            }))
            .items_center()
            .gap_2()
            .h(px(46.))
            .flex_shrink_0()
            .child(favorite)
            .child(
                column()
                    .flex_1()
                    .gap_0p5()
                    .child(
                        name.when(layout == RowLayout::Stacked && !h.tags.is_empty(), |d| {
                            d.child(tag_list(h).max_w(px(72.)))
                        }),
                    )
                    .when(layout == RowLayout::Compact && !h.tags.is_empty(), |d| {
                        d.child(tag_list(h).pl(px(14.)))
                    })
                    .when(layout == RowLayout::Stacked, |d| {
                        d.child(
                            muted(h.endpoint())
                                .font_family("JetBrains Mono")
                                .text_size(crate::theme::text_caption())
                                .pl(px(14.))
                                .truncate(),
                        )
                    }),
            )
            .when(layout != RowLayout::Stacked, |d| {
                d.child(
                    muted(h.endpoint())
                        .font_family("JetBrains Mono")
                        .text_size(crate::theme::text_caption())
                        .flex_1()
                        .min_w_0()
                        .truncate(),
                )
            })
            .when(!compact, |d| {
                d.child(tag_list(h).w(gpui::rems(8.0)).flex_shrink_0())
            })
            .child(status)
            .when(!compact, |d| {
                d.child(
                    div()
                        .w(gpui::rems(5.75))
                        .flex_shrink_0()
                        .truncate()
                        .text_size(crate::theme::text_caption())
                        .text_color(c(TEXT_MUTED))
                        .child(last_used(h)),
                )
            })
            .child(self.host_actions(id, layout, cx))
            .into_any_element()
    }

    fn details(&self, h: &Host, layout: InspectorLayout, cx: &mut Context<Self>) -> AnyElement {
        let header = row()
            .h(px(HOST_SUBBAR_HEIGHT))
            .px_4()
            .flex_shrink_0()
            .justify_between()
            .border_b_1()
            .border_color(c(BORDER_SUBTLE))
            .child(
                title("主机详情")
                    .text_size(crate::theme::text_ui())
                    .text_color(c(TEXT_PRIMARY)),
            )
            .child(
                tool("hide-details", IconName::X, "关闭详情").on_click(cx.listener(
                    |this, _, _, cx| {
                        this.close_details(cx);
                    },
                )),
            );

        let body = div()
            .w_full()
            .flex()
            .flex_col()
            .p_3()
            .gap_2p5()
            .child(self.render_metrics_dashboard(h, layout.width, cx));

        layout
            .panel(BG_PANEL)
            .id("host-detail")
            .child(header)
            .child(
                div()
                    .id("host-detail-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(body),
            )
            .into_any_element()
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

fn tag_list(h: &Host) -> Stateful<Div> {
    let tags = h.tags.join("、");
    row()
        .id(SharedString::from(format!("host-tags-{}", h.id)))
        .gap_1()
        .min_w_0()
        .overflow_hidden()
        .children(
            h.tags
                .iter()
                .take(1)
                .cloned()
                .map(|tag| chip(tag).min_w_0()),
        )
        .when(h.tags.len() > 1, |d| {
            d.child(
                muted(format!("+{}", h.tags.len() - 1))
                    .text_size(crate::theme::text_caption())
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
