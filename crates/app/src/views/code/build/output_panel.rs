//! IDEA-style bottom streaming Build Output panel with clickable compiler error navigation.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    Context, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, px, uniform_list,
};

use super::{BuildRunStatus, output_line_color};
use crate::theme::{
    ACCENT_AMBER, ACCENT_BLUE, ACCENT_BLUE_BG, ACCENT_GREEN, ACCENT_GREEN_BG, ACCENT_RED,
    ACCENT_RED_BG, BG_CHROME, BG_HOVER, BORDER_SUBTLE, EDITOR_BG, IconName, TEXT_MUTED,
    TEXT_PRIMARY, TEXT_SECONDARY, c, icon, tip,
};
use crate::views::code::{CodeWorkbenchView, EditorPane};

impl CodeWorkbenchView {
    pub(crate) fn render_build_output_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let title = self
            .build
            .last_spec
            .as_ref()
            .map(|s| s.title.clone())
            .unwrap_or_else(|| "构建输出".to_owned());
        let cmdline = self
            .build
            .last_spec
            .as_ref()
            .map(|s| s.display_cmdline.clone());
        let running = self.build.is_running();

        let (status_text, status_fg, status_bg) = match self.build.run_status {
            BuildRunStatus::Idle => ("就绪".to_owned(), TEXT_MUTED, BG_CHROME),
            BuildRunStatus::Running => ("构建中...".to_owned(), ACCENT_BLUE, ACCENT_BLUE_BG),
            BuildRunStatus::Succeeded { elapsed_ms } => (
                format!("成功 · {:.1}s", elapsed_ms as f64 / 1000.0),
                ACCENT_GREEN,
                ACCENT_GREEN_BG,
            ),
            BuildRunStatus::Failed {
                exit_code,
                elapsed_ms,
            } => (
                match exit_code {
                    Some(code) => format!("失败 ({code}) · {:.1}s", elapsed_ms as f64 / 1000.0),
                    None => format!("失败 · {:.1}s", elapsed_ms as f64 / 1000.0),
                },
                ACCENT_RED,
                ACCENT_RED_BG,
            ),
            BuildRunStatus::Cancelled => ("已停止".to_owned(), ACCENT_AMBER, BG_CHROME),
        };

        div()
            .h(px(self.build.output_height))
            .w_full()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .overflow_hidden()
            // Top bar
            .child(
                div()
                    .h(px(32.0))
                    .w_full()
                    .flex_shrink_0()
                    .rounded_t(px(crate::theme::RADIUS_LG - 1.0))
                    .bg(c(BG_CHROME))
                    .border_b_1()
                    .border_color(c(BORDER_SUBTLE))
                    .px_2p5()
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
                            .gap_2()
                            .child(icon(IconName::Hammer, 13.0).text_color(c(ACCENT_AMBER)))
                            .child(
                                div()
                                    .truncate()
                                    .text_size(crate::theme::text_caption())
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(c(TEXT_PRIMARY))
                                    .child(title),
                            )
                            .child(
                                div()
                                    .px_1p5()
                                    .py(px(1.0))
                                    .rounded_sm()
                                    .flex_shrink_0()
                                    .bg(c(status_bg))
                                    .text_size(crate::theme::text_micro())
                                    .text_color(c(status_fg))
                                    .child(status_text),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .flex_shrink_0()
                            .when(self.build.last_spec.is_some() && !running, |d| {
                                d.child(
                                    div()
                                        .id("code-build-out-rerun")
                                        .w(px(22.0))
                                        .h(px(22.0))
                                        .rounded_sm()
                                        .cursor_pointer()
                                        .hover(|s| s.bg(c(BG_HOVER)))
                                        .tooltip(tip("重新运行上次构建"))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.rerun_last_build(cx);
                                        }))
                                        .child(
                                            icon(IconName::Play, 12.0)
                                                .text_color(c(ACCENT_GREEN)),
                                        ),
                                )
                            })
                            .when(running, |d| {
                                d.child(
                                    div()
                                        .id("code-build-out-stop")
                                        .w(px(22.0))
                                        .h(px(22.0))
                                        .rounded_sm()
                                        .cursor_pointer()
                                        .hover(|s| s.bg(c(ACCENT_RED_BG)))
                                        .tooltip(tip("停止当前构建"))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.stop_running_build(cx);
                                        }))
                                        .child(
                                            icon(IconName::Square, 11.0).text_color(c(ACCENT_RED)),
                                        ),
                                )
                            })
                            .child(
                                div()
                                    .id("code-build-out-clear")
                                    .w(px(22.0))
                                    .h(px(22.0))
                                    .rounded_sm()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(c(BG_HOVER)))
                                    .tooltip(tip("清空日志"))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.clear_build_output(cx);
                                    }))
                                    .child(icon(IconName::Trash, 12.0).text_color(c(TEXT_SECONDARY))),
                            )
                            .child(
                                div()
                                    .id("code-build-out-height")
                                    .w(px(22.0))
                                    .h(px(22.0))
                                    .rounded_sm()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(c(BG_HOVER)))
                                    .tooltip(tip("切换面板高度"))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.build.output_height =
                                            if this.build.output_height < 320.0 {
                                                380.0
                                            } else {
                                                248.0
                                            };
                                        cx.notify();
                                    }))
                                    .child(
                                        icon(IconName::ChevronsUpDown, 12.0)
                                            .text_color(c(TEXT_SECONDARY)),
                                    ),
                            )
                            .child(
                                div()
                                    .id("code-build-out-close")
                                    .w(px(22.0))
                                    .h(px(22.0))
                                    .rounded_sm()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(c(BG_HOVER)))
                                    .tooltip(tip("收起构建输出"))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.build.output_open = false;
                                        cx.notify();
                                    }))
                                    .child(icon(IconName::Minus, 12.0).text_color(c(TEXT_SECONDARY))),
                            ),
                    ),
            )
            // Executed command line strip
            .when_some(cmdline, |d, cmd| {
                d.child(
                    div()
                        .px_3()
                        .py_1()
                        .flex_shrink_0()
                        .bg(c(EDITOR_BG))
                        .border_b_1()
                        .border_color(c(BORDER_SUBTLE))
                        .font_family("JetBrains Mono")
                        .text_size(crate::theme::text_caption())
                        .text_color(c(TEXT_MUTED))
                        .truncate()
                        .child(format!("$ {cmd}")),
                )
            })
            // Streaming monospace log lines
            .child(
                div()
                    .id("code-build-output-scroll")
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .rounded_b(px(crate::theme::RADIUS_LG - 1.0))
                    .bg(c(EDITOR_BG))
                    .px_3()
                    .py_1p5()
                    .font_family("JetBrains Mono")
                    .text_size(crate::theme::text_caption())
                    .flex()
                    .flex_col()
                    .child(if self.build.output_lines.is_empty() {
                        div()
                            .text_color(c(TEXT_MUTED))
                            .child(if running {
                                "正在启动构建进程..."
                            } else {
                                "点击右侧构建面板中的任意 Maven Lifecycle 或脚本即可运行"
                            })
                            .into_any_element()
                    } else {
                        uniform_list(
                            "code-build-output-list",
                            self.build.output_lines.len(),
                            cx.processor(|this, range: std::ops::Range<usize>, _window, cx| {
                                range
                                    .filter_map(|ix| {
                                        let line = this.build.output_lines.get(ix)?;
                                        let color = output_line_color(line);
                                        if let Some(ref loc) = line.error_loc {
                                            let jump_path = loc.host_path.clone();
                                            let jump_line = loc.line;
                                            let jump_col = loc.col;
                                            Some(
                                                div()
                                                    .id(SharedString::from(format!(
                                                        "code-build-err-{ix}"
                                                    )))
                                                    .h(px(19.0))
                                                    .flex()
                                                    .items_center()
                                                    .cursor_pointer()
                                                    .hover(|s| s.bg(c(BG_HOVER)))
                                                    .text_color(c(color))
                                                    .underline()
                                                    .whitespace_nowrap()
                                                    .on_click(cx.listener(
                                                        move |this, _, window, cx| {
                                                            this.git.active_diff = None;
                                                            this.open_file(
                                                                jump_path.clone(),
                                                                EditorPane::Primary,
                                                                Some((jump_line, jump_col)),
                                                                true,
                                                                window,
                                                                cx,
                                                            );
                                                        },
                                                    ))
                                                    .child(line.text.clone())
                                                    .into_any_element(),
                                            )
                                        } else {
                                            Some(
                                                div()
                                                    .h(px(19.0))
                                                    .flex()
                                                    .items_center()
                                                    .text_color(c(color))
                                                    .whitespace_nowrap()
                                                    .child(line.text.clone())
                                                    .into_any_element(),
                                            )
                                        }
                                    })
                                    .collect()
                            }),
                        )
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .track_scroll(&self.build.output_scroll)
                        .into_any_element()
                    }),
            )
    }
}
