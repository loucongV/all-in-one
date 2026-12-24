use super::super::controls;
use super::*;
use gpui_component::{
    Disableable, Placement,
    input::{Input, Textarea},
};
use std::ops::Range;

fn tool(id: impl Into<ElementId>, symbol: IconName, label: &'static str) -> Button {
    controls::tool(id, symbol, label).tooltip_placement(Placement::Bottom)
}

impl FileLayout {
    fn compact(self) -> bool {
        self.width < 740.
    }
    fn show_mode(self) -> bool {
        self.width >= 515.
    }
    fn show_modified(self) -> bool {
        self.width >= 445.
    }
}

fn row() -> Div {
    div().flex().items_center().min_w_0().gap_2()
}

fn size_label(bytes: u64) -> String {
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut n = bytes as f64;
    for suffix in ["KiB", "MiB", "GiB", "TiB"] {
        n /= 1024.;
        if n < 1024. || suffix == "TiB" {
            return format!("{n:.1} {suffix}");
        }
    }
    unreachable!()
}

fn parent_path(path: &str) -> &str {
    path.trim_end_matches('/')
        .rsplit_once('/')
        .map(|(parent, _)| parent)
        .filter(|p| !p.is_empty())
        .unwrap_or("/")
}

fn breadcrumbs(path: &str) -> Vec<(&str, &str)> {
    let mut parts = vec![("/", "/")];
    let mut start = 1;
    for part in path.split('/').skip(1) {
        let end = start + part.len();
        if !part.is_empty() {
            parts.push((part, &path[..end]));
        }
        start = end + 1;
    }
    parts
}

impl FilePanel {
    fn open_entry(&mut self, entry: &Entry, w: &mut Window, cx: &mut Context<Self>) {
        if self.form.is_some() || self.busy {
            return;
        }
        let Ok(path) = sftp::child_path(self.path(), &entry.name) else {
            return;
        };
        match entry.kind {
            Kind::Directory | Kind::Link => self.browse(path, w, cx),
            Kind::File => self.request(Request::Preview(path), w, cx),
            Kind::Other => {
                self.error = Some("特殊文件请使用终端查看".into());
                cx.notify();
            }
        }
    }

    fn navigation(&self, cx: &mut Context<Self>) -> AnyElement {
        let path = self.path().to_owned();
        let parent = parent_path(&path).to_owned();
        let crumbs = breadcrumbs(&path);
        // Keep the path editor and current directory reachable at the minimum window width.
        let room = self.layout.width - if self.layout.compact() { 175. } else { 500. };
        let depth = if room < 410. {
            1
        } else if room < 585. {
            2
        } else {
            3
        };
        let ready = self.endpoint.is_some() && !self.busy;
        row()
            .flex_1()
            .gap_1()
            .child(
                tool("sftp-up", IconName::ArrowUp, "上一级")
                    .disabled(!ready || self.directory.is_none() || path == "/")
                    .on_click(
                        cx.listener(move |this, _, w, cx| this.browse(parent.clone(), w, cx)),
                    ),
            )
            .child(
                row()
                    .flex_1()
                    .gap_0p5()
                    .overflow_hidden()
                    .children(
                        crumbs
                            .iter()
                            .enumerate()
                            .filter(|(index, _)| *index == 0 || *index + depth >= crumbs.len())
                            .map(|(index, (label, dir))| {
                                let dest = dir.to_string();
                                let separator = index > 0;
                                row()
                                    .flex_shrink_0()
                                    .gap_0p5()
                                    .when(separator, |d| {
                                        d.child(
                                            icon(IconName::ChevronRight, 11.)
                                                .text_color(c(TEXT_MUTED)),
                                        )
                                    })
                                    .when(index > 1 && index + depth == crumbs.len(), |d| {
                                        d.child("…")
                                    })
                                    .child(
                                        Button::new(("sftp-part", index))
                                            .ghost()
                                            .xsmall()
                                            .max_w(px((room - 76.).clamp(80., 155.)))
                                            .label(label.to_string())
                                            .tooltip(dest.clone())
                                            .tooltip_placement(Placement::Bottom)
                                            .disabled(!ready)
                                            .on_click(cx.listener(move |this, _, w, cx| {
                                                this.browse(dest.clone(), w, cx)
                                            })),
                                    )
                            }),
                    )
                    .child(
                        tool("sftp-path", IconName::PenLine, "输入目录路径")
                            .disabled(!ready)
                            .on_click(
                                cx.listener(|this, _, w, cx| this.show_form(Form::Path, w, cx)),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn actions(&self, cx: &mut Context<Self>) -> AnyElement {
        let ready = self.endpoint.is_some() && !self.busy;
        let has_directory = ready && self.directory.is_some();
        let chosen = self
            .selected
            .as_ref()
            .and_then(|name| {
                self.directory
                    .as_ref()?
                    .entries
                    .iter()
                    .find(|e| e.name == *name && e.kind == Kind::File)
            })
            .map(|e| e.name.clone());
        row()
            .gap_1()
            .when(self.layout.compact(), |d| {
                d.px_3().h(px(33.)).flex_shrink_0().bg(c(BG_PANEL))
            })
            .child(
                row()
                    .when(self.layout.compact(), |d| d.flex_1())
                    .when(!self.layout.compact(), |d| d.w(px(166.)))
                    .h(px(25.))
                    .px_2()
                    .rounded_md()
                    .bg(c(BG_INPUT))
                    .gap_1()
                    .child(icon(IconName::Search, 13.).text_color(c(TEXT_MUTED)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Input::new(&self.filter).small().appearance(false)),
                    ),
            )
            .child(
                tool(
                    "sftp-follow",
                    IconName::Link2,
                    match (self.follow, &self.terminal_dir) {
                        (false, _) => "跟随终端目录",
                        (true, None) => "等待终端提供当前目录，点击停止跟随",
                        (true, Some(_)) => "停止跟随终端目录",
                    },
                )
                .when(self.follow, |b| b.primary())
                .disabled(!ready)
                .on_click(cx.listener(|this, _, w, cx| {
                    this.follow = !this.follow;
                    this.reload |= this.follow && this.terminal_dir.is_some();
                    this.sync(w, cx);
                    cx.notify();
                })),
            )
            .child(
                tool("sftp-mkdir", IconName::FolderPlus, "新建文件夹")
                    .disabled(!has_directory)
                    .on_click(cx.listener(|this, _, w, cx| this.show_form(Form::Folder, w, cx))),
            )
            .child(
                tool("sftp-upload", IconName::Upload, "上传文件，也可拖放到列表")
                    .disabled(!has_directory)
                    .on_click(cx.listener(|this, _, w, cx| this.pick_upload(w, cx))),
            )
            .child(
                tool("sftp-download", IconName::Download, "下载所选文件")
                    .disabled(!has_directory || chosen.is_none())
                    .on_click(cx.listener(move |this, _, w, cx| {
                        if let Some(name) = &chosen {
                            this.pick_download(name, w, cx)
                        }
                    })),
            )
            .child(
                tool("sftp-refresh", IconName::RefreshCw, "刷新目录")
                    .disabled(!ready)
                    .on_click(cx.listener(|this, _, w, cx| {
                        this.reload = true;
                        this.sync(w, cx);
                    })),
            )
            .into_any_element()
    }

    fn bar(&self, cx: &mut Context<Self>) -> Div {
        let parent = self.parent.clone();
        let close = self.parent.clone();
        let maximized = self.layout.maximized;
        let compact = self.layout.compact();
        let (dock_icon, dock_label) = match self.layout.dock {
            SftpDock::Bottom => (IconName::PanelRight, "移到右侧"),
            SftpDock::Right => (IconName::PanelBottom, "移到底部"),
        };
        let mut bar = row()
            .px_3()
            .h(px(36.))
            .flex_shrink_0()
            .bg(c(BG_PANEL))
            .gap_1()
            .when(
                !compact || (self.editor.is_none() && self.form.is_none()),
                |d| {
                    d.child(icon(IconName::FolderOpen, 14.).text_color(c(TEXT_SECONDARY)))
                        .when(!compact || self.layout.width >= 470., |d| {
                            d.child(div().pr_2().text_color(c(TEXT_SECONDARY)).child("SFTP"))
                        })
                },
            );
        if let Some(edit) = &self.editor {
            let dirty = self.dirty(cx);
            let path = edit.original.path.clone();
            let label = if compact {
                path.rsplit('/').next().unwrap_or(&path).to_owned()
            } else {
                path.clone()
            };
            bar = bar
                .child(
                    tool("back-to-files", IconName::ArrowLeft, "返回文件列表")
                        .disabled(self.busy)
                        .on_click(cx.listener(|this, _, w, cx| this.back(w, cx))),
                )
                .child(
                    div()
                        .id("sftp-document")
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(label)
                        .tooltip(move |window, cx| {
                            gpui_component::tooltip::Tooltip::new(path.clone()).build(window, cx)
                        }),
                )
                .when(dirty && !(compact && edit.confirm_discard), |d| {
                    d.child(div().text_color(c(ACCENT_AMBER)).child("未保存"))
                })
                .when(edit.confirm_discard, |d| {
                    d.child(
                        action_button("discard-document")
                            .danger()
                            .label("放弃更改")
                            .disabled(self.busy)
                            .on_click(cx.listener(|this, _, w, cx| this.return_to_list(w, cx))),
                    )
                })
                .child(
                    action_button("save-document")
                        .primary()
                        .label("保存")
                        .disabled(!dirty || self.busy || self.endpoint.is_none())
                        .tooltip("保存到远端 · Ctrl+S")
                        .tooltip_placement(Placement::Bottom)
                        .on_click(cx.listener(|this, _, w, cx| this.save(w, cx))),
                );
        } else if let Some(form) = &self.form {
            let (title, action) = match form {
                Form::Path => ("目录", "前往"),
                Form::Folder => ("文件夹名称", "创建"),
                Form::Rename(_) => ("新名称", "重命名"),
                Form::Upload => ("本地文件路径", "上传"),
                Form::Download(..) => ("本地保存路径", "下载"),
            };
            bar = bar
                .child(title)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .bg(c(BG_INPUT))
                        .rounded_md()
                        .px_2()
                        .child(
                            Input::new(&self.name)
                                .small()
                                .appearance(false)
                                .disabled(self.busy),
                        ),
                )
                .child(
                    action_button("cancel-file-action")
                        .label("取消")
                        .disabled(self.busy)
                        .on_click(cx.listener(|this, _, w, cx| this.back(w, cx))),
                )
                .child(
                    action_button("confirm-file-action")
                        .primary()
                        .label(action)
                        .disabled(self.busy || self.endpoint.is_none())
                        .on_click(cx.listener(|this, _, w, cx| this.confirm_form(w, cx))),
                );
        } else {
            bar = bar
                .child(self.navigation(cx))
                .when(!compact, |d| d.child(self.actions(cx)));
        }
        bar.child(div().mx_1().h(px(13.)).w(px(1.)).bg(c(BORDER_STRONG)))
            .child(
                tool("dock-files", dock_icon, dock_label).on_click(cx.listener(
                    |this, _, _, cx| {
                        let _ = this
                            .parent
                            .update(cx, |terminal, cx| terminal.move_files(cx));
                    },
                )),
            )
            .child(
                tool(
                    "zoom-files",
                    if maximized {
                        IconName::Minimize2
                    } else {
                        IconName::Maximize2
                    },
                    if maximized { "还原" } else { "最大化" },
                )
                .on_click(cx.listener(move |this, _, w, cx| {
                    this.focus.focus(w, cx);
                    let _ = parent.update(cx, |terminal, cx| {
                        terminal.files.maximized = !maximized;
                        cx.notify();
                    });
                })),
            )
            .child(
                tool("hide-files", IconName::X, "收起文件面板").on_click(cx.listener(
                    move |_, _, w, cx| {
                        let _ = close.update(cx, |terminal, cx| terminal.toggle_files(w, cx));
                    },
                )),
            )
    }

    fn entry(&self, index: usize, entry: &Entry, cx: &mut Context<Self>) -> AnyElement {
        let selected = self.selected.as_deref() == Some(&entry.name);
        let symbol = match entry.kind {
            Kind::Directory => IconName::Folder,
            Kind::Link => IconName::Link2,
            Kind::File => IconName::FileText,
            Kind::Other => IconName::File,
        };
        let size = entry
            .size
            .filter(|_| entry.kind == Kind::File)
            .map(size_label)
            .unwrap_or_else(|| "—".into());
        let mode = entry
            .permissions
            .map(|mode| format!("{:04o}", mode & 0o7777))
            .unwrap_or_else(|| "—".into());
        let modified = entry
            .modified
            .and_then(|t| chrono::DateTime::from_timestamp(i64::from(t), 0))
            .map(|t| {
                t.with_timezone(&chrono::Local)
                    .format("%Y-%m-%d %H:%M")
                    .to_string()
            })
            .unwrap_or_else(|| "—".into());
        let path = sftp::child_path(self.path(), &entry.name).unwrap_or_default();
        let clicked = entry.clone();
        let item = entry.clone();
        let weak = cx.entity().downgrade();
        let directory = self.path().to_owned();
        let tooltip = if self.layout.show_mode() {
            path.clone()
        } else {
            format!("{path}\n权限 {mode}    修改时间 {modified}")
        };
        row()
            .w_full()
            .id(("remote-entry", index))
            .h(px(29.))
            .px_3()
            .rounded_sm()
            .cursor_pointer()
            .when(selected, |d| d.bg(c(ACCENT_BLUE_BG)))
            .when(!selected, |d| d.hover(|s| s.bg(c(BG_HOVER))))
            .child(
                row()
                    .flex_1()
                    .child(
                        icon(symbol, 14.).text_color(c(if entry.kind == Kind::Directory {
                            ACCENT_BLUE
                        } else {
                            TEXT_SECONDARY
                        })),
                    )
                    .child(div().flex_1().truncate().child(entry.name.clone())),
            )
            .child(div().w(px(93.)).text_color(c(TEXT_SECONDARY)).child(size))
            .when(self.layout.show_mode(), |d| {
                d.child(div().w(px(66.)).text_color(c(TEXT_SECONDARY)).child(mode))
            })
            .when(self.layout.show_modified(), |d| {
                d.child(
                    div()
                        .w(px(144.))
                        .text_color(c(TEXT_SECONDARY))
                        .child(modified),
                )
            })
            .tooltip(move |window, cx| {
                gpui_component::tooltip::Tooltip::new(tooltip.clone()).build(window, cx)
            })
            .on_click(cx.listener(move |this, e: &ClickEvent, w, cx| {
                this.focus.focus(w, cx);
                this.selected = Some(clicked.name.clone());
                if e.click_count() == 2 {
                    this.open_entry(&clicked, w, cx);
                }
                cx.notify();
            }))
            .context_menu(move |menu, _, _| {
                let action = |title: &'static str,
                              icon,
                              run: fn(
                    &mut FilePanel,
                    &Entry,
                    &mut Window,
                    &mut Context<FilePanel>,
                )| {
                    let panel = weak.clone();
                    let entry = item.clone();
                    let directory = directory.clone();
                    PopupMenuItem::new(title)
                        .icon(icon)
                        .on_click(move |_, w, cx| {
                            let _ = panel.update(cx, |this, cx| {
                                if this.path() == directory
                                    && this.editor.is_none()
                                    && this.form.is_none()
                                    && !this.busy
                                {
                                    run(this, &entry, w, cx);
                                }
                            });
                        })
                };
                let mut menu = menu.item(action(
                    if item.kind == Kind::File {
                        "预览和编辑"
                    } else {
                        "打开"
                    },
                    IconName::FolderOpen,
                    FilePanel::open_entry,
                ));
                if item.kind == Kind::File {
                    menu = menu.item(action(
                        "下载",
                        IconName::Download,
                        |panel, entry, w, cx| panel.pick_download(&entry.name, w, cx),
                    ));
                }
                let path = path.clone();
                menu.item(
                    PopupMenuItem::new("复制路径")
                        .icon(IconName::Copy)
                        .on_click(move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(path.clone()))
                        }),
                )
                .item(action(
                    "重命名",
                    IconName::Pencil,
                    |panel, entry, w, cx| panel.show_form(Form::Rename(entry.name.clone()), w, cx),
                ))
            })
            .into_any_element()
    }

    fn listing(&self, cx: &mut Context<Self>) -> AnyElement {
        let query = self.filter.read(cx).value().to_lowercase();
        let visible: Vec<_> = self
            .directory
            .iter()
            .flat_map(|dir| dir.entries.iter())
            .enumerate()
            .filter(|(_, entry)| query.is_empty() || entry.name.to_lowercase().contains(&query))
            .map(|(index, _)| index)
            .collect();
        let path = self.path().to_owned();
        let count = visible.len();
        let body = if count == 0 {
            div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .text_color(c(TEXT_SECONDARY))
                .child(if self.endpoint.is_none() {
                    "请先连接 SSH 终端"
                } else if self.busy {
                    "正在读取目录…"
                } else if self.directory.is_none() {
                    "无法加载目录，点击刷新重试"
                } else if !query.is_empty() {
                    "没有匹配的文件"
                } else {
                    "空文件夹，可将本地文件拖放到这里上传"
                })
                .into_any_element()
        } else {
            uniform_list(
                SharedString::from(format!("sftp-{}-{path}-{query}", cx.entity_id())),
                count,
                cx.processor(move |this, range: Range<usize>, _, cx| {
                    range
                        .filter_map(|i| {
                            let index = *visible.get(i)?;
                            let entry = this.directory.as_ref()?.entries.get(index)?;
                            Some(this.entry(index, entry, cx))
                        })
                        .collect()
                }),
            )
            .size_full()
            .into_any_element()
        };
        div()
            .id("sftp-list")
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .px_2()
            .overflow_hidden()
            .child(
                row()
                    .h(px(25.))
                    .flex_shrink_0()
                    .px_3()
                    .text_size(crate::theme::text_caption())
                    .text_color(c(TEXT_MUTED))
                    .border_b_1()
                    .border_color(c(BORDER_SUBTLE))
                    .child(div().flex_1().child(format!("名称   {count}")))
                    .child(div().w(px(93.)).child("大小"))
                    .when(self.layout.show_mode(), |d| {
                        d.child(div().w(px(66.)).child("权限"))
                    })
                    .when(self.layout.show_modified(), |d| {
                        d.child(div().w(px(144.)).child("修改时间"))
                    }),
            )
            .child(div().w_full().min_h_0().flex_1().child(body))
            .when(self.can_upload(), |d| {
                d.drag_over::<ExternalPaths>(|s, _, _, _| s.bg(c(ACCENT_BLUE_BG)))
                    .on_drop(cx.listener(|this, paths: &ExternalPaths, w, cx| {
                        this.upload(paths.paths().to_vec(), w, cx)
                    }))
            })
            .into_any_element()
    }
}

impl Render for FilePanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut root = div()
            .id("remote-files")
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .bg(c(BG_CANVAS))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, w, cx| {
                let stroke = &ev.keystroke;
                if stroke.key == "escape" && (this.form.is_some() || this.editor.is_some()) {
                    this.back(w, cx);
                } else if stroke.key == "s"
                    && (stroke.modifiers.control || stroke.modifiers.platform)
                    && this.editor.is_some()
                {
                    this.save(w, cx);
                } else {
                    return;
                }
                w.prevent_default();
                cx.stop_propagation();
            }))
            .child(self.bar(cx))
            .when(
                self.layout.compact() && self.form.is_none() && self.editor.is_none(),
                |d| d.child(self.actions(cx)),
            );
        let notice = if self.endpoint.is_none() {
            Some("SSH 未连接，文件操作已暂停".to_owned())
        } else if self.busy {
            Some("正在处理…".to_owned())
        } else if self.error.is_some() {
            self.error.clone()
        } else {
            self.directory
                .as_ref()
                .filter(|d| d.skipped > 0)
                .map(|d| format!("已略过 {} 个无效文件名", d.skipped))
        };
        if let Some(notice) = notice {
            root = root.child(
                row()
                    .h(px(23.))
                    .px_3()
                    .flex_shrink_0()
                    .text_color(c(if self.busy {
                        TEXT_SECONDARY
                    } else {
                        ACCENT_AMBER
                    }))
                    .child(div().truncate().child(notice)),
            );
        }
        root = if let Some(edit) = &self.editor {
            root.child(
                div()
                    .flex_1()
                    .min_h_0()
                    .p_2()
                    .overflow_hidden()
                    .when_some(self.parent.upgrade(), |d, view| {
                        d.font_family(view.read(cx).font_family())
                    })
                    .child(
                        Textarea::new(&edit.input)
                            .h(relative(1.))
                            .appearance(false)
                            .readonly(self.writing)
                            .aria_label("远端文件内容"),
                    ),
            )
        } else {
            root.child(self.listing(cx))
        };
        if let Some(summary) = self.transfers.summary() {
            root = root.child(
                row()
                    .flex_shrink_0()
                    .h(px(25.))
                    .px_3()
                    .bg(c(BG_PANEL))
                    .text_color(c(if self.transfers.failed() {
                        ACCENT_AMBER
                    } else {
                        TEXT_SECONDARY
                    }))
                    .child(div().flex_1().truncate().child(summary))
                    .when(!self.transfers.running(), |d| {
                        d.child(
                            tool("clear-transfers", IconName::X, "清除传输记录").on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.transfers = Transfers::default();
                                    cx.notify();
                                }),
                            ),
                        )
                    }),
            );
        }
        root
    }
}

#[cfg(test)]
mod tests {
    use super::{breadcrumbs, parent_path, size_label};
    #[test]
    fn navigation_keeps_remote_posix_paths_and_unicode_components() {
        assert_eq!(breadcrumbs("/"), vec![("/", "/")]);
        assert_eq!(
            breadcrumbs("/用户/a b"),
            vec![("/", "/"), ("用户", "/用户"), ("a b", "/用户/a b")]
        );
        assert_eq!(parent_path("/用户/a b/"), "/用户");
        assert_eq!(parent_path("/用户"), "/");
        assert_eq!(size_label(1024), "1.0 KiB");
    }
}
