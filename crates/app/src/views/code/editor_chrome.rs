//! Editor chrome helpers for `CodeWorkbenchView`: context menus (tabs, source editor,
//! Markdown preview), floating selection toolbar positioning, and zero-copy rope helpers.

use std::path::{Path, PathBuf};

use gpui::{
    App, Context, Entity, ExternalDragPayload, FileDragPaths, IntoElement, ParentElement, Render,
    Styled, WeakEntity, Window, div, px,
};
use gpui_base::input::RopeExt;
use gpui_component::input::EditorState;
use gpui_component::menu::{PopupMenu, PopupMenuItem};
use ropey::Rope;

use crate::theme::{
    ACCENT_BLUE, BG_FLOAT, IconName, RADIUS_MD, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, c, icon,
};
use crate::ui::popover_shadow;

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

/// Shared IDEA-style `"复制路径 / 引用"` submenu attached to project tree rows (files and
/// directories), open tabs, source editors, and Markdown previews, displaying a muted live preview
/// of the exact string that will be copied for every variant.
pub(super) fn append_copy_path_submenu(
    menu: PopupMenu,
    path: PathBuf,
    is_dir: bool,
    view: WeakEntity<CodeWorkbenchView>,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let options: Vec<CopyPathOption> = view
        .upgrade()
        .map(|entity| entity.read(cx).build_copy_path_options(&path, is_dir, cx))
        .unwrap_or_default();

    menu.submenu_with_icon(
        Some(IconName::Copy.into()),
        "复制路径 / 引用",
        window,
        cx,
        move |mut sub, _, _| {
            for option in options.clone() {
                let view_ref = view.clone();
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
                let preview = compact_menu_path_preview(&value, 44);
                sub = sub.item(
                    PopupMenuItem::element(move |_, _| {
                        div()
                            .w_full()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_4()
                            .child(div().flex_shrink_0().child(label))
                            .child(
                                div()
                                    .min_w_0()
                                    .max_w(px(280.0))
                                    .truncate()
                                    .text_size(crate::theme::text_caption())
                                    .text_color(c(TEXT_MUTED))
                                    .child(preview.clone()),
                            )
                    })
                    .icon(item_icon)
                    .on_click(move |_, _, cx| {
                        let _ = view_ref.update(cx, |this, cx| {
                            this.copy_path_value(value.clone(), toast, cx);
                        });
                    }),
                );
            }
            sub.min_w(px(300.0))
        },
    )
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

/// Builds the right-click context menu for a file or directory row in the Project Tree.
pub(super) fn build_tree_row_context_menu(
    menu: PopupMenu,
    path: PathBuf,
    is_dir: bool,
    expanded: bool,
    view: WeakEntity<CodeWorkbenchView>,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let p_primary = path.clone();
    let p_split = path.clone();
    let p_quote = path.clone();
    let p_copy_file = path.clone();
    let p_reveal = path.clone();
    let p_open_sys = path.clone();
    let p_copy = path;
    let can_reveal = normalize_host_fs_path(&p_reveal).is_some();

    let v_primary = view.clone();
    let v_split = view.clone();
    let v_quote = view.clone();
    let v_copy_file = view.clone();
    let v_copy = view.clone();
    let v_refresh = view;

    let menu = if is_dir {
        menu.item(
            PopupMenuItem::new(if expanded { "折叠目录" } else { "展开目录" })
                .icon(if expanded {
                    IconName::ChevronsDownUp
                } else {
                    IconName::ChevronsUpDown
                })
                .on_click(move |_, _, cx| {
                    let _ = v_primary.update(cx, |this, cx| {
                        this.toggle_tree_dir(p_primary.clone(), cx);
                    });
                }),
        )
        .separator()
    } else {
        menu.item(
            PopupMenuItem::new("打开")
                .icon(IconName::FileText)
                .on_click(move |_, w, cx| {
                    let _ = v_primary.update(cx, |this, cx| {
                        this.open_file(p_primary.clone(), this.active_pane, None, true, w, cx);
                    });
                }),
        )
        .item(
            PopupMenuItem::new("向右分屏打开")
                .icon(IconName::Columns2)
                .on_click(move |_, w, cx| {
                    let _ = v_split.update(cx, |this, cx| {
                        this.split_open(
                            p_split.clone(),
                            this.active_pane,
                            SplitDirection::Right,
                            false,
                            w,
                            cx,
                        );
                    });
                }),
        )
        .item(
            PopupMenuItem::new("引用到 Agent 对话 (Ctrl+L)")
                .icon(IconName::Sparkles)
                .on_click(move |_, _, cx| {
                    let _ = v_quote.update(cx, |this, cx| {
                        this.quote_file_to_agent(Some(p_quote.clone()), cx);
                    });
                }),
        )
        .separator()
    };

    let mut menu = menu
        .item(
            PopupMenuItem::new("复制文件")
                .icon(IconName::ClipboardCopy)
                .disabled(!can_reveal)
                .on_click(move |_, _, cx| {
                    let _ = v_copy_file.update(cx, |this, cx| {
                        this.copy_file_to_os_clipboard(p_copy_file.clone(), is_dir, cx);
                    });
                }),
        )
        .item(
            PopupMenuItem::new(reveal_in_file_manager_label())
                .icon(IconName::FolderOpen)
                .disabled(!can_reveal)
                .on_click(move |_, _, cx| {
                    reveal_path_in_file_manager(&p_reveal, cx);
                }),
        );
    if !is_dir {
        menu = menu.item(
            PopupMenuItem::new("使用系统默认程序打开")
                .icon(IconName::ExternalLink)
                .disabled(!can_reveal)
                .on_click(move |_, _, cx| {
                    open_path_with_system_app(&p_open_sys, cx);
                }),
        );
    }

    append_copy_path_submenu(menu, p_copy, is_dir, v_copy, window, cx)
        .separator()
        .item(
            PopupMenuItem::new("刷新项目树")
                .icon(IconName::RefreshCw)
                .on_click(move |_, _, cx| {
                    let _ = v_refresh.update(cx, |this, cx| {
                        this.rebuild_tree(None, cx);
                    });
                }),
        )
        .min_w(px(210.0))
}

/// Builds the right-click context menu for an open editor tab.
#[allow(clippy::too_many_arguments)]
pub(super) fn build_tab_context_menu(
    menu: PopupMenu,
    path: PathBuf,
    pane: EditorPane,
    has_others: bool,
    has_left: bool,
    has_right: bool,
    view: WeakEntity<CodeWorkbenchView>,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let p_close = path.clone();
    let p_other = path.clone();
    let p_left = path.clone();
    let p_right = path.clone();
    let p_copy_file = path.clone();
    let p_reveal = path.clone();
    let p_open_sys = path.clone();
    let p_copy = path.clone();
    let p_quote = path.clone();
    let can_reveal = normalize_host_fs_path(&p_reveal).is_some();
    let p_split_right = path.clone();
    let p_move_right = path.clone();
    let p_split_down = path.clone();
    let p_move_down = path;

    let v_close = view.clone();
    let v_other = view.clone();
    let v_all = view.clone();
    let v_left = view.clone();
    let v_right = view.clone();
    let v_copy_file = view.clone();
    let v_copy = view.clone();
    let v_quote = view.clone();
    let v_split_right = view.clone();
    let v_move_right = view.clone();
    let v_split_down = view.clone();
    let v_move_down = view;

    let menu = menu
        .item(
            PopupMenuItem::element(|_, _| {
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_6()
                    .child("关闭")
                    .child(
                        div()
                            .text_size(crate::theme::text_caption())
                            .text_color(c(TEXT_MUTED))
                            .child("Ctrl+W"),
                    )
            })
            .icon(IconName::X)
            .on_click(move |_, w, cx| {
                let _ = v_close.update(cx, |this, cx| {
                    this.close_tab(&p_close, pane, w, cx);
                });
            }),
        )
        .item(
            PopupMenuItem::new("关闭其他标签")
                .icon(IconName::CopyX)
                .disabled(!has_others)
                .on_click(move |_, w, cx| {
                    let _ = v_other.update(cx, |this, cx| {
                        this.close_other_tabs(&p_other, pane, w, cx);
                    });
                }),
        )
        .item(
            PopupMenuItem::new("关闭全部标签")
                .icon(IconName::CircleX)
                .on_click(move |_, w, cx| {
                    let _ = v_all.update(cx, |this, cx| {
                        this.close_all_tabs(pane, w, cx);
                    });
                }),
        )
        .item(
            PopupMenuItem::new("关闭左侧标签")
                .icon(IconName::ArrowLeftToLine)
                .disabled(!has_left)
                .on_click(move |_, w, cx| {
                    let _ = v_left.update(cx, |this, cx| {
                        this.close_tabs_to_left(&p_left, pane, w, cx);
                    });
                }),
        )
        .item(
            PopupMenuItem::new("关闭右侧标签")
                .icon(IconName::ArrowRightToLine)
                .disabled(!has_right)
                .on_click(move |_, w, cx| {
                    let _ = v_right.update(cx, |this, cx| {
                        this.close_tabs_to_right(&p_right, pane, w, cx);
                    });
                }),
        )
        .separator()
        .item(
            PopupMenuItem::new("复制文件")
                .icon(IconName::ClipboardCopy)
                .disabled(!can_reveal)
                .on_click(move |_, _, cx| {
                    let _ = v_copy_file.update(cx, |this, cx| {
                        this.copy_file_to_os_clipboard(p_copy_file.clone(), false, cx);
                    });
                }),
        )
        .item(
            PopupMenuItem::new(reveal_in_file_manager_label())
                .icon(IconName::FolderOpen)
                .disabled(!can_reveal)
                .on_click(move |_, _, cx| {
                    reveal_path_in_file_manager(&p_reveal, cx);
                }),
        )
        .item(
            PopupMenuItem::new("使用系统默认程序打开")
                .icon(IconName::ExternalLink)
                .disabled(!can_reveal)
                .on_click(move |_, _, cx| {
                    open_path_with_system_app(&p_open_sys, cx);
                }),
        );

    append_copy_path_submenu(menu, p_copy, false, v_copy, window, cx)
        .item(
            PopupMenuItem::new("引用到 Agent 对话 (Ctrl+L)")
                .icon(IconName::Sparkles)
                .on_click(move |_, _, cx| {
                    let _ = v_quote.update(cx, |this, cx| {
                        this.quote_file_to_agent(Some(p_quote.clone()), cx);
                    });
                }),
        )
        .separator()
        .item(
            PopupMenuItem::new("向右分屏")
                .icon(IconName::Columns2)
                .on_click(move |_, w, cx| {
                    let _ = v_split_right.update(cx, |this, cx| {
                        this.split_open(
                            p_split_right.clone(),
                            pane,
                            SplitDirection::Right,
                            false,
                            w,
                            cx,
                        );
                    });
                }),
        )
        .item(
            PopupMenuItem::new("向右分屏并移动")
                .icon(IconName::PanelRight)
                .on_click(move |_, w, cx| {
                    let _ = v_move_right.update(cx, |this, cx| {
                        this.split_open(
                            p_move_right.clone(),
                            pane,
                            SplitDirection::Right,
                            true,
                            w,
                            cx,
                        );
                    });
                }),
        )
        .item(
            PopupMenuItem::new("向下分屏")
                .icon(IconName::Rows2)
                .on_click(move |_, w, cx| {
                    let _ = v_split_down.update(cx, |this, cx| {
                        this.split_open(
                            p_split_down.clone(),
                            pane,
                            SplitDirection::Down,
                            false,
                            w,
                            cx,
                        );
                    });
                }),
        )
        .item(
            PopupMenuItem::new("向下分屏并移动")
                .icon(IconName::PanelBottom)
                .on_click(move |_, w, cx| {
                    let _ = v_move_down.update(cx, |this, cx| {
                        this.split_open(
                            p_move_down.clone(),
                            pane,
                            SplitDirection::Down,
                            true,
                            w,
                            cx,
                        );
                    });
                }),
        )
        .min_w(px(195.0))
}

/// Builds the GPUI `PopupMenu` for source editor and Markdown preview right-clicks.
/// Uses `PopupMenu` (via `ContextMenuExt`) instead of Win32 `NativeMenu` so right-clicking works
/// consistently across source, split, and preview modes regardless of editor focus.
pub(super) fn build_code_area_context_menu(
    menu: PopupMenu,
    path: PathBuf,
    editor: Option<Entity<EditorState>>,
    readonly: bool,
    view: WeakEntity<CodeWorkbenchView>,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let p_quote = path.clone();
    let p_reload = path.clone();
    let p_copy_file = path.clone();
    let p_reveal = path.clone();
    let can_reveal = normalize_host_fs_path(&p_reveal).is_some();
    let v_quote = view.clone();
    let v_copy_file = view.clone();
    let v_reload = view.clone();

    let menu = menu
        .item(
            PopupMenuItem::new("引用到 Agent 对话 (Ctrl+L)")
                .icon(IconName::Sparkles)
                .on_click(move |_, _, cx| {
                    let _ = v_quote.update(cx, |this, cx| {
                        this.quote_file_to_agent(Some(p_quote.clone()), cx);
                    });
                }),
        )
        .item(
            PopupMenuItem::new("复制文件")
                .icon(IconName::ClipboardCopy)
                .disabled(!can_reveal)
                .on_click(move |_, _, cx| {
                    let _ = v_copy_file.update(cx, |this, cx| {
                        this.copy_file_to_os_clipboard(p_copy_file.clone(), false, cx);
                    });
                }),
        )
        .item(
            PopupMenuItem::new(reveal_in_file_manager_label())
                .icon(IconName::FolderOpen)
                .disabled(!can_reveal)
                .on_click(move |_, _, cx| {
                    reveal_path_in_file_manager(&p_reveal, cx);
                }),
        )
        .item(
            PopupMenuItem::new("从磁盘重新加载")
                .icon(IconName::RefreshCw)
                .on_click(move |_, window, cx| {
                    let _ = v_reload.update(cx, |this, cx| {
                        this.force_reload_buffer_from_disk(p_reload.clone(), window, cx);
                    });
                }),
        );

    let p_find = path.clone();
    let p_replace = path.clone();
    let mut menu = append_copy_path_submenu(menu, path, false, view.clone(), window, cx);

    if let Some(ed) = editor {
        let v_find = view.clone();
        let v_replace = view.clone();
        let v_def = view.clone();
        let v_impl = view.clone();
        let v_usages = view;
        let ed_copy = ed.clone();
        let ed_cut = ed.clone();
        let ed_paste = ed.clone();
        let ed_all = ed.clone();
        let has_selection = !ed.read(cx).selected_range().is_empty();

        menu = menu
            .separator()
            .item(
                PopupMenuItem::new("文件内查找 (Ctrl+F)")
                    .icon(IconName::Search)
                    .on_click(move |_, w, cx| {
                        let _ = v_find.update(cx, |this, cx| {
                            this.open_editor_search_for_path(p_find.clone(), false, w, cx);
                        });
                    }),
            )
            .item(
                PopupMenuItem::new("文件内替换 (Ctrl+R)")
                    .icon(IconName::Replace)
                    .disabled(readonly)
                    .on_click(move |_, w, cx| {
                        let _ = v_replace.update(cx, |this, cx| {
                            this.open_editor_search_for_path(p_replace.clone(), true, w, cx);
                        });
                    }),
            )
            .separator()
            .item(
                PopupMenuItem::new("跳转到定义 / 调用处 (Ctrl+B)")
                    .icon(IconName::CornerDownRight)
                    .on_click(move |_, w, cx| {
                        let _ = v_def.update(cx, |this, cx| {
                            this.trigger_code_navigation(false, w, cx);
                        });
                    }),
            )
            .item(
                PopupMenuItem::new("跳转到实现 (Ctrl+Alt+B)")
                    .icon(IconName::ArrowDownRight)
                    .on_click(move |_, w, cx| {
                        let _ = v_impl.update(cx, |this, cx| {
                            this.trigger_code_navigation(true, w, cx);
                        });
                    }),
            )
            .item(
                PopupMenuItem::new("查找用法 / 调用处 (Alt+F7)")
                    .icon(IconName::ListTree)
                    .on_click(move |_, w, cx| {
                        let _ = v_usages.update(cx, |this, cx| {
                            this.trigger_find_usages(w, cx);
                        });
                    }),
            )
            .separator()
            .item(
                PopupMenuItem::new("复制")
                    .icon(IconName::Copy)
                    .disabled(!has_selection)
                    .on_click(move |_, w, cx| {
                        ed_copy.update(cx, |st, cx| st.focus(w, cx));
                        w.dispatch_action(Box::new(gpui_base::input::Copy), cx);
                    }),
            )
            .item(
                PopupMenuItem::new("剪切")
                    .icon(IconName::Scissors)
                    .disabled(readonly || !has_selection)
                    .on_click(move |_, w, cx| {
                        ed_cut.update(cx, |st, cx| st.focus(w, cx));
                        w.dispatch_action(Box::new(gpui_base::input::Cut), cx);
                    }),
            )
            .item(
                PopupMenuItem::new("粘贴")
                    .icon(IconName::ClipboardPaste)
                    .disabled(readonly)
                    .on_click(move |_, w, cx| {
                        ed_paste.update(cx, |st, cx| st.focus(w, cx));
                        w.dispatch_action(Box::new(gpui_base::input::Paste), cx);
                    }),
            )
            .item(
                PopupMenuItem::new("全选")
                    .icon(IconName::SquareDashed)
                    .on_click(move |_, w, cx| {
                        ed_all.update(cx, |st, cx| st.focus(w, cx));
                        w.dispatch_action(Box::new(gpui_base::input::SelectAll), cx);
                    }),
            );
    }

    menu.min_w(px(210.0))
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
