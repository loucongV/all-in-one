use aio_workbench::PreviewContent;
use gpui::{
    Context, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, img, prelude::FluentBuilder as _, px, relative,
};
use gpui_component::input::Editor;
use gpui_component::text::TextView;

use crate::app_view::{AioApp, InspectorTab};
use crate::theme::{
    ACCENT_AMBER, ACCENT_BLUE, ACCENT_BLUE_BG, ACCENT_GREEN, ACCENT_GREEN_BG, ACCENT_RED,
    BG_ACTIVE, BG_CANVAS, BG_CARD, BG_CHROME, BG_HOVER, BG_PANEL, BORDER_SUBTLE, EDITOR_BG,
    IconName, SUBBAR_HEIGHT, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, c, format_pct,
    format_pct_int, format_tokens, fs, icon, tip,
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

        let (header_title, header_path, copyable_content, can_toggle_raw) = match self.inspector_tab
        {
            InspectorTab::Telemetry => ("监控与遥测".to_string(), None, None, false),
            InspectorTab::Changes => (
                format!("工作区变更 ({})", self.changed_files.len()),
                None,
                None,
                false,
            ),
            InspectorTab::Preview => match &self.preview {
                Some(PreviewContent::Text {
                    path,
                    content,
                    is_diff,
                }) => (
                    file_basename(path),
                    Some(path.clone()),
                    Some(content.clone()),
                    !*is_diff && is_markdown_path(path),
                ),
                Some(PreviewContent::Image { path, .. }) => {
                    (file_basename(path), Some(path.clone()), None, false)
                }
                _ => ("文件 / 图片预览".to_string(), None, None, false),
            },
        };
        let is_preview_tab = self.inspector_tab == InspectorTab::Preview;

        layout
            .panel()
            .overflow_hidden()
            .bg(if is_preview_tab {
                c(BG_CANVAS)
            } else {
                c(BG_PANEL)
            })
            .child(
                // Single unified subbar header row (no stacked second toolbar)
                div()
                    .h(px(SUBBAR_HEIGHT))
                    .px_4()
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
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(c(TEXT_PRIMARY))
                                    .child(header_title),
                            )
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
                                            .text_size(fs(10.5))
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
                                        .text_size(crate::theme::fs(11.0))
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
                                            )),
                                            _ => None,
                                        }
                                    })
                                    .flatten(),
                                |d, (sid_code, file_path, start_line)| {
                                    d.child(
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
                                            .text_size(crate::theme::fs(11.0))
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
                                    }) if self.preview_raw || !is_markdown_path(path)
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
                                            .text_size(crate::theme::fs(11.0))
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
                                        .text_size(crate::theme::fs(11.0))
                                        .text_color(c(TEXT_SECONDARY))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.preview_raw = !this.preview_raw;
                                            cx.notify();
                                        }))
                                        .child(if self.preview_raw { "渲染" } else { "原文" }),
                                )
                            })
                            .when_some(copyable_content, |d, text_to_copy| {
                                d.child(
                                    div()
                                        .id("preview-copy-content")
                                        .h(px(22.0))
                                        .px_2()
                                        .rounded_sm()
                                        .cursor_pointer()
                                        .hover(|s| s.bg(c(BG_HOVER)))
                                        .tooltip(tip("复制全文内容"))
                                        .flex()
                                        .items_center()
                                        .gap_1()
                                        .text_size(crate::theme::fs(11.0))
                                        .text_color(if content_copied {
                                            c(ACCENT_GREEN)
                                        } else {
                                            c(TEXT_MUTED)
                                        })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.copy_text_with_feedback(
                                                "preview-content",
                                                text_to_copy.clone(),
                                                Some("已复制文件内容"),
                                                cx,
                                            );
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
                InspectorTab::Telemetry => self.render_telemetry_cards(cx).into_any_element(),
                InspectorTab::Preview => self.render_preview_body(cx).into_any_element(),
                InspectorTab::Changes => self.render_changes_body(cx).into_any_element(),
            })
    }

    fn render_telemetry_cards(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let report = self.current_report();
        let state = report.state();
        let ready = report.ready();
        let health = report.health;
        let quota = report.quota;
        let snap = self.current_snapshot();

        let (ctx_used, ctx_size, in_tok, out_tok, thought_tok, cache_tok, msg_count) = match &snap {
            Some(s) => (
                s.record.context_used,
                s.record.context_size,
                s.record.total_input_tokens,
                s.record.total_output_tokens,
                s.record.total_thought_tokens,
                s.record.total_cached_tokens,
                s.timeline.len(),
            ),
            None => (0, 0, 0, 0, 0, 0, 0),
        };
        let ctx_ratio = if ctx_size > 0 {
            (ctx_used as f64 / ctx_size as f64).clamp(0.0, 1.0)
        } else {
            0.0
        };

        div()
            .flex_1()
            .id("telemetry-scroll")
            .overflow_y_scroll()
            .p_3()
            .flex()
            .flex_col()
            .gap_2p5()
            .child(
                // Card 1: Agent Runtime Card (inspired by iShell Pro 'Ub api-01 · 运行正常')
                div()
                    .p_3()
                    .rounded_lg()
                    .bg(c(BG_CARD))
                    .border_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2p5()
                            .child(
                                div()
                                    .w(px(32.0))
                                    .h(px(32.0))
                                    .rounded_md()
                                    .bg(c(BG_ACTIVE))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(crate::theme::agent_icon(self.current_scope().0, 23.)),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_0p5()
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(gpui::FontWeight::SEMIBOLD)
                                            .text_color(c(TEXT_PRIMARY))
                                            .child(format!(
                                                "{} {}",
                                                self.current_scope().0.name(),
                                                health.version.as_deref().unwrap_or("CLI")
                                            )),
                                    )
                                    .child(
                                        div().text_size(crate::theme::fs(11.0)).text_color(c(TEXT_MUTED)).child(
                                            health
                                                .tier_name
                                                .clone()
                                                .unwrap_or_else(|| "复用原生登录态".to_string()),
                                        ),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .px_2()
                            .py_0p5()
                            .rounded_full()
                            .bg(c(ACCENT_GREEN_BG))
                            .flex()
                            .items_center()
                            .gap_1()
                            .text_size(crate::theme::fs(11.0))
                            .text_color(if ready {
                                c(ACCENT_GREEN)
                            } else {
                                c(ACCENT_RED)
                            })
                            .child("●")
                            .child(state),
                    ),
            )
            .child(
                // Card 2: Context Window Usage (inspired by CPU card)
                div()
                    .p_3()
                    .rounded_lg()
                    .bg(c(BG_CARD))
                    .border_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .items_baseline()
                            .justify_between()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(c(TEXT_SECONDARY))
                                    .child("上下文窗口"),
                            )
                            .child(
                                div()
                                    .text_lg()
                                    .font_weight(gpui::FontWeight::BOLD)
                                    .text_color(c(TEXT_PRIMARY))
                                    .child(format_pct(ctx_ratio)),
                            ),
                    )
                    .child(render_progress_bar(
                        ctx_ratio as f32,
                        if ctx_ratio > 0.8 {
                            c(ACCENT_AMBER)
                        } else {
                            c(ACCENT_BLUE)
                        },
                    ))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .text_size(crate::theme::fs(11.0))
                            .text_color(c(TEXT_MUTED))
                            .child(format!(
                                "{} / {}",
                                format_tokens(ctx_used),
                                if ctx_size > 0 {
                                    format_tokens(ctx_size)
                                } else {
                                    "1.00M".to_string()
                                }
                            ))
                            .child(format!("时间线 {msg_count} 条")),
                    ),
            )
            .child(
                // Card 3: Quota Card (inspired by Memory card)
                div()
                    .p_3()
                    .rounded_lg()
                    .bg(c(BG_CARD))
                    .border_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(c(TEXT_SECONDARY))
                                    .child("账号配额（5h / Weekly）"),
                            )
                            .child(
                                div()
                                    .id("insp-refresh-quota")
                                    .px_1p5()
                                    .py_0p5()
                                    .rounded_sm()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(c(BG_HOVER)))
                                    .text_size(crate::theme::fs(11.0))
                                    .text_color(c(ACCENT_BLUE))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.refresh_current_agent(true);
                                        cx.notify();
                                    }))
                                    .child(icon(IconName::RefreshCw, 12.0).text_color(c(ACCENT_BLUE))),
                            ),
                    )
                    .when(quota.is_none(), |d| {
                        d.child(div().text_xs().text_color(c(TEXT_MUTED)).child(
                            if report.probing {
                                "正在查询配额…"
                            } else {
                                "暂无可用配额"
                            },
                        ))
                    })
                    .children(quota.into_iter().flat_map(|q| q.groups).map(|g| {
                        div()
                            .flex()
                            .flex_col()
                            .gap_1p5()
                            .child(
                                div()
                                    .text_size(crate::theme::fs(11.0))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(c(TEXT_PRIMARY))
                                    .child(g.name),
                            )
                            .children(g.buckets.into_iter().map(|b| {
                                let bar_color = if b.remaining_fraction < 0.15 {
                                    c(ACCENT_RED)
                                } else if b.remaining_fraction < 0.35 {
                                    c(ACCENT_AMBER)
                                } else {
                                    c(ACCENT_GREEN)
                                };
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .text_size(crate::theme::fs(11.0))
                                            .child(
                                                div()
                                                    .text_color(c(TEXT_MUTED))
                                                    .child(b.window.clone()),
                                            )
                                            .child(
                                                div()
                                                    .font_weight(gpui::FontWeight::MEDIUM)
                                                    .text_color(c(TEXT_PRIMARY))
                                                    .child(format_pct_int(b.remaining_fraction)),
                                            ),
                                    )
                                    .child(render_progress_bar(
                                        b.remaining_fraction as f32,
                                        bar_color,
                                    ))
                            }))
                    })),
            )
            .child(
                // Card 4: 2-Column Token Breakdown (inspired by Network/Disk side-by-side mini cards)
                div()
                    .flex()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .p_2p5()
                            .rounded_lg()
                            .bg(c(BG_CARD))
                            .border_1()
                            .border_color(c(BORDER_SUBTLE))
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_size(crate::theme::fs(11.0))
                                    .text_color(c(TEXT_MUTED))
                                    .child("累计输入"),
                            )
                            .child(
                                div()
                                    .text_base()
                                    .font_weight(gpui::FontWeight::BOLD)
                                    .text_color(c(TEXT_PRIMARY))
                                    .child(format_tokens(in_tok)),
                            )
                            .child(
                                div()
                                    .text_size(crate::theme::fs(10.0))
                                    .text_color(c(TEXT_MUTED))
                                    .child(format!("缓存命中 {}", format_tokens(cache_tok))),
                            ),
                    )
                    .child(
                        div()
                            .flex_1()
                            .p_2p5()
                            .rounded_lg()
                            .bg(c(BG_CARD))
                            .border_1()
                            .border_color(c(BORDER_SUBTLE))
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_size(crate::theme::fs(11.0))
                                    .text_color(c(TEXT_MUTED))
                                    .child("累计输出"),
                            )
                            .child(
                                div()
                                    .text_base()
                                    .font_weight(gpui::FontWeight::BOLD)
                                    .text_color(c(TEXT_PRIMARY))
                                    .child(format_tokens(out_tok)),
                            )
                            .child(
                                div()
                                    .text_size(crate::theme::fs(10.0))
                                    .text_color(c(TEXT_MUTED))
                                    .child(format!("思考消耗 {}", format_tokens(thought_tok))),
                            ),
                    ),
            )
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
            let use_code_editor = self.preview_raw || !is_markdown_path(path);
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
                    .text_xs()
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
                        TextView::markdown(
                            SharedString::from(format!("preview-md-{path}")),
                            crate::views::markdown::normalize_cjk_markdown_emphasis(content),
                        )
                        .selectable(true)
                        .on_link_click(move |href, _ev, window, cx| {
                            let target = href.to_string();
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
                        })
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
                    .child(div().text_xs().text_color(c(ACCENT_RED)).child(path.clone()))
                    .child(
                        div()
                            .text_xs()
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
                        .text_xs()
                        .text_color(c(TEXT_MUTED))
                        .child("当前工作区暂无未提交变更。"),
                )
            })
            .children(self.changed_files.iter().enumerate().map(|(i, f)| {
                let rel = f.path.clone();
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
                    .flex()
                    .items_center()
                    .gap_2()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_preview(rel.clone(), true, window, cx);
                    }))
                    .child(
                        div()
                            .text_xs()
                            .font_weight(gpui::FontWeight::BOLD)
                            .text_color(c(ACCENT_AMBER))
                            .child(f.status.clone()),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(c(TEXT_PRIMARY))
                            .child(f.path.clone()),
                    )
            }))
    }

}

fn render_progress_bar(fraction: f32, fill: gpui::Hsla) -> impl IntoElement {
    let clamped = fraction.clamp(0.0, 1.0);
    div()
        .h(px(5.0))
        .w_full()
        .rounded_full()
        .bg(c(BG_CHROME))
        .overflow_hidden()
        .child(div().h_full().w(relative(clamped)).rounded_full().bg(fill))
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
