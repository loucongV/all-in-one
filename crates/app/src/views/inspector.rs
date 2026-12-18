use aio_workbench::PreviewContent;
use gpui::{
    Context, InteractiveElement, IntoElement, MouseButton, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, img, prelude::FluentBuilder as _, px, relative,
};
use gpui_component::input::Input;

use crate::app_view::{AioApp, DomainTab, InspectorTab};
use crate::theme::{
    ACCENT_AMBER, ACCENT_BLUE, ACCENT_GREEN, ACCENT_GREEN_BG, ACCENT_RED, BG_ACTIVE, BG_CANVAS,
    BG_CARD, BG_CHROME, BG_HOVER, BG_PANEL, BORDER_STRONG, BORDER_SUBTLE, INSPECTOR_WIDTH,
    SUBBAR_HEIGHT, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, c, format_pct, format_pct_int,
    format_tokens,
};
use crate::views::agent_stage::render_diff_block;

impl AioApp {
    pub fn render_inspector(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .w(px(INSPECTOR_WIDTH))
            .h_full()
            .bg(c(BG_PANEL))
            .border_l_1()
            .border_color(c(BORDER_SUBTLE))
            .flex()
            .flex_col()
            .child(
                // Inspector header (modeled after iShell Pro right '监控' header)
                div()
                    .h(px(SUBBAR_HEIGHT))
                    .px_3()
                    .border_b_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(c(TEXT_PRIMARY))
                            .child(match self.inspector_tab {
                                InspectorTab::Telemetry => "监控与遥测",
                                InspectorTab::Preview => "文件 / 图片预览",
                                InspectorTab::Changes => "工作区变更",
                            }),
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
                            .hover(|s| s.bg(c(BG_HOVER)).text_color(c(TEXT_PRIMARY)))
                            .text_xs()
                            .text_color(c(TEXT_MUTED))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.inspector_open = false;
                                cx.notify();
                            }))
                            .child("×"),
                    ),
            )
            .child(
                // Segmented switcher (like iShell Pro's '概览 | 进程 | 网络')
                div()
                    .px_3()
                    .py_2()
                    .child(
                        div()
                            .p_0p5()
                            .rounded_md()
                            .bg(c(BG_CHROME))
                            .border_1()
                            .border_color(c(BORDER_SUBTLE))
                            .flex()
                            .items_center()
                            .gap_0p5()
                            .child(self.inspector_seg_btn(InspectorTab::Telemetry, "遥测", cx))
                            .child(self.inspector_seg_btn(InspectorTab::Preview, "预览", cx))
                            .child(self.inspector_seg_btn(
                                InspectorTab::Changes,
                                &format!("变更 ({})", self.changed_files.len()),
                                cx,
                            )),
                    ),
            )
            .child(match self.inspector_tab {
                InspectorTab::Telemetry => self.render_telemetry_cards(cx).into_any_element(),
                InspectorTab::Preview => self.render_preview_body().into_any_element(),
                InspectorTab::Changes => self.render_changes_body(cx).into_any_element(),
            })
    }

    fn inspector_seg_btn(
        &self,
        tab: InspectorTab,
        label: &str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let active = self.inspector_tab == tab;
        div()
            .id(SharedString::from(format!("insp-seg-{label}")))
            .flex_1()
            .py_1()
            .rounded_sm()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .bg(if active { c(BG_ACTIVE) } else { c(BG_CHROME) })
            .hover(|s| s.bg(c(BG_HOVER)))
            .text_xs()
            .font_weight(if active {
                gpui::FontWeight::MEDIUM
            } else {
                gpui::FontWeight::NORMAL
            })
            .text_color(if active {
                c(TEXT_PRIMARY)
            } else {
                c(TEXT_MUTED)
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                this.inspector_tab = tab;
                if tab == InspectorTab::Changes {
                    this.refresh_changed_files(cx);
                }
                cx.notify();
            }))
            .child(label.to_string())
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
            .px_3()
            .pb_3()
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
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::BOLD)
                                    .text_color(c(TEXT_PRIMARY))
                                    .child("AG"),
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
                                    .child("刷新"),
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

    fn render_preview_body(&self) -> impl IntoElement {
        div()
            .flex_1()
            .id("preview-scroll")
            .overflow_y_scroll()
            .px_3()
            .pb_3()
            .child(match &self.preview {
                None => div()
                    .p_3()
                    .rounded_lg()
                    .bg(c(BG_CARD))
                    .border_1()
                    .border_color(c(BORDER_SUBTLE))
                    .text_xs()
                    .text_color(c(TEXT_MUTED))
                    .child("点击对话中的文件路径、图片或右侧变更文件，即可在此无感预览。")
                    .into_any_element(),
                Some(PreviewContent::Image { path, host_path }) => div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .text_xs()
                            .text_color(c(ACCENT_BLUE))
                            .child(path.clone()),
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
                    .into_any_element(),
                Some(PreviewContent::Text {
                    path,
                    content,
                    is_diff,
                }) => div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .text_xs()
                            .text_color(c(ACCENT_BLUE))
                            .child(path.clone()),
                    )
                    .child(if *is_diff {
                        render_diff_block(content).into_any_element()
                    } else {
                        div()
                            .p_2p5()
                            .rounded_md()
                            .bg(c(BG_CANVAS))
                            .border_1()
                            .border_color(c(BORDER_SUBTLE))
                            .text_xs()
                            .text_color(c(TEXT_SECONDARY))
                            .child(content.clone())
                            .into_any_element()
                    })
                    .into_any_element(),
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
            .px_3()
            .pb_3()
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
                    .child("环境健康、配额与原生配置概览"),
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
                                    .child("Agy CLI 与登录态"),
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

    pub fn render_command_palette(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let query = self.search_input.read(cx).value().to_lowercase();
        let sessions: Vec<_> = self
            .service
            .list_sessions(None)
            .into_iter()
            .filter(|s| query.is_empty() || s.title.to_lowercase().contains(&query))
            .take(8)
            .collect();

        div()
            .id("cmd-palette-backdrop")
            .absolute()
            .inset_0()
            .bg(gpui::hsla(0.0, 0.0, 0.0, 0.55))
            .flex()
            .items_start()
            .justify_center()
            .pt(px(72.0))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| {
                this.show_command_palette = false;
                cx.notify();
            }))
            .child(
                div()
                    .w(px(520.0))
                    .rounded_lg()
                    .bg(c(BG_PANEL))
                    .border_1()
                    .border_color(c(BORDER_STRONG))
                    .p_3()
                    .flex()
                    .flex_col()
                    .gap_2p5()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(Input::new(&self.search_input))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(c(TEXT_MUTED))
                                    .child("快速操作"),
                            )
                            .child(
                                div()
                                    .id("pal-new-session")
                                    .px_2p5()
                                    .py_1p5()
                                    .rounded_md()
                                    .bg(c(BG_CARD))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(c(BG_HOVER)))
                                    .text_xs()
                                    .text_color(c(TEXT_PRIMARY))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.show_command_palette = false;
                                        this.domain = DomainTab::Agent;
                                        this.create_new_session(cx);
                                    }))
                                    .child("+ 新建 Agy 会话"),
                            )
                            .child(
                                div()
                                    .id("pal-settings")
                                    .px_2p5()
                                    .py_1p5()
                                    .rounded_md()
                                    .bg(c(BG_CARD))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(c(BG_HOVER)))
                                    .text_xs()
                                    .text_color(c(TEXT_PRIMARY))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.show_command_palette = false;
                                        this.domain = DomainTab::Settings;
                                        cx.notify();
                                    }))
                                    .child("⚙ 打开环境健康与配额设置"),
                            ),
                    )
                    .when(!sessions.is_empty(), |d| {
                        d.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .text_color(c(TEXT_MUTED))
                                        .child("切换会话"),
                                )
                                .children(sessions.into_iter().map(|s| {
                                    let sid = s.id.clone();
                                    let pid = s.project_id.clone();
                                    div()
                                        .id(SharedString::from(format!("pal-sess-{}", s.id)))
                                        .px_2p5()
                                        .py_1p5()
                                        .rounded_md()
                                        .bg(c(BG_CARD))
                                        .cursor_pointer()
                                        .hover(|st| st.bg(c(BG_HOVER)))
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .text_xs()
                                        .text_color(c(TEXT_PRIMARY))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.show_command_palette = false;
                                            this.domain = DomainTab::Agent;
                                            this.selected_project_id = Some(pid.clone());
                                            this.select_session(sid.clone(), cx);
                                        }))
                                        .child(s.title)
                                        .child(
                                            div()
                                                .text_color(c(TEXT_MUTED))
                                                .child(s.status.display_zh()),
                                        )
                                })),
                        )
                    }),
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
