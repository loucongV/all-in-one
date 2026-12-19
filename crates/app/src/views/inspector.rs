use aio_workbench::PreviewContent;
use gpui::{
    Context, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, img, prelude::FluentBuilder as _, px, relative,
};
use gpui_component::text::TextView;

use crate::app_view::{AioApp, InspectorTab};
use crate::theme::{
    ACCENT_AMBER, ACCENT_BLUE, ACCENT_GREEN, ACCENT_GREEN_BG, ACCENT_RED, BG_ACTIVE, BG_CANVAS,
    BG_CARD, BG_CHROME, BG_HOVER, BG_PANEL, BORDER_STRONG, BORDER_SUBTLE, INSPECTOR_WIDE_WIDTH,
    INSPECTOR_WIDTH, IconName, SUBBAR_HEIGHT, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, c,
    format_pct, format_pct_int, format_tokens, icon, tip,
};
use crate::views::agent_stage::render_diff_block;

impl AioApp {
    pub fn render_inspector(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let panel_w = if self.inspector_wide {
            INSPECTOR_WIDE_WIDTH
        } else {
            INSPECTOR_WIDTH
        };
        let (header_title, header_badge, can_toggle_raw) = match self.inspector_tab {
            InspectorTab::Telemetry => ("监控与遥测".to_string(), None, false),
            InspectorTab::Changes => (
                format!("工作区变更 ({})", self.changed_files.len()),
                None,
                false,
            ),
            InspectorTab::Preview => match &self.preview {
                Some(PreviewContent::Text {
                    path, is_diff: true, ..
                }) => (file_basename(path), Some("Diff"), false),
                Some(PreviewContent::Text {
                    path,
                    is_diff: false,
                    ..
                }) => {
                    let kind = detect_preview_kind(path);
                    (file_basename(path), kind.badge(), kind.supports_raw_toggle())
                }
                Some(PreviewContent::Image { path, .. }) => {
                    (file_basename(path), Some("图片"), false)
                }
                _ => ("文件 / 图片预览".to_string(), None, false),
            },
        };
        let width_tip = if self.inspector_wide {
            "还原标准宽度"
        } else {
            "加宽阅读区域"
        };

        div()
            .w(px(panel_w))
            .flex_shrink_0()
            .h_full()
            .overflow_hidden()
            .bg(c(BG_PANEL))
            .border_l_1()
            .border_color(c(BORDER_SUBTLE))
            .flex()
            .flex_col()
            .child(
                // Clean single-row header (panel switching lives in bottom status bar — no duplicate tabs)
                div()
                    .h(px(SUBBAR_HEIGHT))
                    .px_3()
                    .border_b_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(c(TEXT_PRIMARY))
                                    .child(header_title),
                            )
                            .when_some(header_badge, |d, badge| {
                                d.child(
                                    div()
                                        .flex_shrink_0()
                                        .px_1p5()
                                        .py_0p5()
                                        .rounded_sm()
                                        .bg(c(BG_CARD))
                                        .text_size(px(10.0))
                                        .text_color(c(TEXT_MUTED))
                                        .child(badge),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap_1()
                            .when(can_toggle_raw, |d| {
                                d.child(
                                    div()
                                        .id("preview-raw-toggle")
                                        .h(px(22.0))
                                        .px_1p5()
                                        .rounded_sm()
                                        .bg(if self.preview_raw {
                                            c(BG_ACTIVE)
                                        } else {
                                            c(BG_CARD)
                                        })
                                        .border_1()
                                        .border_color(c(BORDER_SUBTLE))
                                        .cursor_pointer()
                                        .hover(|s| {
                                            s.bg(c(BG_HOVER)).border_color(c(BORDER_STRONG))
                                        })
                                        .flex()
                                        .items_center()
                                        .text_size(px(10.0))
                                        .text_color(c(TEXT_SECONDARY))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.preview_raw = !this.preview_raw;
                                            cx.notify();
                                        }))
                                        .child(if self.preview_raw { "渲染" } else { "原文" }),
                                )
                            })
                            .child(
                                div()
                                    .id("inspector-width-toggle")
                                    .w(px(22.0))
                                    .h(px(22.0))
                                    .rounded_sm()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(c(BG_HOVER)))
                                    .tooltip(tip(width_tip))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.inspector_wide = !this.inspector_wide;
                                        cx.notify();
                                    }))
                                    .child(
                                        icon(
                                            if self.inspector_wide {
                                                IconName::ChevronRight
                                            } else {
                                                IconName::ChevronLeft
                                            },
                                            13.0,
                                        )
                                        .text_color(c(TEXT_MUTED)),
                                    ),
                            )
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
        let health = self.service.cli_health();
        let quota = self.service.quota();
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
                // Card 1: Agy Runtime Card (inspired by iShell Pro 'Ub api-01 · 运行正常')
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
                                    .child(icon(IconName::Bot, 16.0).text_color(c(TEXT_PRIMARY))),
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
                                                "Antigravity {}",
                                                health.version.as_deref().unwrap_or("CLI")
                                            )),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.0))
                                            .text_color(c(TEXT_MUTED))
                                            .child(
                                                health
                                                    .tier_name
                                                    .clone()
                                                    .unwrap_or_else(|| "ACP 复用本机登录态".to_string()),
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
                            .text_size(px(11.0))
                            .text_color(if health.installed {
                                c(ACCENT_GREEN)
                            } else {
                                c(ACCENT_RED)
                            })
                            .child("●")
                            .child(if health.installed { "运行正常" } else { "未就绪" }),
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
                            .text_size(px(11.0))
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
                                    .text_size(px(11.0))
                                    .text_color(c(ACCENT_BLUE))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        let env = this.current_project_env();
                                        this.service.spawn_refresh_quota(env);
                                        cx.notify();
                                    }))
                                    .child(icon(IconName::RefreshCw, 12.0).text_color(c(ACCENT_BLUE))),
                            ),
                    )
                    .when(quota.is_none(), |d| {
                        d.child(
                            div()
                                .text_xs()
                                .text_color(c(TEXT_MUTED))
                                .child("后台获取配额快照中..."),
                        )
                    })
                    .children(quota.into_iter().flat_map(|q| q.groups).map(|g| {
                        div()
                            .flex()
                            .flex_col()
                            .gap_1p5()
                            .child(
                                div()
                                    .text_size(px(11.0))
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
                                            .text_size(px(11.0))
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
                                    .text_size(px(11.0))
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
                                    .text_size(px(10.0))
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
                                    .text_size(px(11.0))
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
                                    .text_size(px(10.0))
                                    .text_color(c(TEXT_MUTED))
                                    .child(format!("思考消耗 {}", format_tokens(thought_tok))),
                            ),
                    ),
            )
    }

    fn render_preview_body(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let path_copied = self.copied_key.as_deref() == Some("preview-path");
        let content_copied = self.copied_key.as_deref() == Some("preview-content");
        let weak_app = cx.entity().downgrade();

        div()
            .flex_1()
            .min_h_0()
            .id("preview-scroll")
            .overflow_y_scroll()
            .p_3()
            .child(match &self.preview {
                None => div()
                    .p_3()
                    .rounded_lg()
                    .bg(c(BG_CARD))
                    .border_1()
                    .border_color(c(BORDER_SUBTLE))
                    .text_xs()
                    .text_color(c(TEXT_MUTED))
                    .child("点击对话中的文件路径、图片或右侧变更文件，即可在此格式化预览。")
                    .into_any_element(),
                Some(PreviewContent::Image { path, host_path }) => {
                    let path_copy = path.clone();
                    div()
                        .flex()
                        .flex_col()
                        .gap_2p5()
                        .child(
                            div()
                                .px_2()
                                .py_1()
                                .rounded_md()
                                .bg(c(BG_CHROME))
                                .border_1()
                                .border_color(c(BORDER_SUBTLE))
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(px(11.0))
                                        .text_color(c(TEXT_MUTED))
                                        .child(path.clone()),
                                )
                                .child(
                                    div()
                                        .id("preview-copy-img-path")
                                        .w(px(20.0))
                                        .h(px(20.0))
                                        .rounded_sm()
                                        .cursor_pointer()
                                        .hover(|s| s.bg(c(BG_HOVER)))
                                        .tooltip(tip("复制文件路径"))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.copy_text_with_feedback(
                                                "preview-path",
                                                path_copy.clone(),
                                                Some("已复制文件路径"),
                                                cx,
                                            );
                                        }))
                                        .child(
                                            icon(
                                                if path_copied {
                                                    IconName::Check
                                                } else {
                                                    IconName::Copy
                                                },
                                                11.0,
                                            )
                                            .text_color(if path_copied {
                                                c(ACCENT_GREEN)
                                            } else {
                                                c(TEXT_MUTED)
                                            }),
                                        ),
                                ),
                        )
                        .child(
                            div()
                                .p_2()
                                .rounded_lg()
                                .bg(c(BG_CARD))
                                .border_1()
                                .border_color(c(BORDER_SUBTLE))
                                .child(img(host_path.clone()).w_full().rounded_md()),
                        )
                        .into_any_element()
                }
                Some(PreviewContent::Text {
                    path,
                    content,
                    is_diff,
                }) => {
                    let path_copy = path.clone();
                    let content_copy = content.clone();
                    let kind = detect_preview_kind(path);
                    let parent_dir = std::path::Path::new(path)
                        .parent()
                        .map(|p| p.to_string_lossy().into_owned())
                        .unwrap_or_default();

                    let body_el = if *is_diff {
                        render_diff_block(content).into_any_element()
                    } else if self.preview_raw {
                        let fenced = wrap_in_code_fence(content, "text");
                        div()
                            .p_3()
                            .rounded_lg()
                            .bg(c(BG_CANVAS))
                            .border_1()
                            .border_color(c(BORDER_SUBTLE))
                            .child(
                                TextView::markdown(
                                    SharedString::from(format!("preview-raw-{path}")),
                                    fenced,
                                )
                                .selectable(true),
                            )
                            .into_any_element()
                    } else {
                        match kind {
                            PreviewKind::Markdown => {
                                let base_dir = parent_dir.clone();
                                div()
                                    .p_3p5()
                                    .rounded_lg()
                                    .bg(c(BG_CANVAS))
                                    .border_1()
                                    .border_color(c(BORDER_SUBTLE))
                                    .child(
                                        TextView::markdown(
                                            SharedString::from(format!("preview-md-{path}")),
                                            content.clone(),
                                        )
                                        .selectable(true)
                                        .on_link_click(move |href, _ev, _window, cx| {
                                            let target = href.to_string();
                                            if target.starts_with("http://")
                                                || target.starts_with("https://")
                                            {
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
                                                    this.open_preview(resolved, false, cx);
                                                });
                                            }
                                        }),
                                    )
                                    .into_any_element()
                            }
                            PreviewKind::Code(lang) => {
                                let fenced = wrap_in_code_fence(content, lang);
                                div()
                                    .p_2p5()
                                    .rounded_lg()
                                    .bg(c(BG_CANVAS))
                                    .border_1()
                                    .border_color(c(BORDER_SUBTLE))
                                    .child(
                                        TextView::markdown(
                                            SharedString::from(format!("preview-code-{path}")),
                                            fenced,
                                        )
                                        .selectable(true),
                                    )
                                    .into_any_element()
                            }
                            PreviewKind::Plain => {
                                let fenced = wrap_in_code_fence(content, "text");
                                div()
                                    .p_2p5()
                                    .rounded_lg()
                                    .bg(c(BG_CANVAS))
                                    .border_1()
                                    .border_color(c(BORDER_SUBTLE))
                                    .child(
                                        TextView::markdown(
                                            SharedString::from(format!("preview-txt-{path}")),
                                            fenced,
                                        )
                                        .selectable(true),
                                    )
                                    .into_any_element()
                            }
                        }
                    };

                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(
                            div()
                                .px_2()
                                .py_1()
                                .rounded_md()
                                .bg(c(BG_CHROME))
                                .border_1()
                                .border_color(c(BORDER_SUBTLE))
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_1p5()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(px(11.0))
                                        .text_color(c(TEXT_MUTED))
                                        .child(path.clone()),
                                )
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .flex()
                                        .items_center()
                                        .gap_1()
                                        .child(
                                            div()
                                                .id("preview-copy-path")
                                                .h(px(20.0))
                                                .px_1p5()
                                                .rounded_sm()
                                                .cursor_pointer()
                                                .hover(|s| s.bg(c(BG_HOVER)))
                                                .tooltip(tip("复制文件路径"))
                                                .flex()
                                                .items_center()
                                                .gap_1()
                                                .text_size(px(10.0))
                                                .text_color(if path_copied {
                                                    c(ACCENT_GREEN)
                                                } else {
                                                    c(TEXT_MUTED)
                                                })
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.copy_text_with_feedback(
                                                        "preview-path",
                                                        path_copy.clone(),
                                                        Some("已复制文件路径"),
                                                        cx,
                                                    );
                                                }))
                                                .child(
                                                    icon(
                                                        if path_copied {
                                                            IconName::Check
                                                        } else {
                                                            IconName::Copy
                                                        },
                                                        10.0,
                                                    )
                                                    .text_color(if path_copied {
                                                        c(ACCENT_GREEN)
                                                    } else {
                                                        c(TEXT_MUTED)
                                                    }),
                                                )
                                                .child("路径"),
                                        )
                                        .child(
                                            div()
                                                .id("preview-copy-content")
                                                .h(px(20.0))
                                                .px_1p5()
                                                .rounded_sm()
                                                .cursor_pointer()
                                                .hover(|s| s.bg(c(BG_HOVER)))
                                                .tooltip(tip("复制文件全文"))
                                                .flex()
                                                .items_center()
                                                .gap_1()
                                                .text_size(px(10.0))
                                                .text_color(if content_copied {
                                                    c(ACCENT_GREEN)
                                                } else {
                                                    c(TEXT_MUTED)
                                                })
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.copy_text_with_feedback(
                                                        "preview-content",
                                                        content_copy.clone(),
                                                        Some("已复制文件内容"),
                                                        cx,
                                                    );
                                                }))
                                                .child(
                                                    icon(
                                                        if content_copied {
                                                            IconName::Check
                                                        } else {
                                                            IconName::FileText
                                                        },
                                                        10.0,
                                                    )
                                                    .text_color(if content_copied {
                                                        c(ACCENT_GREEN)
                                                    } else {
                                                        c(TEXT_MUTED)
                                                    }),
                                                )
                                                .child(if content_copied { "已复制" } else { "全文" }),
                                        ),
                                ),
                        )
                        .child(body_el)
                        .into_any_element()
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
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.open_preview(rel.clone(), true, cx);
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

    pub fn render_settings_view(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let health = self.service.cli_health();
        let quota = self.service.quota();
        let commands = self
            .current_snapshot()
            .map(|s| s.commands)
            .unwrap_or_default();

        div()
            .flex_1()
            .h_full()
            .id("settings-scroll")
            .overflow_y_scroll()
            .bg(c(BG_CANVAS))
            .p_6()
            .flex()
            .flex_col()
            .gap_4()
            .child(
                div()
                    .text_base()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(c(TEXT_PRIMARY))
                    .child("已接入 Agent、配额与配置概览"),
            )
            .child(
                div()
                    .p_4()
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
                                    .text_sm()
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(c(TEXT_PRIMARY))
                                    .child("已接入 Agent · Agy CLI"),
                            )
                            .child(
                                div()
                                    .id("settings-reprobe-btn")
                                    .px_2p5()
                                    .py_1()
                                    .rounded_md()
                                    .bg(c(ACCENT_BLUE))
                                    .cursor_pointer()
                                    .text_xs()
                                    .text_color(c(TEXT_PRIMARY))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        let env = this.current_project_env();
                                        this.service.spawn_refresh_cli_health(env);
                                        cx.notify();
                                    }))
                                    .child("重新探测"),
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(c(TEXT_SECONDARY))
                            .child(format!(
                                "状态: {} · 路径: {} · 版本: {} · 订阅: {}",
                                if health.installed { "已就绪" } else { "未找到" },
                                health.binary_path.as_deref().unwrap_or("--"),
                                health.version.as_deref().unwrap_or("--"),
                                health.tier_name.as_deref().unwrap_or("--"),
                            )),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(c(TEXT_MUTED))
                            .child("第一版配置策略：登录态、MCP、Skills、Rules 完全复用本机 ~/.gemini/antigravity-cli/ 原生配置。"),
                    ),
            )
            .child(
                div()
                    .p_4()
                    .rounded_lg()
                    .bg(c(BG_CARD))
                    .border_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(c(TEXT_PRIMARY))
                            .child("账号配额详情"),
                    )
                    .children(quota.into_iter().flat_map(|q| q.groups).map(|g| {
                        div()
                            .p_2p5()
                            .rounded_md()
                            .bg(c(BG_PANEL))
                            .border_1()
                            .border_color(c(BORDER_SUBTLE))
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(c(TEXT_PRIMARY))
                                    .child(g.name),
                            )
                            .children(g.buckets.into_iter().map(|b| {
                                div()
                                    .text_xs()
                                    .text_color(c(TEXT_SECONDARY))
                                    .child(format!(
                                        "{}: 剩余 {}  {}",
                                        b.name,
                                        format_pct_int(b.remaining_fraction),
                                        b.reset_time
                                            .map(|t| format!("(重置: {t})"))
                                            .unwrap_or_default()
                                    ))
                            }))
                    })),
            )
            .child(
                div()
                    .p_4()
                    .rounded_lg()
                    .bg(c(BG_CARD))
                    .border_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(c(TEXT_PRIMARY))
                            .child(format!("已透传斜杠命令与 Skills ({})", commands.len())),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_1p5()
                            .children(commands.into_iter().map(|cmd| {
                                div()
                                    .px_2()
                                    .py_0p5()
                                    .rounded_sm()
                                    .bg(c(BG_PANEL))
                                    .border_1()
                                    .border_color(c(BORDER_SUBTLE))
                                    .text_xs()
                                    .text_color(c(TEXT_SECONDARY))
                                    .child(format!("/{}", cmd.name))
                            })),
                    ),
            )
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PreviewKind {
    Markdown,
    Code(&'static str),
    Plain,
}

impl PreviewKind {
    fn badge(self) -> Option<&'static str> {
        match self {
            Self::Markdown => Some("Markdown"),
            Self::Code(lang) => Some(lang),
            Self::Plain => None,
        }
    }

    fn supports_raw_toggle(self) -> bool {
        matches!(self, Self::Markdown)
    }
}

fn file_basename(path: &str) -> String {
    std::path::Path::new(path)
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .unwrap_or_else(|| path.to_string())
}

fn detect_preview_kind(path: &str) -> PreviewKind {
    let lower_name = file_basename(path).to_ascii_lowercase();
    if lower_name == "dockerfile" {
        return PreviewKind::Code("dockerfile");
    }
    if lower_name == "makefile" {
        return PreviewKind::Code("makefile");
    }
    let ext = std::path::Path::new(&lower_name)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("");
    match ext {
        "md" | "markdown" | "mdx" => PreviewKind::Markdown,
        "rs" => PreviewKind::Code("rust"),
        "ts" => PreviewKind::Code("typescript"),
        "tsx" => PreviewKind::Code("tsx"),
        "js" | "mjs" | "cjs" => PreviewKind::Code("javascript"),
        "jsx" => PreviewKind::Code("jsx"),
        "py" => PreviewKind::Code("python"),
        "go" => PreviewKind::Code("go"),
        "java" => PreviewKind::Code("java"),
        "kt" | "kts" => PreviewKind::Code("kotlin"),
        "c" | "h" => PreviewKind::Code("c"),
        "cc" | "cpp" | "cxx" | "hpp" => PreviewKind::Code("cpp"),
        "json" | "jsonc" => PreviewKind::Code("json"),
        "toml" => PreviewKind::Code("toml"),
        "yaml" | "yml" => PreviewKind::Code("yaml"),
        "sql" => PreviewKind::Code("sql"),
        "sh" | "bash" | "zsh" => PreviewKind::Code("bash"),
        "css" | "scss" => PreviewKind::Code("css"),
        "html" | "htm" => PreviewKind::Code("html"),
        "xml" | "svg" => PreviewKind::Code("xml"),
        "ini" | "conf" | "env" => PreviewKind::Code("ini"),
        _ => PreviewKind::Plain,
    }
}

/// Wraps source text in a Markdown code fence guaranteed longer than any backtick run inside `content`.
fn wrap_in_code_fence(content: &str, lang: &str) -> String {
    let mut max_run = 0usize;
    let mut cur = 0usize;
    for b in content.bytes() {
        if b == b'`' {
            cur += 1;
            max_run = max_run.max(cur);
        } else {
            cur = 0;
        }
    }
    let fence = "`".repeat(max_run.max(2) + 1);
    format!("{fence}{lang}\n{content}\n{fence}")
}
