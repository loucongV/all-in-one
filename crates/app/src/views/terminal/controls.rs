use super::super::modals::{form_input, modal_backdrop, modal_shadow};
use super::*;

struct DragTab(TabId, String);
impl Render for DragTab {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_3()
            .py_1()
            .rounded_md()
            .bg(c(BG_ACTIVE))
            .text_size(crate::theme::text_ui()).line_height(crate::theme::lh_ui())
            .text_color(c(TEXT_PRIMARY))
            .child(self.1.clone())
    }
}

pub(super) fn tool(id: impl Into<ElementId>, symbol: IconName, label: &'static str) -> Button {
    Button::new(id)
        .xsmall()
        .ghost()
        .icon(symbol)
        .accessibility_label(label)
        .tooltip(label)
}

pub(super) fn menu_item(
    view: &WeakEntity<TerminalView>,
    label: impl Into<SharedString>,
    action: impl Fn(&mut TerminalView, &mut Window, &mut Context<TerminalView>) + 'static,
) -> PopupMenuItem {
    let view = view.clone();
    PopupMenuItem::new(label).on_click(move |_, window, cx| {
        let _ = view.update(cx, |this, cx| action(this, window, cx));
    })
}

impl TerminalView {
    pub(super) fn toolbar(&self, _window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let view = cx.entity().downgrade();
        let zoomed = self.workspace.tab().is_some_and(|tab| tab.zoom);
        let multiple = self
            .workspace
            .tab()
            .is_some_and(|tab| matches!(tab.layout, Layout::Split { .. }));
        let tabs = div()
            .id("terminal-tabs")
            .flex()
            .flex_1()
            .min_w_0()
            .overflow_x_scroll()
            .track_scroll(&self.tab_scroll)
            .items_center()
            .gap_1()
            .children(self.workspace.tabs.iter().map(|tab| {
                let id = tab.id;
                let pane_id = tab.active;
                let active = self.workspace.active == Some(id);
                let pane = &self.workspace.panes[&pane_id];
                let name = tab
                    .name
                    .clone()
                    .unwrap_or_else(|| pane.launch.target.label());
                let panes = tab.layout.ids();
                let dot = if !pane.running() {
                    TEXT_MUTED
                } else if pane.launch.target.host().is_some() && pane.connected_since.is_none() {
                    ACCENT_AMBER
                } else if !active && panes.iter().any(|id| self.workspace.panes[id].unread) {
                    TEXT_PRIMARY
                } else {
                    ACCENT_GREEN
                };
                let tab_view = cx.entity().downgrade();
                div()
                    .id(("terminal-tab", id))
                    .h(px(24.))
                    .flex_shrink_0()
                    .max_w(px(196.))
                    .flex()
                    .items_center()
                    .rounded(px(crate::theme::RADIUS_SM))
                    .pl_2p5()
                    .pr_1p5()
                    .gap_1p5()
                    .font_family("JetBrains Mono")
                    .text_size(crate::theme::text_caption())
                    .when(active, |d| {
                        d.bg(c(BG_ACTIVE))
                            .border_1()
                            .border_color(c(BORDER_SUBTLE))
                            .shadow(crate::ui::control_inset_shadow())
                    })
                    .when(!active, |d| {
                        d.border_1()
                            .border_color(gpui::transparent_black())
                            .hover(|d| d.bg(c(BG_HOVER)).text_color(c(TEXT_PRIMARY)))
                    })
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                            this.workspace.focus(pane_id);
                            this.focus_grid(window, cx);
                            if ev.click_count == 2 {
                                this.rename_tab(id, window, cx);
                            }
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Middle,
                        cx.listener(move |this, _, window, cx| this.close_tab(id, window, cx)),
                    )
                    .on_drag(DragTab(id, name.clone()), |drag, _, _, cx| {
                        cx.new(|_| DragTab(drag.0, drag.1.clone()))
                    })
                    .on_drop(cx.listener(move |this, drag: &DragTab, _, cx| {
                        this.workspace.reorder(drag.0, id);
                        cx.notify();
                    }))
                    .child(div().size(px(6.)).flex_shrink_0().rounded_full().bg(c(dot)))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_color(c(if active { TEXT_PRIMARY } else { TEXT_SECONDARY }))
                            .child(name),
                    )
                    .when(panes.len() > 1, |d| {
                        d.child(
                            div()
                                .text_color(c(TEXT_MUTED))
                                .child(panes.len().to_string()),
                        )
                    })
                    .child(
                        div()
                            .id(("close-terminal-tab", id))
                            .size(px(16.))
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .hover(|d| d.bg(c(BG_HOVER)))
                            .child(icon(IconName::X, 11.).text_color(c(TEXT_MUTED)))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.close_tab(id, window, cx);
                                }),
                            ),
                    )
                    .context_menu(move |menu, _, _| {
                        menu.item(menu_item(&tab_view, "重命名", move |this, w, cx| {
                            this.rename_tab(id, w, cx)
                        }))
                        .item(menu_item(&tab_view, "复制终端", move |this, w, cx| {
                            this.workspace.focus(pane_id);
                            this.duplicate(None, w, cx);
                        }))
                        .item(menu_item(&tab_view, "搜索输出   Ctrl+Shift+F", move |this, w, cx| {
                            this.workspace.focus(pane_id);
                            this.open_search(w, cx);
                        }))
                        .item(menu_item(&tab_view, "左右分屏   Ctrl+Shift+D", move |this, w, cx| {
                            this.workspace.focus(pane_id);
                            this.duplicate(Some(Axis::Horizontal), w, cx);
                        }))
                        .item(menu_item(&tab_view, "上下分屏   Ctrl+Shift+E", move |this, w, cx| {
                            this.workspace.focus(pane_id);
                            this.duplicate(Some(Axis::Vertical), w, cx);
                        }))
                        .separator()
                        .item(menu_item(&tab_view, "关闭标签", move |this, w, cx| {
                            this.close_tab(id, w, cx)
                        }))
                        .item(menu_item(
                            &tab_view,
                            "关闭其他标签",
                            move |this, w, cx| this.close_others(id, false, w, cx),
                        ))
                        .item(menu_item(
                            &tab_view,
                            "关闭右侧标签",
                            move |this, w, cx| this.close_others(id, true, w, cx),
                        ))
                    })
            }));
        // Leave background transparent inside `island_surface()` so GPUI's rectangular
        // `overflow_hidden` never leaks square gray corners over the island's rounded top edge.
        let is_docked = self.dock_launch.is_some();
        let bar_height = if is_docked { 36.0 } else { SUBBAR_HEIGHT };
        div()
            .w_full()
            .h(px(bar_height))
            .when(is_docked, |d| {
                d.rounded_t(px(crate::theme::RADIUS_LG - 1.0))
                    .bg(c(crate::theme::BG_CODE_HEADER))
            })
            .border_b_1()
            .border_color(c(BORDER_SUBTLE))
            .flex_shrink_0()
            .flex()
            .items_center()
            .px_2p5()
            .gap_1()
            .child(tabs)
            .child(
                tool("tty-new", IconName::Plus, "新建终端（本地或 SSH 主机）").dropdown_menu(
                    move |mut menu, _, cx| {
                        let local_choices = view
                            .upgrade()
                            .map(|v| super::local_terminal_choices(&v.read(cx).profiles))
                            .unwrap_or_else(|| vec![("本地终端".to_string(), None)]);
                        let has_wsl = local_choices.len() > 1;
                        for (label, shell) in local_choices {
                            menu = menu.item(
                                menu_item(&view, label, move |this, w, cx| {
                                    this.new_tab(shell.clone(), w, cx)
                                })
                                .icon(IconName::Terminal),
                            );
                        }
                        if has_wsl {
                            menu = menu.separator();
                        }
                        menu.item(
                            menu_item(&view, "连接 SSH 主机...", |this, w, cx| {
                                this.open_host_picker(w, cx)
                            })
                            .icon(IconName::Server),
                        )
                        .min_w(px(196.))
                    },
                ),
            )
            .when(self.workspace.tab().is_some() && multiple, |d| {
                d.child(div().h(px(14.)).w(px(1.)).mx_1().bg(c(BORDER_SUBTLE)))
                    .child(
                        tool(
                            "tty-zoom",
                            if zoomed {
                                IconName::Shrink
                            } else {
                                IconName::Expand
                            },
                            "最大化或还原面板",
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.zoom(cx))),
                    )
            })
            .when(self.dock_launch.is_none(), |d| {
                let ai_open = self.ai_split_open;
                d.child(div().h(px(14.)).w(px(1.)).mx_1().bg(c(BORDER_SUBTLE)))
                    .child(
                        crate::ui::icon_action_trigger("tty-ai-split", ai_open)
                            .when(ai_open, |b| b.bg(c(ACCENT_BLUE_BG)))
                            .tooltip(tip("右侧 AI 排查助手 (Alt+7)"))
                            .on_click(cx.listener(|_, _, _, cx| {
                                cx.emit(TerminalEvent::ToggleAiSplit);
                            }))
                            .child(icon(IconName::Sparkles, 14.0).text_color(c(if ai_open {
                                ACCENT_BLUE
                            } else {
                                TEXT_SECONDARY
                            }))),
                    )
            })
            .when(self.dock_launch.is_some(), |d| {
                let (side_icon, side_tip, close_icon) = match self.dock_side {
                    aio_workbench::TerminalDockSide::Bottom => (
                        IconName::PanelRight,
                        "切换到左右分栏",
                        IconName::PanelBottomClose,
                    ),
                    aio_workbench::TerminalDockSide::Right => (
                        IconName::PanelBottom,
                        "切换到底部分栏",
                        IconName::PanelRightClose,
                    ),
                };
                let (max_icon, max_tip) = if self.dock_maximized {
                    (IconName::Minimize2, "还原终端并恢复对话区")
                } else {
                    (IconName::Maximize2, "最大化终端（隐藏对话区）")
                };
                d.child(div().h(px(14.)).w(px(1.)).mx_1().bg(c(BORDER_SUBTLE)))
                    .child(
                        tool("tty-dock-side", side_icon, side_tip).on_click(
                            cx.listener(|_, _, _, cx| cx.emit(TerminalEvent::ToggleDockSide)),
                        ),
                    )
                    .child(
                        tool("tty-expand", max_icon, max_tip).on_click(
                            cx.listener(|_, _, _, cx| cx.emit(TerminalEvent::ToggleDockMaximize)),
                        ),
                    )
                    .child(
                        tool("tty-hide", close_icon, "收起终端，保留进程")
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(TerminalEvent::Hide))),
                    )
            })
            .into_any_element()
    }

    fn close_others(
        &mut self,
        id: TabId,
        right: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self.workspace.tabs.iter().position(|tab| tab.id == id) else {
            return;
        };
        let ids = self
            .workspace
            .tabs
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != index && (!right || *i > index))
            .flat_map(|(_, tab)| tab.layout.ids())
            .collect();
        self.close_panes(ids, window, cx);
    }

    pub(super) fn search_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        div()
            .flex()
            .items_center()
            .bg(c(BG_PANEL))
            .px_3()
            .py_1()
            .gap_1()
            .flex_shrink_0()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(form_input(&self.search, false)),
            )
            .child(
                tool("tty-prev", IconName::ArrowUp, "上一个 · Shift+Enter")
                    .on_click(cx.listener(|this, _, _, cx| this.find(true, cx))),
            )
            .child(
                tool("tty-next", IconName::ArrowDown, "下一个 · Enter")
                    .on_click(cx.listener(|this, _, _, cx| this.find(false, cx))),
            )
            .child(
                tool("tty-cancel-search", IconName::X, "关闭搜索")
                    .on_click(cx.listener(|this, _, w, cx| this.focus_grid(w, cx))),
            )
            .into_any_element()
    }

    pub(super) fn render_dialog(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(dialog) = self.dialog.as_ref() else {
            return div().into_any_element();
        };
        if matches!(dialog, Dialog::PickHost) {
            return self.render_host_picker_dialog(cx);
        }
        let (title, body, label) = match dialog {
            Dialog::PickHost => return self.render_host_picker_dialog(cx),
            Dialog::Rename(_) => (
                "重命名终端",
                form_input(&self.rename, false).into_any_element(),
                "确定",
            ),
            Dialog::Close(ids) => (
                "关闭终端？",
                div()
                    .child(format!(
                        "将关闭 {} 个终端，正在运行的程序可能会中断。",
                        ids.len()
                    ))
                    .when(self.files.has_unfinished(ids, cx), |d| {
                        d.child(div().mt_2().text_color(c(ACCENT_AMBER)).child(
                            "有未保存的编辑或未完成的文件操作，关闭会丢失草稿并可能中断传输。",
                        ))
                    })
                    .into_any_element(),
                "关闭终端",
            ),
            Dialog::RemoteCommand(id, command) => (
                "填入远程终端？",
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        self.workspace
                            .panes
                            .get(id)
                            .map(|pane| {
                                format!("#{id}   {}", pane.launch.target.environment_label())
                            })
                            .unwrap_or_default(),
                    )
                    .child(
                        div()
                            .id("ssh-review")
                            .max_h(px(170.))
                            .overflow_y_scroll()
                            .p_2()
                            .bg(c(BG_CANVAS))
                            .child(command.clone()),
                    )
                    .child("请确认目标和命令。填入后按回车执行。")
                    .into_any_element(),
                "仅填入",
            ),
            Dialog::Paste(_, text) => (
                "确认粘贴多行内容？",
                div()
                    .child(format!(
                        "共 {} 行，Shell 可能立即执行这些命令。",
                        text.lines().count()
                    ))
                    .child(
                        div().truncate().text_color(c(TEXT_MUTED)).child(
                            text.lines()
                                .next()
                                .unwrap_or_default()
                                .chars()
                                .take(100)
                                .collect::<String>(),
                        ),
                    )
                    .into_any_element(),
                "粘贴",
            ),
        };
        modal_backdrop("tty-dialog-backdrop")
            .child(
                div()
                    .w(px(400.))
                    .max_w_full()
                    .bg(c(BG_PANEL))
                    .border_1()
                    .border_color(c(BORDER_STRONG))
                    .rounded_lg()
                    .shadow(modal_shadow())
                    .p_3()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(crate::theme::text_ui()).line_height(crate::theme::lh_ui())
                            .child(title),
                    )
                    .child(body)
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap_2()
                            .child(
                                action_button("tty-cancel")
                                    .label("取消")
                                    .on_click(cx.listener(|this, _, w, cx| this.focus_grid(w, cx))),
                            )
                            .child(
                                action_button("tty-accept")
                                    .primary()
                                    .when(matches!(self.dialog, Some(Dialog::Close(_))), |button| {
                                        button.danger()
                                    })
                                    .label(label)
                                    .on_click(cx.listener(|this, _, w, cx| this.accept(w, cx))),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn render_host_picker_dialog(&self, cx: &mut Context<Self>) -> AnyElement {
        let filtered: Vec<Host> = self.filtered_hosts(cx).into_iter().cloned().collect();
        let selected = self.host_selection.clamped(filtered.len());
        let has_any = !self.hosts.is_empty();

        modal_backdrop("tty-host-picker-backdrop")
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, w, cx| this.focus_grid(w, cx)),
            )
            .child(
                div()
                    .w(px(ModalSize::Md.width_px()))
                    .max_w_full()
                    .max_h(px(460.0))
                    .bg(c(BG_PANEL))
                    .border_1()
                    .border_color(c(BORDER_STRONG))
                    .rounded(px(10.0))
                    .shadow(modal_shadow())
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .px_3p5()
                            .py_2p5()
                            .border_b_1()
                            .border_color(c(BORDER_SUBTLE))
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        icon(IconName::Server, 14.0).text_color(c(ACCENT_BLUE)),
                                    )
                                    .child(
                                        div()
                                            .text_size(crate::theme::text_ui()).line_height(crate::theme::lh_ui())
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(c(TEXT_PRIMARY))
                                            .child("连接 SSH 主机"),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .px_3()
                            .py_2()
                            .border_b_1()
                            .border_color(c(BORDER_SUBTLE))
                            .child(form_input(&self.host_filter, false)),
                    )
                    .child(
                        div()
                            .id("tty-host-picker-list")
                            .track_scroll(self.host_selection.scroll_handle())
                            .flex_1()
                            .min_h(px(160.0))
                            .max_h(px(320.0))
                            .overflow_y_scroll()
                            .p_1p5()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .when(filtered.is_empty(), |d| {
                                d.child(
                                    div()
                                        .py_8()
                                        .text_center()
                                        .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                                        .text_color(c(TEXT_MUTED))
                                        .child(if has_any {
                                            "未找到匹配的 SSH 主机"
                                        } else {
                                            "暂无已保存的 SSH 主机，请先在左侧「主机」页添加"
                                        }),
                                )
                            })
                            .children(filtered.into_iter().enumerate().map(|(ix, host)| {
                                let is_sel = ix == selected;
                                let target = host.clone();
                                let group_badge =
                                    (!host.group.is_empty()).then(|| host.group.clone());
                                div()
                                    .id(("tty-pick-host", ix))
                                    .h(px(34.0))
                                    .flex_shrink_0()
                                    .px_2p5()
                                    .rounded_md()
                                    .cursor_pointer()
                                    .bg(if is_sel { c(BG_ACTIVE) } else { c(BG_PANEL) })
                                    .hover(|s| {
                                        s.bg(if is_sel { c(BG_ACTIVE) } else { c(BG_HOVER) })
                                    })
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_3()
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.dialog = None;
                                        this.open_ssh_host(target.clone(), window, cx);
                                    }))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .flex()
                                            .items_center()
                                            .gap_2()
                                            .child(
                                                icon(IconName::Server, 13.0).text_color(
                                                    if is_sel {
                                                        c(ACCENT_BLUE)
                                                    } else {
                                                        c(TEXT_SECONDARY)
                                                    },
                                                ),
                                            )
                                            .child(
                                                div()
                                                    .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(c(TEXT_PRIMARY))
                                                    .truncate()
                                                    .child(host.name.clone()),
                                            )
                                            .child(
                                                div()
                                                    .text_size(crate::theme::text_caption())
                                                    .text_color(c(TEXT_MUTED))
                                                    .truncate()
                                                    .child(host.endpoint()),
                                            ),
                                    )
                                    .when_some(group_badge, |d, grp| {
                                        d.child(
                                            div()
                                                .flex_shrink_0()
                                                .px_1p5()
                                                .py(px(1.0))
                                                .rounded_sm()
                                                .bg(c(BG_CARD))
                                                .text_size(crate::theme::text_micro())
                                                .text_color(c(TEXT_SECONDARY))
                                                .child(grp),
                                        )
                                    })
                            })),
                    ),
            )
            .into_any_element()
    }
}
