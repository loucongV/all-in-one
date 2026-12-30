//! Editor chrome helpers for `CodeWorkbenchView`: context menus (tabs, source editor,
//! Markdown preview), floating selection toolbar positioning, and zero-copy rope helpers.

use std::path::{Path, PathBuf};

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, Context, Entity, ExternalDragPayload, FileDragPaths, InteractiveElement,
    IntoElement, MouseButton, ParentElement, Pixels, Point, Render, SharedString,
    StatefulInteractiveElement, Styled, Window, anchored, deferred, div, px,
};
use gpui_base::input::RopeExt;
use gpui_component::input::EditorState;
use ropey::Rope;

use crate::theme::{
    ACCENT_BLUE, BG_FLOAT, IconName, RADIUS_MD, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, c, icon,
    text_caption, text_ui,
};
use crate::ui::{
    menu_divider, menu_hint, menu_item_row, menu_label, menu_panel, popover_shadow,
};

use super::copy_path::CopyPathKind;
use super::icons::render_file_icon;
use super::{CodeWorkbenchView, CopyPathOption, EditorPane, SplitDirection};

/// OS-native label for revealing a file or folder in the system file manager.
pub(super) fn reveal_in_file_manager_label() -> &'static str {
    if cfg!(target_os = "macos") {
        "在 Finder 中显示"
    } else if cfg!(target_os = "windows") {
        "在文件资源管理器中显示"
    } else {
        "在文件管理器中显示"
    }
}

/// Normalizes a real on-disk host path for OS file-manager reveal and outbound file drag-and-drop.
///
/// Returns `None` for empty, relative, or virtual LSP URI paths (`jdt://...`, `jar://...`, etc.),
/// and strips Windows verbatim extended-length prefixes (`\\?\`, `\\?\UNC\`) so Win32 Shell APIs
/// (`IShellFolder::ParseDisplayName`) and Explorer reveal succeed cleanly.
pub(super) fn normalize_host_fs_path(path: &Path) -> Option<PathBuf> {
    if path.as_os_str().is_empty() {
        return None;
    }
    let Some(raw) = path.to_str() else {
        return path.is_absolute().then(|| path.to_path_buf());
    };
    if let Some(scheme_end) = raw.find("://")
        && !raw[..scheme_end].contains(['/', '\\'])
    {
        return None;
    }
    if let Some(unc) = raw
        .strip_prefix(r"\\?\UNC\")
        .or_else(|| raw.strip_prefix(r"\\?\unc\"))
    {
        return (!unc.is_empty()).then(|| PathBuf::from(format!(r"\\{unc}")));
    }
    let cleaned = raw.strip_prefix(r"\\?\").unwrap_or(raw);
    let is_windows_drive = cleaned.len() >= 3
        && cleaned.as_bytes()[0].is_ascii_alphabetic()
        && cleaned.as_bytes()[1] == b':'
        && matches!(cleaned.as_bytes()[2], b'\\' | b'/');
    let is_unc = cleaned.starts_with(r"\\") && cleaned.len() > 2;
    let is_posix = cleaned.starts_with('/');
    if is_posix || is_windows_drive || is_unc {
        Some(PathBuf::from(cleaned))
    } else {
        None
    }
}

/// Builds an OS outbound file-drag payload (`NSDraggingSession` on macOS, `text/uri-list` on
/// Wayland) for a real on-disk path.
pub(super) fn external_drag_payload_for_path(
    path: &Path,
    is_dir: bool,
) -> Option<ExternalDragPayload> {
    let clean = normalize_host_fs_path(path)?;
    Some(ExternalDragPayload::Files(FileDragPaths::new([(
        clean, is_dir,
    )])))
}

/// Opens the system file manager (Finder / Explorer / File Manager) and highlights `path`.
pub(super) fn reveal_path_in_file_manager(path: &Path, cx: &mut App) -> bool {
    let Some(clean) = normalize_host_fs_path(path) else {
        return false;
    };
    cx.reveal_path(&clean);
    true
}

/// Opens a real on-disk file in the OS default application (e.g. PowerPoint / Keynote / WPS).
pub(super) fn open_path_with_system_app(path: &Path, cx: &mut App) -> bool {
    let Some(clean) = normalize_host_fs_path(path) else {
        return false;
    };
    cx.open_with_system(&clean);
    true
}

/// Drag state & in-window preview chip for dragging workspace files/folders out to external apps
/// (e.g. DingTalk, WeChat, Finder, Desktop) via GPUI's `external_drag_payload`.
#[derive(Clone)]
pub(crate) struct DraggedCodePath {
    pub path: PathBuf,
    pub is_dir: bool,
    pub display_name: String,
    #[cfg(target_os = "windows")]
    pub drag_origin: std::sync::OnceLock<(f32, f32)>,
}

impl DraggedCodePath {
    pub(crate) fn new(path: PathBuf, is_dir: bool, display_name: String) -> Self {
        Self {
            path,
            is_dir,
            display_name,
            #[cfg(target_os = "windows")]
            drag_origin: std::sync::OnceLock::new(),
        }
    }
}

fn copy_file_success_toast() -> &'static str {
    if cfg!(target_os = "macos") {
        "已复制文件，可在微信 / 钉钉中直接 ⌘V 粘贴"
    } else {
        "已复制文件，可在微信 / 钉钉中直接 Ctrl+V 粘贴"
    }
}

impl CodeWorkbenchView {
    /// Copies a real on-disk file or folder to the OS clipboard as a native file reference
    /// (`CF_HDROP` on Windows with WSL local staging, `NSURL` on macOS, `text/uri-list` on Linux).
    pub(super) fn copy_file_to_os_clipboard(
        &mut self,
        path: PathBuf,
        is_dir: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(clean) = normalize_host_fs_path(&path) else {
            self.set_notice("虚拟文件不支持复制到系统剪贴板", true);
            cx.notify();
            return;
        };

        #[cfg(target_os = "macos")]
        {
            match aio_platform::file_share::copy_file_to_os_clipboard(&clean, is_dir) {
                Ok(()) => self.set_transient_notice(copy_file_success_toast(), 3, cx),
                Err(err) => {
                    self.set_notice(format!("复制文件失败：{err}"), true);
                    cx.notify();
                }
            }
        }

        #[cfg(not(target_os = "macos"))]
        {
            let runtime = self.runtime.clone();
            cx.spawn(async move |this, cx| {
                let res = runtime
                    .spawn_blocking(move || {
                        aio_platform::file_share::copy_file_to_os_clipboard(&clean, is_dir)
                    })
                    .await
                    .unwrap_or_else(|e| Err(anyhow::anyhow!("复制文件任务异常: {e}")));
                let _ = this.update(cx, |view, cx| match res {
                    Ok(()) => view.set_transient_notice(copy_file_success_toast(), 3, cx),
                    Err(err) => {
                        view.set_notice(format!("复制文件失败：{err}"), true);
                        cx.notify();
                    }
                });
            })
            .detach();
        }
    }
}

impl Render for DraggedCodePath {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let preview_icon = if self.is_dir {
            icon(IconName::Folder, 13.0)
                .flex_shrink_0()
                .text_color(c(TEXT_SECONDARY))
                .into_any_element()
        } else {
            render_file_icon(&self.display_name, self.display_name.starts_with('.'))
        };

        div()
            .max_w(px(260.0))
            .px_2p5()
            .py_1()
            .rounded(px(RADIUS_MD))
            .bg(c(BG_FLOAT))
            .border_1()
            .border_color(c(ACCENT_BLUE))
            .shadow(popover_shadow())
            .flex()
            .items_center()
            .gap_1p5()
            .child(preview_icon)
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(crate::theme::text_caption())
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(c(TEXT_PRIMARY))
                    .child(self.display_name.clone()),
            )
    }
}

/// Active unified right-click context menu anchored in `CodeWorkbenchView` using
/// `ui::menu_panel` / `ui::menu_item_row` (matching `docs/UI-SYSTEM.md`).
#[derive(Clone)]
pub(super) struct CodeContextMenu {
    pub position: Point<Pixels>,
    pub target: CodeContextMenuTarget,
    pub copy_submenu_open: bool,
}

#[derive(Clone)]
pub(super) enum CodeContextMenuTarget {
    TreeRow {
        path: PathBuf,
        is_dir: bool,
        expanded: bool,
    },
    Tab {
        path: PathBuf,
        pane: EditorPane,
        has_others: bool,
        has_left: bool,
        has_right: bool,
    },
    CodeArea {
        path: PathBuf,
        editor: Option<Entity<EditorState>>,
        readonly: bool,
    },
    DiffArea {
        path: PathBuf,
        has_selection: bool,
        has_caret: bool,
        is_deleted: bool,
    },
    CommitFile {
        path: PathBuf,
        can_reveal: bool,
    },
}

/// Keeps the tail of long paths visible inside menu previews (e.g. `.../src/main/App.java`).
fn compact_menu_path_preview(value: &str, max_chars: usize) -> String {
    let count = value.chars().count();
    if count <= max_chars {
        return value.to_owned();
    }
    let tail_len = max_chars.saturating_sub(3);
    let tail: String = value.chars().skip(count.saturating_sub(tail_len)).collect();
    format!("...{tail}")
}

fn code_menu_disabled_row(
    id: impl Into<gpui::ElementId>,
    ic: IconName,
    label: &'static str,
    shortcut: Option<&'static str>,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .px_2p5()
        .py_1p5()
        .rounded(px(RADIUS_MD))
        .cursor_default()
        .opacity(0.42)
        .flex()
        .items_center()
        .justify_between()
        .gap_4()
        .whitespace_nowrap()
        .text_size(text_ui())
        .text_color(c(TEXT_PRIMARY))
        .child(menu_label(ic, TEXT_SECONDARY, label))
        .when_some(shortcut, |d, sc| d.child(menu_hint(sc)))
}

impl CodeWorkbenchView {
    pub(super) fn open_context_menu(
        &mut self,
        position: Point<Pixels>,
        target: CodeContextMenuTarget,
        cx: &mut Context<Self>,
    ) {
        self.context_menu = Some(CodeContextMenu {
            position,
            target,
            copy_submenu_open: false,
        });
        cx.notify();
    }

    fn set_context_copy_submenu(&mut self, open: bool, cx: &mut Context<Self>) {
        if let Some(menu) = &mut self.context_menu
            && menu.copy_submenu_open != open
        {
            menu.copy_submenu_open = open;
            cx.notify();
        }
    }

    pub(super) fn render_code_context_menu(
        &self,
        menu: CodeContextMenu,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let primary_w = match &menu.target {
            CodeContextMenuTarget::CommitFile { .. } => 210.0_f32,
            _ => 244.0_f32,
        };
        let sub_w = 340.0_f32;
        let vp_w = f32::from(window.viewport_size().width);
        let flip_sub_left = f32::from(menu.position.x) + primary_w + 6.0 + sub_w > vp_w - 8.0;

        let (copy_path_info, primary_panel) = match &menu.target {
            CodeContextMenuTarget::TreeRow {
                path,
                is_dir,
                expanded,
            } => (
                Some((path.clone(), *is_dir)),
                self.build_tree_row_menu_panel(
                    path.clone(),
                    *is_dir,
                    *expanded,
                    menu.copy_submenu_open,
                    cx,
                ),
            ),
            CodeContextMenuTarget::Tab {
                path,
                pane,
                has_others,
                has_left,
                has_right,
            } => (
                Some((path.clone(), false)),
                self.build_tab_menu_panel(
                    path.clone(),
                    *pane,
                    *has_others,
                    *has_left,
                    *has_right,
                    menu.copy_submenu_open,
                    cx,
                ),
            ),
            CodeContextMenuTarget::CodeArea {
                path,
                editor,
                readonly,
            } => (
                Some((path.clone(), false)),
                self.build_code_area_menu_panel(
                    path.clone(),
                    editor.clone(),
                    *readonly,
                    menu.copy_submenu_open,
                    cx,
                ),
            ),
            CodeContextMenuTarget::DiffArea {
                path,
                has_selection,
                has_caret,
                is_deleted,
            } => (
                Some((path.clone(), false)),
                self.build_diff_area_menu_panel(
                    path.clone(),
                    *has_selection,
                    *has_caret,
                    *is_deleted,
                    menu.copy_submenu_open,
                    cx,
                ),
            ),
            CodeContextMenuTarget::CommitFile { path, can_reveal } => (
                None,
                self.build_commit_file_menu_panel(path.clone(), *can_reveal, cx),
            ),
        };

        let copy_submenu = if menu.copy_submenu_open
            && let Some((copy_path, is_dir)) = copy_path_info
        {
            Some(self.build_copy_path_submenu_panel(&copy_path, is_dir, cx))
        } else {
            None
        };

        deferred(
            div()
                .id("code-ctx-backdrop")
                .absolute()
                .inset_0()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.context_menu = None;
                        cx.notify();
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(|this, _, _, cx| {
                        this.context_menu = None;
                        cx.notify();
                    }),
                )
                .on_scroll(|_, _, cx| cx.stop_propagation())
                .child(
                    anchored()
                        .position(menu.position)
                        .snap_to_window_with_margin(px(8.0))
                        .child(
                            div()
                                .id("code-ctx-cluster")
                                .occlude()
                                .flex()
                                .when(flip_sub_left, |d| d.flex_row_reverse())
                                .items_start()
                                .gap_1()
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                                .child(primary_panel)
                                .when_some(copy_submenu, |d, sub| d.child(sub)),
                        ),
                ),
        )
        .with_priority(3)
        .into_any_element()
    }

    fn code_menu_row(
        &self,
        id: &'static str,
        ic: IconName,
        label: &'static str,
        shortcut: Option<&'static str>,
        cx: &mut Context<Self>,
        on_click: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> AnyElement {
        self.code_menu_colored_row(id, (ic, TEXT_SECONDARY), label, shortcut, cx, on_click)
    }

    fn code_menu_colored_row(
        &self,
        id: &'static str,
        icon_spec: (IconName, u32),
        label: &'static str,
        shortcut: Option<&'static str>,
        cx: &mut Context<Self>,
        on_click: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> AnyElement {
        let (ic, icon_color) = icon_spec;
        menu_item_row(id, false)
            .on_hover(cx.listener(|this, hovered, _, cx| {
                if *hovered {
                    this.set_context_copy_submenu(false, cx);
                }
            }))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.context_menu = None;
                on_click(this, window, cx);
                cx.notify();
            }))
            .child(menu_label(ic, icon_color, label))
            .when_some(shortcut, |d, sc| d.child(menu_hint(sc)))
            .into_any_element()
    }

    fn code_menu_copy_submenu_trigger(
        &self,
        submenu_open: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        menu_item_row("code-ctx-copy-path-sub", submenu_open)
            .on_hover(cx.listener(|this, hovered, _, cx| {
                if *hovered {
                    this.set_context_copy_submenu(true, cx);
                }
            }))
            .on_click(cx.listener(|this, _, _, cx| {
                this.set_context_copy_submenu(true, cx);
            }))
            .child(menu_label(IconName::Copy, TEXT_SECONDARY, "复制路径 / 引用"))
            .child(icon(IconName::ChevronRight, 12.5).text_color(c(TEXT_MUTED)))
            .into_any_element()
    }

    fn build_copy_path_submenu_panel(
        &self,
        path: &Path,
        is_dir: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let options: Vec<CopyPathOption> = self.build_copy_path_options(path, is_dir, cx);
        let mut panel = menu_panel().min_w(px(300.0)).max_w(px(420.0));
        for (ix, option) in options.into_iter().enumerate() {
            let label = option.label;
            let toast = option.toast;
            let value = option.value;
            let item_icon = match option.kind {
                CopyPathKind::Absolute => IconName::Link,
                CopyPathKind::FileName => IconName::FileText,
                CopyPathKind::ContentRoot => IconName::Folder,
                CopyPathKind::RepositoryRoot => IconName::GitBranch,
                CopyPathKind::SourceRoot => IconName::Code,
                CopyPathKind::PathWithLine => IconName::Hash,
            };
            let preview = compact_menu_path_preview(&value, 36);
            panel = panel.child(
                menu_item_row(SharedString::from(format!("code-ctx-copy-opt-{ix}")), false)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.context_menu = None;
                        this.copy_path_value(value.clone(), toast, cx);
                    }))
                    .child(menu_label(item_icon, TEXT_SECONDARY, label))
                    .child(
                        div()
                            .min_w_0()
                            .max_w(px(210.0))
                            .truncate()
                            .font_family("JetBrains Mono")
                            .text_size(text_caption())
                            .text_color(c(TEXT_MUTED))
                            .child(preview),
                    ),
            );
        }
        panel.into_any_element()
    }

    fn build_tree_row_menu_panel(
        &self,
        path: PathBuf,
        is_dir: bool,
        expanded: bool,
        copy_submenu_open: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let can_reveal = normalize_host_fs_path(&path).is_some();
        let mut panel = menu_panel().min_w(px(236.0));

        if is_dir {
            let p_toggle = path.clone();
            panel = panel
                .child(self.code_menu_row(
                    "code-ctx-tree-toggle",
                    if expanded {
                        IconName::ChevronsDownUp
                    } else {
                        IconName::ChevronsUpDown
                    },
                    if expanded { "折叠目录" } else { "展开目录" },
                    None,
                    cx,
                    move |this, _, cx| {
                        this.toggle_tree_dir(p_toggle.clone(), cx);
                    },
                ))
                .child(menu_divider());
        } else {
            let p_open = path.clone();
            let p_split = path.clone();
            let p_quote = path.clone();
            panel = panel
                .child(self.code_menu_row(
                    "code-ctx-tree-open",
                    IconName::FileText,
                    "打开",
                    None,
                    cx,
                    move |this, w, cx| {
                        this.open_file(p_open.clone(), this.active_pane, None, true, w, cx);
                    },
                ))
                .child(self.code_menu_row(
                    "code-ctx-tree-split",
                    IconName::Columns2,
                    "向右分屏打开",
                    None,
                    cx,
                    move |this, w, cx| {
                        this.split_open(
                            p_split.clone(),
                            this.active_pane,
                            SplitDirection::Right,
                            false,
                            w,
                            cx,
                        );
                    },
                ))
                .child(self.code_menu_colored_row(
                    "code-ctx-tree-quote",
                    (IconName::Sparkles, ACCENT_BLUE),
                    "引用到 Agent 对话",
                    Some("Ctrl+L"),
                    cx,
                    move |this, _, cx| {
                        this.quote_file_to_agent(Some(p_quote.clone()), cx);
                    },
                ))
                .child(menu_divider());
        }

        if can_reveal {
            let p_copy_file = path.clone();
            let p_reveal = path.clone();
            panel = panel
                .child(self.code_menu_row(
                    "code-ctx-tree-copy-file",
                    IconName::ClipboardCopy,
                    "复制文件",
                    None,
                    cx,
                    move |this, _, cx| {
                        this.copy_file_to_os_clipboard(p_copy_file.clone(), is_dir, cx);
                    },
                ))
                .child(self.code_menu_row(
                    "code-ctx-tree-reveal",
                    IconName::FolderOpen,
                    reveal_in_file_manager_label(),
                    None,
                    cx,
                    move |_, _, cx| {
                        reveal_path_in_file_manager(&p_reveal, cx);
                    },
                ));
            if !is_dir {
                let p_open_sys = path.clone();
                panel = panel.child(self.code_menu_row(
                    "code-ctx-tree-open-sys",
                    IconName::ExternalLink,
                    "使用系统默认程序打开",
                    None,
                    cx,
                    move |_, _, cx| {
                        open_path_with_system_app(&p_open_sys, cx);
                    },
                ));
            }
        } else {
            panel = panel
                .child(code_menu_disabled_row(
                    "code-ctx-tree-copy-file-dis",
                    IconName::ClipboardCopy,
                    "复制文件",
                    None,
                ))
                .child(code_menu_disabled_row(
                    "code-ctx-tree-reveal-dis",
                    IconName::FolderOpen,
                    reveal_in_file_manager_label(),
                    None,
                ));
            if !is_dir {
                panel = panel.child(code_menu_disabled_row(
                    "code-ctx-tree-open-sys-dis",
                    IconName::ExternalLink,
                    "使用系统默认程序打开",
                    None,
                ));
            }
        }

        panel
            .child(self.code_menu_copy_submenu_trigger(copy_submenu_open, cx))
            .child(menu_divider())
            .child(self.code_menu_row(
                "code-ctx-tree-refresh",
                IconName::RefreshCw,
                "刷新项目树",
                None,
                cx,
                |this, _, cx| {
                    this.rebuild_tree(None, cx);
                },
            ))
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn build_tab_menu_panel(
        &self,
        path: PathBuf,
        pane: EditorPane,
        has_others: bool,
        has_left: bool,
        has_right: bool,
        copy_submenu_open: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let can_reveal = normalize_host_fs_path(&path).is_some();
        let p_close = path.clone();
        let p_other = path.clone();
        let p_left = path.clone();
        let p_right = path.clone();
        let p_copy_file = path.clone();
        let p_reveal = path.clone();
        let p_open_sys = path.clone();
        let p_quote = path.clone();
        let p_split_right = path.clone();
        let p_move_right = path.clone();
        let p_split_down = path.clone();
        let p_move_down = path;

        let mut panel = menu_panel()
            .min_w(px(236.0))
            .child(self.code_menu_row(
                "code-ctx-tab-close",
                IconName::X,
                "关闭",
                Some("Ctrl+W"),
                cx,
                move |this, w, cx| {
                    this.close_tab(&p_close, pane, w, cx);
                },
            ));

        panel = if has_others {
            panel.child(self.code_menu_row(
                "code-ctx-tab-close-others",
                IconName::CopyX,
                "关闭其他标签",
                None,
                cx,
                move |this, w, cx| {
                    this.close_other_tabs(&p_other, pane, w, cx);
                },
            ))
        } else {
            panel.child(code_menu_disabled_row(
                "code-ctx-tab-close-others-dis",
                IconName::CopyX,
                "关闭其他标签",
                None,
            ))
        };

        panel = panel.child(self.code_menu_row(
            "code-ctx-tab-close-all",
            IconName::CircleX,
            "关闭全部标签",
            None,
            cx,
            move |this, w, cx| {
                this.close_all_tabs(pane, w, cx);
            },
        ));

        panel = if has_left {
            panel.child(self.code_menu_row(
                "code-ctx-tab-close-left",
                IconName::ArrowLeftToLine,
                "关闭左侧标签",
                None,
                cx,
                move |this, w, cx| {
                    this.close_tabs_to_left(&p_left, pane, w, cx);
                },
            ))
        } else {
            panel.child(code_menu_disabled_row(
                "code-ctx-tab-close-left-dis",
                IconName::ArrowLeftToLine,
                "关闭左侧标签",
                None,
            ))
        };

        panel = if has_right {
            panel.child(self.code_menu_row(
                "code-ctx-tab-close-right",
                IconName::ArrowRightToLine,
                "关闭右侧标签",
                None,
                cx,
                move |this, w, cx| {
                    this.close_tabs_to_right(&p_right, pane, w, cx);
                },
            ))
        } else {
            panel.child(code_menu_disabled_row(
                "code-ctx-tab-close-right-dis",
                IconName::ArrowRightToLine,
                "关闭右侧标签",
                None,
            ))
        };

        panel = panel.child(menu_divider());

        if can_reveal {
            panel = panel
                .child(self.code_menu_row(
                    "code-ctx-tab-copy-file",
                    IconName::ClipboardCopy,
                    "复制文件",
                    None,
                    cx,
                    move |this, _, cx| {
                        this.copy_file_to_os_clipboard(p_copy_file.clone(), false, cx);
                    },
                ))
                .child(self.code_menu_row(
                    "code-ctx-tab-reveal",
                    IconName::FolderOpen,
                    reveal_in_file_manager_label(),
                    None,
                    cx,
                    move |_, _, cx| {
                        reveal_path_in_file_manager(&p_reveal, cx);
                    },
                ))
                .child(self.code_menu_row(
                    "code-ctx-tab-open-sys",
                    IconName::ExternalLink,
                    "使用系统默认程序打开",
                    None,
                    cx,
                    move |_, _, cx| {
                        open_path_with_system_app(&p_open_sys, cx);
                    },
                ));
        } else {
            panel = panel
                .child(code_menu_disabled_row(
                    "code-ctx-tab-copy-file-dis",
                    IconName::ClipboardCopy,
                    "复制文件",
                    None,
                ))
                .child(code_menu_disabled_row(
                    "code-ctx-tab-reveal-dis",
                    IconName::FolderOpen,
                    reveal_in_file_manager_label(),
                    None,
                ))
                .child(code_menu_disabled_row(
                    "code-ctx-tab-open-sys-dis",
                    IconName::ExternalLink,
                    "使用系统默认程序打开",
                    None,
                ));
        }

        panel
            .child(self.code_menu_copy_submenu_trigger(copy_submenu_open, cx))
            .child(self.code_menu_colored_row(
                "code-ctx-tab-quote",
                (IconName::Sparkles, ACCENT_BLUE),
                "引用到 Agent 对话",
                Some("Ctrl+L"),
                cx,
                move |this, _, cx| {
                    this.quote_file_to_agent(Some(p_quote.clone()), cx);
                },
            ))
            .child(menu_divider())
            .child(self.code_menu_row(
                "code-ctx-tab-split-r",
                IconName::Columns2,
                "向右分屏",
                None,
                cx,
                move |this, w, cx| {
                    this.split_open(
                        p_split_right.clone(),
                        pane,
                        SplitDirection::Right,
                        false,
                        w,
                        cx,
                    );
                },
            ))
            .child(self.code_menu_row(
                "code-ctx-tab-move-r",
                IconName::PanelRight,
                "向右分屏并移动",
                None,
                cx,
                move |this, w, cx| {
                    this.split_open(
                        p_move_right.clone(),
                        pane,
                        SplitDirection::Right,
                        true,
                        w,
                        cx,
                    );
                },
            ))
            .child(self.code_menu_row(
                "code-ctx-tab-split-d",
                IconName::Rows2,
                "向下分屏",
                None,
                cx,
                move |this, w, cx| {
                    this.split_open(
                        p_split_down.clone(),
                        pane,
                        SplitDirection::Down,
                        false,
                        w,
                        cx,
                    );
                },
            ))
            .child(self.code_menu_row(
                "code-ctx-tab-move-d",
                IconName::PanelBottom,
                "向下分屏并移动",
                None,
                cx,
                move |this, w, cx| {
                    this.split_open(p_move_down.clone(), pane, SplitDirection::Down, true, w, cx);
                },
            ))
            .into_any_element()
    }

    fn build_code_area_menu_panel(
        &self,
        path: PathBuf,
        editor: Option<Entity<EditorState>>,
        readonly: bool,
        copy_submenu_open: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let can_reveal = normalize_host_fs_path(&path).is_some();
        let p_quote = path.clone();
        let p_copy_file = path.clone();
        let p_reveal = path.clone();
        let p_reload = path.clone();
        let p_find = path.clone();
        let p_replace = path;

        let mut panel = menu_panel()
            .min_w(px(244.0))
            .child(self.code_menu_colored_row(
                "code-ctx-area-quote",
                (IconName::Sparkles, ACCENT_BLUE),
                "引用到 Agent 对话",
                Some("Ctrl+L"),
                cx,
                move |this, _, cx| {
                    this.quote_file_to_agent(Some(p_quote.clone()), cx);
                },
            ));

        if can_reveal {
            panel = panel
                .child(self.code_menu_row(
                    "code-ctx-area-copy-file",
                    IconName::ClipboardCopy,
                    "复制文件",
                    None,
                    cx,
                    move |this, _, cx| {
                        this.copy_file_to_os_clipboard(p_copy_file.clone(), false, cx);
                    },
                ))
                .child(self.code_menu_row(
                    "code-ctx-area-reveal",
                    IconName::FolderOpen,
                    reveal_in_file_manager_label(),
                    None,
                    cx,
                    move |_, _, cx| {
                        reveal_path_in_file_manager(&p_reveal, cx);
                    },
                ));
        } else {
            panel = panel
                .child(code_menu_disabled_row(
                    "code-ctx-area-copy-file-dis",
                    IconName::ClipboardCopy,
                    "复制文件",
                    None,
                ))
                .child(code_menu_disabled_row(
                    "code-ctx-area-reveal-dis",
                    IconName::FolderOpen,
                    reveal_in_file_manager_label(),
                    None,
                ));
        }

        panel = panel
            .child(self.code_menu_row(
                "code-ctx-area-reload",
                IconName::RefreshCw,
                "从磁盘重新加载",
                None,
                cx,
                move |this, w, cx| {
                    this.force_reload_buffer_from_disk(p_reload.clone(), w, cx);
                },
            ))
            .child(self.code_menu_copy_submenu_trigger(copy_submenu_open, cx));

        if let Some(ed) = editor {
            let has_selection = !ed.read(cx).selected_range().is_empty();
            let ed_copy = ed.clone();
            let ed_cut = ed.clone();
            let ed_paste = ed.clone();
            let ed_all = ed;

            panel = panel
                .child(menu_divider())
                .child(self.code_menu_row(
                    "code-ctx-area-find",
                    IconName::Search,
                    "文件内查找",
                    Some("Ctrl+F"),
                    cx,
                    move |this, w, cx| {
                        this.open_editor_search_for_path(p_find.clone(), false, w, cx);
                    },
                ));

            panel = if !readonly {
                panel.child(self.code_menu_row(
                    "code-ctx-area-replace",
                    IconName::Replace,
                    "文件内替换",
                    Some("Ctrl+R"),
                    cx,
                    move |this, w, cx| {
                        this.open_editor_search_for_path(p_replace.clone(), true, w, cx);
                    },
                ))
            } else {
                panel.child(code_menu_disabled_row(
                    "code-ctx-area-replace-dis",
                    IconName::Replace,
                    "文件内替换",
                    Some("Ctrl+R"),
                ))
            };

            panel = panel
                .child(menu_divider())
                .child(self.code_menu_row(
                    "code-ctx-area-def",
                    IconName::CornerDownRight,
                    "跳转到定义 / 调用处",
                    Some("Ctrl+B"),
                    cx,
                    |this, w, cx| {
                        this.trigger_code_navigation(false, w, cx);
                    },
                ))
                .child(self.code_menu_row(
                    "code-ctx-area-impl",
                    IconName::ArrowDownRight,
                    "跳转到实现",
                    Some("Ctrl+Alt+B"),
                    cx,
                    |this, w, cx| {
                        this.trigger_code_navigation(true, w, cx);
                    },
                ))
                .child(self.code_menu_row(
                    "code-ctx-area-usages",
                    IconName::ListTree,
                    "查找用法 / 调用处",
                    Some("Alt+F7"),
                    cx,
                    |this, w, cx| {
                        this.trigger_find_usages(w, cx);
                    },
                ))
                .child(menu_divider());

            panel = if has_selection {
                panel.child(self.code_menu_row(
                    "code-ctx-area-copy",
                    IconName::Copy,
                    "复制",
                    Some("Ctrl+C"),
                    cx,
                    move |_, w, cx| {
                        ed_copy.update(cx, |st, cx| st.focus(w, cx));
                        w.dispatch_action(Box::new(gpui_base::input::Copy), cx);
                    },
                ))
            } else {
                panel.child(code_menu_disabled_row(
                    "code-ctx-area-copy-dis",
                    IconName::Copy,
                    "复制",
                    Some("Ctrl+C"),
                ))
            };

            panel = if !readonly && has_selection {
                panel.child(self.code_menu_row(
                    "code-ctx-area-cut",
                    IconName::Scissors,
                    "剪切",
                    Some("Ctrl+X"),
                    cx,
                    move |_, w, cx| {
                        ed_cut.update(cx, |st, cx| st.focus(w, cx));
                        w.dispatch_action(Box::new(gpui_base::input::Cut), cx);
                    },
                ))
            } else {
                panel.child(code_menu_disabled_row(
                    "code-ctx-area-cut-dis",
                    IconName::Scissors,
                    "剪切",
                    Some("Ctrl+X"),
                ))
            };

            panel = if !readonly {
                panel.child(self.code_menu_row(
                    "code-ctx-area-paste",
                    IconName::ClipboardPaste,
                    "粘贴",
                    Some("Ctrl+V"),
                    cx,
                    move |_, w, cx| {
                        ed_paste.update(cx, |st, cx| st.focus(w, cx));
                        w.dispatch_action(Box::new(gpui_base::input::Paste), cx);
                    },
                ))
            } else {
                panel.child(code_menu_disabled_row(
                    "code-ctx-area-paste-dis",
                    IconName::ClipboardPaste,
                    "粘贴",
                    Some("Ctrl+V"),
                ))
            };

            panel = panel.child(self.code_menu_row(
                "code-ctx-area-select-all",
                IconName::SquareDashed,
                "全选",
                Some("Ctrl+A"),
                cx,
                move |_, w, cx| {
                    ed_all.update(cx, |st, cx| st.focus(w, cx));
                    w.dispatch_action(Box::new(gpui_base::input::SelectAll), cx);
                },
            ));
        }

        panel.into_any_element()
    }

    fn build_diff_area_menu_panel(
        &self,
        path: PathBuf,
        has_selection: bool,
        has_caret: bool,
        is_deleted: bool,
        copy_submenu_open: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let can_reveal = !is_deleted && normalize_host_fs_path(&path).is_some();
        let p_copy_file = path.clone();
        let p_reveal = path;

        let mut panel = menu_panel().min_w(px(244.0));

        panel = if has_selection || has_caret {
            panel.child(self.code_menu_row(
                "code-ctx-diff-copy",
                IconName::Copy,
                if has_selection { "复制" } else { "复制当前行" },
                Some("Ctrl+C"),
                cx,
                |this, _, cx| {
                    this.diff_copy_selection(cx);
                },
            ))
        } else {
            panel.child(code_menu_disabled_row(
                "code-ctx-diff-copy-dis",
                IconName::Copy,
                "复制",
                Some("Ctrl+C"),
            ))
        };

        panel = panel
            .child(self.code_menu_row(
                "code-ctx-diff-select-all",
                IconName::SquareDashed,
                "全选当前侧",
                Some("Ctrl+A"),
                cx,
                |this, _, cx| {
                    this.diff_select_all(cx);
                },
            ))
            .child(menu_divider())
            .child(self.code_menu_row(
                "code-ctx-diff-def",
                IconName::CornerDownRight,
                "跳转到定义 / 调用处",
                Some("Ctrl+B"),
                cx,
                |this, w, cx| {
                    this.diff_trigger_code_navigation(
                        super::lsp::CodeNavMode::DeclarationOrUsages,
                        w,
                        cx,
                    );
                },
            ))
            .child(self.code_menu_row(
                "code-ctx-diff-impl",
                IconName::ArrowDownRight,
                "跳转到实现",
                Some("Ctrl+Alt+B"),
                cx,
                |this, w, cx| {
                    this.diff_trigger_code_navigation(
                        super::lsp::CodeNavMode::Implementations,
                        w,
                        cx,
                    );
                },
            ))
            .child(self.code_menu_row(
                "code-ctx-diff-super",
                IconName::ArrowUpRight,
                "跳转到父类 / 接口",
                Some("Ctrl+U"),
                cx,
                |this, w, cx| {
                    this.diff_trigger_code_navigation(super::lsp::CodeNavMode::Super, w, cx);
                },
            ))
            .child(self.code_menu_row(
                "code-ctx-diff-usages",
                IconName::ListTree,
                "查找用法 / 调用处",
                Some("Alt+F7"),
                cx,
                |this, w, cx| {
                    this.diff_trigger_code_navigation(super::lsp::CodeNavMode::Usages, w, cx);
                },
            ));

        panel = if !is_deleted {
            panel.child(self.code_menu_row(
                "code-ctx-diff-open-source",
                IconName::FileCode,
                "跳转到源码",
                Some("F4"),
                cx,
                |this, w, cx| {
                    this.diff_jump_to_source(w, cx);
                },
            ))
        } else {
            panel.child(code_menu_disabled_row(
                "code-ctx-diff-open-source-dis",
                IconName::FileCode,
                "跳转到源码",
                Some("F4"),
            ))
        };

        panel = panel
            .child(menu_divider())
            .child(self.code_menu_colored_row(
                "code-ctx-diff-quote",
                (IconName::Sparkles, ACCENT_BLUE),
                "引用到 Agent 对话",
                Some("Ctrl+L"),
                cx,
                |this, _, cx| {
                    this.diff_quote_to_agent(cx);
                },
            ))
            .child(self.code_menu_copy_submenu_trigger(copy_submenu_open, cx));

        if can_reveal {
            panel = panel
                .child(self.code_menu_row(
                    "code-ctx-diff-copy-file",
                    IconName::ClipboardCopy,
                    "复制文件",
                    None,
                    cx,
                    move |this, _, cx| {
                        this.copy_file_to_os_clipboard(p_copy_file.clone(), false, cx);
                    },
                ))
                .child(self.code_menu_row(
                    "code-ctx-diff-reveal",
                    IconName::FolderOpen,
                    reveal_in_file_manager_label(),
                    None,
                    cx,
                    move |_, _, cx| {
                        reveal_path_in_file_manager(&p_reveal, cx);
                    },
                ));
        }

        panel.into_any_element()
    }

    fn build_commit_file_menu_panel(
        &self,
        path: PathBuf,
        can_reveal: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut panel = menu_panel().min_w(px(210.0));
        if can_reveal {
            let p_open = path.clone();
            let p_copy = path.clone();
            let p_reveal = path;
            panel = panel
                .child(self.code_menu_row(
                    "code-ctx-git-open-source",
                    IconName::FileCode,
                    "打开源文件",
                    None,
                    cx,
                    move |this, w, cx| {
                        this.open_file(p_open.clone(), EditorPane::Primary, None, true, w, cx);
                    },
                ))
                .child(menu_divider())
                .child(self.code_menu_row(
                    "code-ctx-git-copy-file",
                    IconName::ClipboardCopy,
                    "复制文件",
                    None,
                    cx,
                    move |this, _, cx| {
                        this.copy_file_to_os_clipboard(p_copy.clone(), false, cx);
                    },
                ))
                .child(self.code_menu_row(
                    "code-ctx-git-reveal",
                    IconName::FolderOpen,
                    reveal_in_file_manager_label(),
                    None,
                    cx,
                    move |_, _, cx| {
                        reveal_path_in_file_manager(&p_reveal, cx);
                    },
                ));
        } else {
            panel = panel
                .child(code_menu_disabled_row(
                    "code-ctx-git-open-source-dis",
                    IconName::FileCode,
                    "打开源文件",
                    None,
                ))
                .child(menu_divider())
                .child(code_menu_disabled_row(
                    "code-ctx-git-copy-file-dis",
                    IconName::ClipboardCopy,
                    "复制文件",
                    None,
                ))
                .child(code_menu_disabled_row(
                    "code-ctx-git-reveal-dis",
                    IconName::FolderOpen,
                    reveal_in_file_manager_label(),
                    None,
                ));
        }
        panel.into_any_element()
    }
}

/// Converts a UTF-8 byte offset in `text` to a 0-based `(line, utf16_col)` pair.
pub(super) fn byte_offset_to_utf16_line_col(text: &str, offset: usize) -> (u32, u32) {
    let mut clamped = offset.min(text.len());
    while clamped > 0 && !text.is_char_boundary(clamped) {
        clamped -= 1;
    }
    let prefix = &text[..clamped];
    let line = prefix.bytes().filter(|&b| b == b'\n').count() as u32;
    let line_start = prefix.rfind('\n').map_or(0, |idx| idx + 1);
    let col = prefix[line_start..].encode_utf16().count() as u32;
    (line, col)
}

/// Computes `(left_px, top_px)` relative to the editor wrapper for the floating selection
/// quote button using zero-copy Rope slicing (never cloning the full file buffer per frame).
pub(super) fn selection_toolbar_position(editor: &EditorState) -> Option<(f32, f32)> {
    let sel = editor.selected_range();
    if sel.is_empty() {
        return None;
    }
    if !selection_has_non_whitespace(editor.text(), sel.start, sel.end) {
        return None;
    }

    let input_bounds = editor.input_bounds();
    let input_w = f32::from(input_bounds.size.width);
    let input_h = f32::from(input_bounds.size.height);
    if input_w <= 40.0 || input_h <= 40.0 {
        return None;
    }

    let sel_bounds = editor.range_to_bounds(&sel).or_else(|| {
        let pos = editor.cursor_position();
        editor.row_bounds(pos.line as usize)
    })?;

    let rel_x = f32::from(sel_bounds.origin.x - input_bounds.origin.x);
    let rel_top = f32::from(sel_bounds.origin.y - input_bounds.origin.y);
    let rel_bottom = rel_top + f32::from(sel_bounds.size.height);
    let gutter_w = f32::from(editor.line_number_width());
    crate::views::agent_stage::compute_quote_bubble_anchor(
        crate::views::agent_stage::QuoteBubbleBounds {
            sel_left: rel_x,
            sel_top: rel_top,
            sel_bottom: rel_bottom,
            container_w: input_w,
            container_h: input_h,
            min_x: gutter_w + 10.0,
        },
    )
}

/// Computes the compact `"File.java:12-20"` label for the floating selection quote button
/// in O(log N) directly from the Rope without cloning the file or snippet text per frame.
pub(super) fn selection_chip_label_fast(editor: &EditorState, path: &Path) -> Option<String> {
    let sel = editor.selected_range();
    if sel.is_empty() {
        return None;
    }
    selection_chip_label_for_rope(editor.text(), sel.start, sel.end, path)
}

/// Returns `true` if `[start, end)` in `rope` contains at least one non-whitespace char,
/// clamping offsets to valid UTF-8 char boundaries so multi-byte characters never panic.
fn selection_has_non_whitespace(rope: &Rope, start: usize, end: usize) -> bool {
    let total_bytes = rope.len();
    let start = rope.floor_char_boundary(start.min(total_bytes));
    let end = rope.ceil_char_boundary(end.min(total_bytes));
    if start >= end {
        return false;
    }
    rope.slice(start..end).chars().any(|ch| !ch.is_whitespace())
}

/// Pure Rope implementation of [`selection_chip_label_fast`].
/// Uses raw-byte inspection (`b'\n'` / `b'\r'`) when trimming a trailing line break because
/// `rope.slice(end - 1..end)` panics whenever `end - 1` lands inside a multi-byte UTF-8 character
/// (e.g. selecting a Chinese keyword or a line ending with Chinese text before `\n`).
fn selection_chip_label_for_rope(
    rope: &Rope,
    start: usize,
    end: usize,
    path: &Path,
) -> Option<String> {
    let total_bytes = rope.len();
    let start = rope.floor_char_boundary(start.min(total_bytes));
    let mut end = rope.ceil_char_boundary(end.min(total_bytes));
    if start >= end {
        return None;
    }
    // ASCII `\n` (0x0A) and `\r` (0x0D) never occur as UTF-8 continuation bytes, so raw-byte
    // checks are O(1), UTF-8-boundary-safe, and keep `end` on a valid char boundary.
    if end > start && rope.get_byte(end - 1) == Some(b'\n') {
        end -= 1;
        if end > start && rope.get_byte(end - 1) == Some(b'\r') {
            end -= 1;
        }
    }
    let start_line = rope.offset_to_position(start).line + 1;
    let end_line = rope.offset_to_position(end.max(start)).line + 1;
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string_lossy().into_owned());
    if start_line == end_line {
        Some(format!("{file_name}:{start_line}"))
    } else {
        Some(format!("{file_name}:{start_line}-{end_line}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_helpers_handle_multibyte_utf8_keywords_without_panicking() {
        let text = "fn main() {\n    let keyword = \"中文关键词\";\n    println!(\"完成\");\n}\n";
        let rope = Rope::from_str(text);
        let path = Path::new("/workspace/src/main.rs");

        // Selecting a pure Chinese keyword (ends on a 3-byte UTF-8 character).
        let kw_start = text.find("中文关键词").unwrap();
        let kw_end = kw_start + "中文关键词".len();
        assert!(selection_has_non_whitespace(&rope, kw_start, kw_end));
        assert_eq!(
            selection_chip_label_for_rope(&rope, kw_start, kw_end, path).as_deref(),
            Some("main.rs:2")
        );

        // Mid-character byte offsets must clamp safely rather than panic.
        assert!(selection_has_non_whitespace(
            &rope,
            kw_start + 1,
            kw_end - 1
        ));
        assert_eq!(
            selection_chip_label_for_rope(&rope, kw_start + 1, kw_end - 1, path).as_deref(),
            Some("main.rs:2")
        );
    }

    #[test]
    fn selection_chip_trims_trailing_lf_and_crlf_after_chinese_chars() {
        let path = Path::new("notes.md");

        let lf_text = "第一行中文\n第二行中文\n";
        let lf_rope = Rope::from_str(lf_text);
        let first_line_with_lf = "第一行中文\n".len();
        assert_eq!(
            selection_chip_label_for_rope(&lf_rope, 0, first_line_with_lf, path).as_deref(),
            Some("notes.md:1")
        );
        assert_eq!(
            selection_chip_label_for_rope(&lf_rope, 0, lf_text.len(), path).as_deref(),
            Some("notes.md:1-2")
        );

        let crlf_text = "第一行中文\r\n第二行中文\r\n";
        let crlf_rope = Rope::from_str(crlf_text);
        let first_line_with_crlf = "第一行中文\r\n".len();
        assert_eq!(
            selection_chip_label_for_rope(&crlf_rope, 0, first_line_with_crlf, path).as_deref(),
            Some("notes.md:1")
        );
        assert_eq!(
            selection_chip_label_for_rope(&crlf_rope, 0, crlf_text.len(), path).as_deref(),
            Some("notes.md:1-2")
        );
    }

    #[test]
    fn selection_has_non_whitespace_rejects_empty_and_whitespace() {
        let rope = Rope::from_str("   \t\n  ");
        assert!(!selection_has_non_whitespace(&rope, 0, rope.len()));
        assert!(!selection_has_non_whitespace(&rope, 3, 3));
        assert!(selection_chip_label_for_rope(&rope, 3, 3, Path::new("a.txt")).is_none());
    }

    #[test]
    fn normalize_host_fs_path_strips_windows_verbatim_and_rejects_virtual_uris() {
        assert_eq!(
            normalize_host_fs_path(Path::new("/Users/me/docs/34-text-aigc-novel-check.md")),
            Some(PathBuf::from("/Users/me/docs/34-text-aigc-novel-check.md"))
        );
        assert_eq!(
            normalize_host_fs_path(Path::new(r"\\?\C:\Users\dev\report.md")),
            Some(PathBuf::from(r"C:\Users\dev\report.md"))
        );
        assert_eq!(
            normalize_host_fs_path(Path::new(
                r"\\?\UNC\wsl.localhost\Ubuntu-24.04\home\dev\report.md"
            )),
            Some(PathBuf::from(
                r"\\wsl.localhost\Ubuntu-24.04\home\dev\report.md"
            ))
        );
        assert_eq!(
            normalize_host_fs_path(Path::new(r"\\wsl.localhost\Ubuntu-24.04\home\dev\a.md")),
            Some(PathBuf::from(r"\\wsl.localhost\Ubuntu-24.04\home\dev\a.md"))
        );

        assert!(normalize_host_fs_path(Path::new("")).is_none());
        assert!(normalize_host_fs_path(Path::new("relative/file.md")).is_none());
        assert!(
            normalize_host_fs_path(Path::new("jdt://contents/rt.jar/java/lang/String.class"))
                .is_none()
        );
        assert!(
            normalize_host_fs_path(Path::new("jar:///Users/me/.m2/a.jar!/Foo.class")).is_none()
        );
    }

    #[test]
    fn external_drag_payload_wraps_normalized_host_path_with_dir_flag() {
        let payload = external_drag_payload_for_path(
            Path::new(r"\\?\C:\Users\dev\demo.md"),
            false,
        );
        assert_eq!(
            payload,
            Some(ExternalDragPayload::Files(FileDragPaths::new([(
                PathBuf::from(r"C:\Users\dev\demo.md"),
                false,
            )])))
        );
        assert!(
            external_drag_payload_for_path(Path::new("jdt://contents/a.class"), false).is_none()
        );
    }
}
