use aio_workbench::PreviewContent;
use gpui::{
    Context, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, img, prelude::FluentBuilder as _, px, relative,
};
use gpui_component::input::Editor;

use crate::app_view::{AioApp, InspectorTab};
use crate::theme::{
    ACCENT_AMBER, ACCENT_BLUE, ACCENT_BLUE_BG, ACCENT_GREEN, ACCENT_RED, BG_ACTIVE, BG_CANVAS,
    BG_CARD, BG_HOVER, BG_PANEL, BORDER_SUBTLE, EDITOR_BG, IconName, SUBBAR_HEIGHT, TEXT_MUTED,
    TEXT_PRIMARY, TEXT_SECONDARY, c, icon, tip,
};
use crate::views::agent_stage::render_diff_block;
use crate::views::workspace_sidebar::InspectorLayout;

impl AioApp {
    pub fn render_inspector(
        &self,
        layout: InspectorLayout,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let path_copied = self.copied_key.as_deref() == Some("preview-path");
        let content_copied = self.copied_key.as_deref() == Some("preview-content");

        let has_iteration = self.current_iteration_session_id().is_some();
        let (header_title, header_path, has_copyable_content, can_toggle_raw) =
            match self.inspector_tab {
                InspectorTab::Changes => (
                    format!("工作区变更 ({})", self.changed_files.len()),
                    None,
                    false,
                    false,
                ),
                InspectorTab::Iteration => ("迭代编排".to_string(), None, false, false),
                InspectorTab::Preview => match &self.preview {
                    Some(PreviewContent::Text { path, is_diff, .. }) => (
                        file_basename(path),
                        Some(path.clone()),
                        true,
                        !*is_diff && (is_markdown_path(path) || is_svg_path(path)),
                    ),
                    Some(PreviewContent::Image { path, .. })
                    | Some(PreviewContent::Ppt { path, .. }) => {
                        (file_basename(path), Some(path.clone()), false, false)
                    }
                    _ => ("文件 / 图片预览".to_string(), None, false, false),
                },
            };
        let is_preview_tab = self.inspector_tab == InspectorTab::Preview;

        layout
            .panel(if is_preview_tab { BG_CANVAS } else { BG_PANEL })
            .child(
                // Single unified subbar header row (no stacked second toolbar)
                div()
                    .h(px(SUBBAR_HEIGHT))
                    .px_4()
                    .rounded_t(px(crate::theme::RADIUS_LG - 1.0))
                    .bg(c(BG_PANEL))
                    .border_b_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap_2()
                            .when(has_iteration, |row| {
                                row.child(
                                    crate::ui::segmented_track()
                                        .child(
                                            crate::ui::segmented_item(
                                                "insp-tab-iter",
                                                self.inspector_tab == InspectorTab::Iteration,
                                            )
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.open_inspector_tab(
                                                    InspectorTab::Iteration,
                                                    cx,
                                                );
                                            }))
                                            .child("迭代"),
                                        )
                                        .child(
                                            crate::ui::segmented_item(
                                                "insp-tab-preview",
                                                self.inspector_tab == InspectorTab::Preview,
                                            )
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.open_inspector_tab(InspectorTab::Preview, cx);
                                            }))
                                            .child("预览"),
                                        )
                                        .child(
                                            crate::ui::segmented_item(
                                                "insp-tab-changes",
                                                self.inspector_tab == InspectorTab::Changes,
                                            )
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.open_inspector_tab(InspectorTab::Changes, cx);
                                            }))
                                            .child("变更"),
                                        ),
                                )
                            })
                            .when(!has_iteration, |row| {
                                row.child(
                                    div()
                                        .flex_shrink_0()
                                        .text_size(crate::theme::text_caption())
                                        .line_height(crate::theme::lh_caption())
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                        .text_color(c(TEXT_PRIMARY))
                                        .child(header_title),
                                )
                            })
                            .when_some(
                                is_preview_tab.then_some(self.preview_target_range).flatten(),
                                |d, (start, end)| {
                                    let badge = if start == end {
                                        format!("L{start}")
                                    } else {
                                        format!("L{start}-{end}")
                                    };
                                    d.child(
                                        div()
                                            .flex_shrink_0()
                                            .px_1p5()
                                            .py(px(1.0))
                                            .rounded_sm()
                                            .bg(c(ACCENT_BLUE_BG))
                                            .text_size(crate::theme::text_micro())
                                            .text_color(c(ACCENT_BLUE))
                                            .child(badge),
                                    )
                                },
                            )
                            .when_some(header_path, |d, full_path| {
                                let short_dir = shorten_parent_dir(&full_path)
                                    .unwrap_or_else(|| full_path.clone());
                                d.child(
                                    div()
                                        .id("preview-header-path")
                                        .min_w_0()
                                        .px_1p5()
                                        .py_0p5()
                                        .rounded_sm()
                                        .cursor_pointer()
                                        .hover(|s| s.bg(c(BG_HOVER)).text_color(c(TEXT_SECONDARY)))
                                        .tooltip(tip("点击复制完整文件路径"))
                                        .flex()
                                        .items_center()
                                        .gap_1()
                                        .text_size(crate::theme::text_caption())
                                        .text_color(if path_copied {
                                            c(ACCENT_GREEN)
                                        } else {
                                            c(TEXT_MUTED)
                                        })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.copy_text_with_feedback(
                                                "preview-path",
                                                full_path.clone(),
                                                Some("已复制文件路径"),
                                                cx,
                                            );
                                        }))
                                        .child(div().min_w_0().truncate().child(if path_copied {
                                            "已复制路径".to_string()
                                        } else {
                                            short_dir
                                        })),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap_1()
                            .when_some(
                                is_preview_tab
                                    .then(|| {
                                        let sid = self.selected_session_id.clone()?;
                                        match &self.preview {
                                            Some(PreviewContent::Text {
                                                path,
                                                is_diff: false,
                                                ..
                                            }) => Some((
                                                sid,
                                                path.clone(),
                                                self.preview_target_range.map(|(s, _)| s),
                                                true,
                                            )),
                                            Some(PreviewContent::Ppt { path, .. }) => {
                                                Some((sid, path.clone(), None, false))
                                            }
                                            _ => None,
                                        }
                                    })
                                    .flatten(),
                                |d, (sid_code, file_path, start_line, show_diff_btn)| {
                                    let norm_preview = file_path.replace('\\', "/");
                                    let is_changed = self.changed_files.iter().any(|cf| {
                                        let norm_cf = cf.path.replace('\\', "/");
                                        norm_preview == norm_cf
                                            || norm_preview.ends_with(&format!("/{norm_cf}"))
                                    });
                                    let sid_diff = sid_code.clone();
                                    let file_diff = file_path.clone();
                                    d.when(show_diff_btn, |d| {
                                        d.child(
                                            div()
                                                .id("preview-open-diff-in-code")
                                                .h(px(22.0))
                                                .px_2()
                                                .rounded_sm()
                                                .cursor_pointer()
                                                .bg(if is_changed {
                                                    c(ACCENT_BLUE_BG)
                                                } else {
                                                    c(BG_PANEL)
                                                })
                                                .hover(|s| {
                                                    s.bg(c(BG_HOVER)).text_color(c(TEXT_PRIMARY))
                                                })
                                                .tooltip(tip(
                                                    "直接跳转到 IDEA 并排代码对比并定位到该处变更",
                                                ))
                                                .flex()
                                                .items_center()
                                                .gap_1()
                                                .text_size(crate::theme::text_caption())
                                                .text_color(if is_changed {
                                                    c(ACCENT_BLUE)
                                                } else {
                                                    c(TEXT_SECONDARY)
                                                })
                                                .on_click(cx.listener(move |this, _, window, cx| {
                                                    this.open_session_diff_in_code(
                                                        &sid_diff,
                                                        file_diff.clone(),
                                                        start_line,
                                                        window,
                                                        cx,
                                                    );
                                                }))
                                                .child(
                                                    icon(IconName::FileDiff, 11.5).text_color(
                                                        if is_changed {
                                                            c(ACCENT_BLUE)
                                                        } else {
                                                            c(TEXT_SECONDARY)
                                                        },
                                                    ),
                                                )
                                                .child("对比变更"),
                                        )
                                    })
                                    .child(
                                        div()
                                            .id("preview-open-in-code")
                                            .h(px(22.0))
                                            .px_2()
                                            .rounded_sm()
                                            .cursor_pointer()
                                            .bg(c(BG_PANEL))
                                            .hover(|s| s.bg(c(BG_HOVER)).text_color(c(TEXT_PRIMARY)))
                                            .tooltip(tip("在工作区中打开对应目录 / Worktree 并定位到此文件"))
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .text_size(crate::theme::text_caption())
                                            .text_color(c(TEXT_SECONDARY))
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.open_session_in_code(
                                                    &sid_code,
                                                    Some((file_path.clone(), start_line)),
                                                    window,
                                                    cx,
                                                );
                                            }))
                                            .child(
                                                icon(IconName::FolderOpen, 11.5)
                                                    .text_color(c(TEXT_SECONDARY)),
                                            )
                                            .child("工作区打开"),
                                    )
                                },
                            )
                            .when(
                                matches!(
                                    &self.preview,
                                    Some(PreviewContent::Text {
                                        path,
                                        is_diff: false,
                                        ..
                                    }) if self.preview_raw || !(is_markdown_path(path) || is_svg_path(path))
                                ),
                                |d| {
                                    d.child(
                                        div()
                                            .id("preview-wrap-toggle")
                                            .h(px(22.0))
                                            .px_2()
                                            .rounded_sm()
                                            .cursor_pointer()
                                            .bg(if self.preview_soft_wrap {
                                                c(BG_ACTIVE)
                                            } else {
                                                c(BG_PANEL)
                                            })
                                            .hover(|s| s.bg(c(BG_HOVER)).text_color(c(TEXT_PRIMARY)))
                                            .tooltip(tip(if self.preview_soft_wrap {
                                                "关闭自动换行（横向滚动查看长行）"
                                            } else {
                                                "开启自动换行（完整显示长行代码）"
                                            }))
                                            .flex()
                                            .items_center()
                                            .text_size(crate::theme::text_caption())
                                            .text_color(if self.preview_soft_wrap {
                                                c(TEXT_PRIMARY)
                                            } else {
                                                c(TEXT_SECONDARY)
                                            })
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.preview_soft_wrap = !this.preview_soft_wrap;
                                                let wrap = this.preview_soft_wrap;
                                                this.preview_editor.update(cx, |st, cx| {
                                                    st.set_soft_wrap(wrap, window, cx);
                                                });
                                                cx.notify();
                                            }))
                                            .child("换行"),
                                    )
                                },
                            )
                            .when(can_toggle_raw, |d| {
                                d.child(
                                    div()
                                        .id("preview-raw-toggle")
                                        .h(px(22.0))
                                        .px_2()
                                        .rounded_sm()
                                        .cursor_pointer()
                                        .bg(if self.preview_raw {
                                            c(BG_ACTIVE)
                                        } else {
                                            c(BG_PANEL)
                                        })
                                        .hover(|s| s.bg(c(BG_HOVER)).text_color(c(TEXT_PRIMARY)))
                                        .flex()
                                        .items_center()
                                        .text_size(crate::theme::text_caption())
                                        .text_color(c(TEXT_SECONDARY))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.preview_raw = !this.preview_raw;
                                            cx.notify();
                                        }))
                                        .child(if self.preview_raw { "渲染" } else { "原文" }),
                                )
                            })
                            .when(has_copyable_content, |d| {
                                d.child(
                                    div()
                                        .id("preview-copy-content")
                                        .h(px(22.0))
                                        .px_2()
                                        .rounded_sm()
                                        .cursor_pointer()
                                        .hover(|s| s.bg(c(BG_HOVER)))
                                        .tooltip(tip(match &self.preview {
                                            Some(PreviewContent::Text {
                                                path,
                                                is_diff: false,
                                                ..
                                            }) if is_svg_path(path) => "复制 SVG 源码",
                                            _ => "复制全文内容",
                                        }))
                                        .flex()
                                        .items_center()
                                        .gap_1()
                                        .text_size(crate::theme::text_caption())
                                        .text_color(if content_copied {
                                            c(ACCENT_GREEN)
                                        } else {
                                            c(TEXT_MUTED)
                                        })
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            if let Some(PreviewContent::Text { content, .. }) =
                                                &this.preview
                                            {
                                                let text = content.clone();
                                                this.copy_text_with_feedback(
                                                    "preview-content",
                                                    text,
                                                    Some("已复制文件内容"),
                                                    cx,
                                                );
                                            }
                                        }))
                                        .child(
                                            icon(
                                                if content_copied {
                                                    IconName::Check
                                                } else {
                                                    IconName::Copy
                                                },
                                                11.0,
                                            )
                                            .text_color(if content_copied {
                                                c(ACCENT_GREEN)
                                            } else {
                                                c(TEXT_MUTED)
                                            }),
                                        )
                                        .child(if content_copied { "已复制" } else { "复制" }),
                                )
                            })
                            .child(
                                div()
                                    .id("close-inspector-btn")
                                    .w(px(22.0))
                                    .h(px(22.0))
                                    .rounded_sm()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(c(BG_HOVER)))
                                    .tooltip(tip("关闭侧边面板"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.inspector_open = false;
                                        cx.notify();
                                    }))
                                    .child(icon(IconName::X, 13.0).text_color(c(TEXT_MUTED))),
                            ),
                    ),
            )
            .child(match self.inspector_tab {
                InspectorTab::Preview => self.render_preview_body(cx).into_any_element(),
                InspectorTab::Changes => self.render_changes_body(cx).into_any_element(),
                InspectorTab::Iteration => self.render_iteration_body(cx).into_any_element(),
            })
    }

    fn render_preview_body(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let weak_app = cx.entity().downgrade();

        // Reuse the OpenIDEA tree-sitter Islands Dark readonly Editor for code/plain/raw previews
        // so syntax highlighting, line numbers, folding, Ctrl+F search, and jump-to-line work identically
        // to the Code Workbench.
        if let Some(PreviewContent::Text {
            path,
            is_diff: false,
            ..
        }) = &self.preview
        {
            let use_code_editor = self.preview_raw || !(is_markdown_path(path) || is_svg_path(path));
            if use_code_editor {
                return div()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .bg(c(EDITOR_BG))
                    .overflow_hidden()
                    .child(
                        Editor::new(&self.preview_editor)
                            .h(relative(1.0))
                            .size_full()
                            .appearance(false)
                            .bordered(false)
                            .readonly(true),
                    )
                    .into_any_element();
            }
        }

        // Full-height interactive PPT viewer inside the right-side Inspector split pane
        if matches!(&self.preview, Some(PreviewContent::Ppt { .. }))
            && let Some(viewer) = self.inspector_ppt_viewer.clone()
        {
            return div()
                .flex_1()
                .min_h_0()
                .min_w_0()
                .w_full()
                .overflow_hidden()
                .child(viewer)
                .into_any_element();
        }

        // Full-height interactive SVG canvas (no outer document scroll fighting 2D pan/zoom)
        if let Some(PreviewContent::Text {
            path,
            content,
            is_diff: false,
        }) = &self.preview
            && is_svg_path(path)
        {
            return crate::views::mermaid::render_svg_preview_pane(
                format!("inspector-svg-{path}"),
                content,
                cx,
            );
        }

        // Full-bleed borderless reading canvas for Markdown, diffs, images, and errors
        div()
            .flex_1()
            .min_h_0()
            .id("preview-scroll")
            .overflow_y_scroll()
            .bg(c(BG_CANVAS))
            .px_5()
            .py_4()
            .child(match &self.preview {
                None => div()
                    .py_8()
                    .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                    .text_color(c(TEXT_MUTED))
                    .child("点击对话中的文件路径、图片或右侧变更文件，即可在此格式化预览。拖拽左边缘可自由调宽。")
                    .into_any_element(),
                Some(PreviewContent::Image { host_path, .. }) => div()
                    .w_full()
                    .child(
                        img(host_path.clone())
                            .w_full()
                            .rounded_lg()
                            .border_1()
                            .border_color(c(BORDER_SUBTLE)),
                    )
                    .into_any_element(),
                Some(PreviewContent::Ppt { path, .. }) => div()
                    .py_8()
                    .text_size(crate::theme::text_caption())
                    .line_height(crate::theme::lh_caption())
                    .text_color(c(TEXT_MUTED))
                    .child(format!("正在准备 PPT 预览：{path}"))
                    .into_any_element(),
                Some(PreviewContent::Text {
                    path,
                    content,
                    is_diff,
                }) => {
                    let parent_dir = std::path::Path::new(path)
                        .parent()
                        .map(|p| p.to_string_lossy().into_owned())
                        .unwrap_or_default();

                    if *is_diff {
                        render_diff_block(content).into_any_element()
                    } else {
                        let base_dir = parent_dir;
                        let md_el = crate::views::markdown::render_markdown_with_mermaid_links(
                            &self.preview_markdown_cache,
                            &format!("preview-md-{path}"),
                            content,
                            move |target, window, cx| {
                                if target.starts_with("http://") || target.starts_with("https://") {
                                    cx.open_url(&target);
                                    return;
                                }
                                let resolved = if target.starts_with('/')
                                    || target.starts_with("file://")
                                    || base_dir.is_empty()
                                {
                                    target
                                } else {
                                    format!(
                                        "{}/{}",
                                        base_dir.trim_end_matches('/'),
                                        target.trim_start_matches("./")
                                    )
                                };
                                if let Some(app) = weak_app.upgrade() {
                                    app.update(cx, |this, cx| {
                                        this.open_preview(resolved, false, window, cx);
                                    });
                                }
                            },
                            cx,
                        );
                        div()
                            .w_full()
                            .text_size(crate::theme::text_body())
                            .line_height(crate::theme::lh_body())
                            .text_color(c(TEXT_PRIMARY))
                            .child(md_el)
                            .into_any_element()
                    }
                }
                Some(PreviewContent::Error { path, message }) => div()
                    .p_3()
                    .rounded_lg()
                    .bg(c(BG_CARD))
                    .border_1()
                    .border_color(c(ACCENT_RED))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption()).text_color(c(ACCENT_RED)).child(path.clone()))
                    .child(
                        div()
                            .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                            .text_color(c(TEXT_MUTED))
                            .child(message.clone()),
                    )
                    .into_any_element(),
            })
            .into_any_element()
    }

    fn render_changes_body(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex_1()
            .id("changes-scroll")
            .overflow_y_scroll()
            .p_3()
            .flex()
            .flex_col()
            .gap_1()
            .when(self.changed_files.is_empty(), |d| {
                d.child(
                    div()
                        .p_3()
                        .rounded_lg()
                        .bg(c(BG_CARD))
                        .border_1()
                        .border_color(c(BORDER_SUBTLE))
                        .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                        .text_color(c(TEXT_MUTED))
                        .child("当前工作区暂无未提交变更。"),
                )
            })
            .children(self.changed_files.iter().enumerate().map(|(i, f)| {
                let rel = f.path.clone();
                let rel_inline = f.path.clone();
                let sid_opt = self.selected_session_id.clone();
                div()
                    .id(SharedString::from(format!("chg-{i}")))
                    .px_2p5()
                    .py_1p5()
                    .rounded_md()
                    .bg(c(BG_CARD))
                    .border_1()
                    .border_color(c(BORDER_SUBTLE))
                    .cursor_pointer()
                    .hover(|s| s.bg(c(BG_HOVER)))
                    .tooltip(tip("点击直接打开 IDEA 并排代码对比并定位到变更处"))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if let Some(ref sid) = sid_opt {
                            this.open_session_diff_in_code(sid, rel.clone(), None, window, cx);
                        } else {
                            this.open_preview(rel.clone(), true, window, cx);
                        }
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                                    .font_weight(gpui::FontWeight::BOLD)
                                    .text_color(c(ACCENT_AMBER))
                                    .child(f.status.clone()),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                                    .text_color(c(TEXT_PRIMARY))
                                    .child(f.path.clone()),
                            ),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("chg-inline-{i}")))
                            .flex_shrink_0()
                            .px_1p5()
                            .py_0p5()
                            .rounded_sm()
                            .hover(|s| s.bg(c(BG_ACTIVE)))
                            .tooltip(tip("在侧栏中快速预览变更"))
                            .text_size(crate::theme::text_micro())
                            .text_color(c(TEXT_MUTED))
                            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                                cx.stop_propagation();
                            })
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.open_preview(rel_inline.clone(), true, window, cx);
                            }))
                            .child("速览"),
                    )
            }))
    }

}

fn is_markdown_path(path: &str) -> bool {
    let lower = file_basename(path).to_ascii_lowercase();
    matches!(
        std::path::Path::new(&lower)
            .extension()
            .and_then(|e| e.to_str()),
        Some("md" | "markdown" | "mdx")
    )
}

fn is_svg_path(path: &str) -> bool {
    let lower = file_basename(path).to_ascii_lowercase();
    matches!(
        std::path::Path::new(&lower)
            .extension()
            .and_then(|e| e.to_str()),
        Some("svg")
    )
}

fn shorten_parent_dir(path: &str) -> Option<String> {
    let parent = std::path::Path::new(path).parent()?.to_string_lossy();
    if parent.is_empty() {
        return None;
    }
    if let Ok(home) = std::env::var("HOME")
        && let Some(rest) = parent.strip_prefix(&home)
    {
        return Some(format!("~{rest}"));
    }
    Some(parent.into_owned())
}

fn file_basename(path: &str) -> String {
    std::path::Path::new(path)
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .unwrap_or_else(|| path.to_string())
}

#[cfg(test)]
mod tests {
    use crate::app_view::parse_preview_target;

    #[test]
    fn parses_file_links_with_hash_and_colon_line_ranges() {
        assert_eq!(
            parse_preview_target("file:///home/dev/Service.java#L468-L485"),
            ("/home/dev/Service.java".to_owned(), Some((468, 485)))
        );
        assert_eq!(
            parse_preview_target("/home/dev/Service.java:468-485"),
            ("/home/dev/Service.java".to_owned(), Some((468, 485)))
        );
        assert_eq!(
            parse_preview_target("/home/dev/Service.java:468:12"),
            ("/home/dev/Service.java".to_owned(), Some((468, 468)))
        );
        assert_eq!(
            parse_preview_target("file:///C:/repo/App.java#L12"),
            ("C:/repo/App.java".to_owned(), Some((12, 12)))
        );
        assert_eq!(
            parse_preview_target(r"C:\repo\App.java"),
            (r"C:\repo\App.java".to_owned(), None)
        );
    }
}
