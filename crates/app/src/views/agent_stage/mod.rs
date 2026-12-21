mod composer;
mod timeline;
mod tools;

use aio_workbench::{SessionStatus, SessionViewSnapshot, TimelineItem};
use gpui::{
    BoxShadow, Context, InteractiveElement, IntoElement, MouseButton, ParentElement,
    StatefulInteractiveElement, Styled, canvas, div, hsla, point, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::Sizable as _;

use crate::app_view::AioApp;
use crate::theme::{
    ACCENT_AMBER, ACCENT_AMBER_BG, ACCENT_GREEN, ACCENT_RED, ACCENT_RED_BG, BG_CANVAS, BG_CARD,
    BG_HOVER, BG_PANEL, BORDER_STRONG, BORDER_SUBTLE, IconName, SUBBAR_HEIGHT, TEXT_MUTED,
    TEXT_PRIMARY, TEXT_SECONDARY, action_button, c, icon, status_color, tip,
};
pub use tools::render_diff_block;
use tools::shorten_path;

impl AioApp {
    pub fn render_agent_stage(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let snap = self.current_snapshot();
        let banner = self.banner_message.clone();

        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_hidden()
            .bg(c(BG_CANVAS))
            .flex()
            .flex_col()
            .when_some(banner, |d, msg| {
                d.child(
                    div()
                        .px_4()
                        .py_1p5()
                        .bg(c(ACCENT_RED_BG))
                        .border_b_1()
                        .border_color(c(ACCENT_RED))
                        .flex()
                        .items_center()
                        .justify_between()
                        .text_xs()
                        .text_color(c(TEXT_PRIMARY))
                        .child(msg)
                        .child(
                            div()
                                .id("dismiss-banner")
                                .cursor_pointer()
                                .text_color(c(TEXT_SECONDARY))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.banner_message = None;
                                    cx.notify();
                                }))
                                .child("×"),
                        ),
                )
            })
            .child(match snap {
                Some(snap) => self.render_active_session(snap, cx).into_any_element(),
                None => self.render_empty_stage(cx).into_any_element(),
            })
    }

    fn render_empty_stage(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let project = self
            .selected_project_id
            .as_deref()
            .and_then(|pid| self.service.get_project(pid));

        let (title, subtitle, proj_id) = match project {
            Some(p) => (p.name, shorten_path(&p.root_path), Some(p.id)),
            None => (
                "All-in-One".to_string(),
                "添加一个项目目录，开始多 Agent 对话与工作区协作".to_string(),
                None,
            ),
        };

        let kbd = |keys: &'static str, label: &'static str| {
            div()
                .flex()
                .items_center()
                .gap_1p5()
                .child(
                    div()
                        .px_1p5()
                        .py_0p5()
                        .rounded_sm()
                        .bg(c(BG_PANEL))
                        .border_1()
                        .border_color(c(BORDER_SUBTLE))
                        .text_size(crate::theme::fs(10.0))
                        .text_color(c(TEXT_SECONDARY))
                        .child(keys),
                )
                .child(
                    div()
                        .text_size(crate::theme::fs(11.0))
                        .text_color(c(TEXT_MUTED))
                        .child(label),
                )
        };

        div()
            .flex_1()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .px_6()
            .pb_8()
            .gap_5()
            .child(
                // Minimal borderless header lockup directly on the canvas
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_2p5()
                    .child(
                        div()
                            .w(px(44.0))
                            .h(px(44.0))
                            .rounded_xl()
                            .bg(c(BG_PANEL))
                            .border_1()
                            .border_color(c(BORDER_SUBTLE))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon(IconName::Sparkles, 20.0).text_color(c(TEXT_SECONDARY))),
                    )
                    .child(
                        div()
                            .mt_1()
                            .text_lg()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(c(TEXT_PRIMARY))
                            .child(title),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(c(TEXT_MUTED))
                            .child(subtitle),
                    ),
            )
            .child(
                // Restrained icon action row
                div()
                    .flex()
                    .items_center()
                    .gap_2p5()
                    .when_some(proj_id.clone(), |d, pid| {
                        d.child(
                            action_button("empty-new-session")
                                .primary()
                                .icon(IconName::Plus)
                                .label("新建会话")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.open_new_session_modal_for_current(window, cx);
                                })),
                        )
                        .child(
                            action_button("empty-import-history")
                                .secondary()
                                .icon(IconName::Download)
                                .label("导入历史对话")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.open_import_native_modal(pid.clone(), cx);
                                })),
                        )
                    })
                    .when(proj_id.is_none(), |d| {
                        d.child(
                            action_button("empty-add-project")
                                .primary()
                                .icon(IconName::FolderPlus)
                                .label("添加项目")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.open_add_project_modal(window, cx);
                                })),
                        )
                    }),
            )
            .child(
                // Subtle shortcut hints
                div()
                    .mt_2()
                    .flex()
                    .items_center()
                    .gap_4()
                    .child(kbd("Ctrl K", "快捷检索"))
                    .child(kbd("Ctrl B", "切换侧栏"))
                    .child(kbd("Enter", "发送消息")),
            )
    }

    fn render_active_session(
        &self,
        snap: SessionViewSnapshot,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let is_running = matches!(
            snap.record.status,
            SessionStatus::Running | SessionStatus::Connecting | SessionStatus::WaitingPermission
        );
        let enabled = self.service.agent_settings().agents[&snap.record.agent_kind].enabled;
        let needs_reconnect = !snap.connected
            || matches!(
                snap.record.status,
                SessionStatus::Interrupted | SessionStatus::Error
            );
        let sid_reconnect = snap.record.id.clone();

        let env_tag = snap
            .record
            .worktree_branch
            .clone()
            .map(|b| format!("Worktree: {b}"))
            .unwrap_or_else(|| self.current_project_env().label());
        let is_wt = snap.record.worktree_branch.is_some();

        let short_cwd = shorten_path(&snap.record.cwd);
        let slash_suggestions_empty = self.current_slash_suggestions(cx).is_empty();

        let full_cwd = snap.record.cwd.clone();
        let cwd_copied = self.copied_key.as_deref() == Some("subbar-cwd");
        let is_streaming_follow = is_running && self.timeline_auto_follow;
        let pin_to_bottom = is_streaming_follow
            || self
                .timeline_pin_until
                .is_some_and(|until| std::time::Instant::now() < until);
        if pin_to_bottom {
            self.timeline_scroll_handle.scroll_to_bottom();
        }
        let timeline_max_y = f32::from(self.timeline_scroll_handle.max_offset().y);
        let timeline_cur_y = f32::from(self.timeline_scroll_handle.offset().y);
        let show_scroll_to_bottom = !pin_to_bottom
            && timeline_max_y > 24.0
            && (timeline_max_y + timeline_cur_y) > 48.0;

        let running_status_text: Option<String> = if is_running {
            match snap.record.status {
                SessionStatus::Connecting => Some("连接中...".to_string()),
                SessionStatus::WaitingPermission => Some("等待审批...".to_string()),
                _ => {
                    let active_tool = snap.timeline.iter().rev().find_map(|item| match item {
                        TimelineItem::ToolCall(tc)
                            if !matches!(tc.status.as_str(), "completed" | "failed" | "error") =>
                        {
                            let raw_title = tc
                                .title
                                .as_deref()
                                .filter(|s| !s.trim().is_empty())
                                .unwrap_or(&tc.name);
                            let title = single_line_preview(raw_title, 80);
                            Some(format!("执行 · {title}"))
                        }
                        _ => None,
                    });
                    if active_tool.is_some() {
                        active_tool
                    } else {
                        // Hide "思考中..." once the assistant has started streaming reply text at the tail.
                        let streaming_answer = matches!(
                            snap.timeline.last(),
                            Some(TimelineItem::AssistantMessage { text, .. })
                                if !text.trim().is_empty()
                        );
                        (!streaming_answer).then(|| "思考中...".to_string())
                    }
                }
            }
        } else {
            None
        };

        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(
                // iShell Pro style sub-toolbar: dot + title + env pill + cwd pill + right controls
                div()
                    .h(px(SUBBAR_HEIGHT))
                    .w_full()
                    .px_3()
                    .bg(c(BG_PANEL))
                    .border_b_1()
                    .border_color(c(BORDER_SUBTLE))
                    .overflow_hidden()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .w(px(7.0))
                                    .h(px(7.0))
                                    .rounded_full()
                                    .bg(status_color(snap.record.status)),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .max_w(px(200.0))
                                    .truncate()
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(c(TEXT_PRIMARY))
                                    .child(snap.record.title.clone()),
                            )
                            .when(self.side_parents.contains_key(&snap.record.id), |d| {
                                let child = snap.record.id.clone();
                                d.child(
                                    Button::new("return-to-main")
                                        .xsmall()
                                        .ghost()
                                        .label("返回原会话")
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.return_to_parent(&child, cx)
                                        })),
                                )
                            })
                            .when(snap.config.fast_mode == Some(true), |d| {
                                d.child(div().text_xs().text_color(c(ACCENT_AMBER)).child("快速"))
                            })
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .px_1p5()
                                    .py_0p5()
                                    .rounded_sm()
                                    .bg(if is_wt {
                                        c(ACCENT_AMBER_BG)
                                    } else {
                                        c(BG_CARD)
                                    })
                                    .text_size(crate::theme::fs(10.0))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(if is_wt {
                                        c(ACCENT_AMBER)
                                    } else {
                                        c(TEXT_SECONDARY)
                                    })
                                    .child(env_tag),
                            )
                            .child(
                                div()
                                    .id("subbar-cwd-copy")
                                    .min_w_0()
                                    .px_1p5()
                                    .py_0p5()
                                    .rounded_sm()
                                    .bg(c(BG_CARD))
                                    .hover(|s| s.bg(c(BG_HOVER)))
                                    .cursor_pointer()
                                    .tooltip(tip("点击复制当前工作目录路径"))
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.copy_text_with_feedback(
                                            "subbar-cwd",
                                            full_cwd.clone(),
                                            Some("已复制工作目录路径"),
                                            cx,
                                        );
                                    }))
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(crate::theme::fs(11.0))
                                            .text_color(c(TEXT_MUTED))
                                            .child(short_cwd),
                                    )
                                    .child(
                                        icon(
                                            if cwd_copied {
                                                IconName::Check
                                            } else {
                                                IconName::Copy
                                            },
                                            11.0,
                                        )
                                        .text_color(if cwd_copied {
                                            c(ACCENT_GREEN)
                                        } else {
                                            c(TEXT_MUTED)
                                        }),
                                    ),
                            ),
                    )
                    .when(needs_reconnect, |d| {
                        d.child(
                            Button::new("reconnect-session-btn")
                                .xsmall()
                                .primary()
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    if enabled {
                                        this.connect_session(sid_reconnect.clone(), cx);
                                    } else {
                                        this.open_settings(window, cx);
                                    }
                                }))
                                .label(if enabled { "连接 / 原会话续接" } else { "已停用 · 前往设置" }),
                        )
                    }),
            )
            .child(
                // Scrollable rich conversation canvas + vertical scrollbar + floating scroll-to-bottom button
                div()
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .child(
                        div()
                            .id("timeline-scroll")
                            .size_full()
                            .track_scroll(&self.timeline_scroll_handle)
                            .overflow_y_scroll()
                            .on_scroll(cx.listener(|this, ev, _, cx| {
                                this.handle_timeline_scroll(ev, cx);
                            }))
                            .px_5()
                            .pt_5()
                            .pb_2()
                            .flex()
                            .flex_col()
                            .items_center()
                            .child(
                                div()
                                    .w_full()
                                    .max_w(gpui::rems(56.0))
                                    .flex_none()
                                    .pb_8()
                                    .flex()
                                    .flex_col()
                                    .gap_5()
                                    .children(self.render_timeline_blocks(
                                        &snap.record.id,
                                        &snap.timeline,
                                        &snap.record.cwd,
                                        is_running,
                                        cx,
                                    ))
                                    .when_some(running_status_text, |d, status_text| {
                                        d.child(
                                            div().flex().items_center().child(
                                                div()
                                                    .max_w(px(360.0))
                                                    .overflow_hidden()
                                                    .px_2p5()
                                                    .py_1()
                                                    .rounded_full()
                                                    .bg(c(BG_PANEL))
                                                    .border_1()
                                                    .border_color(c(BORDER_SUBTLE))
                                                    .flex()
                                                    .items_center()
                                                    .gap_1p5()
                                                    .child(
                                                        div()
                                                            .flex_shrink_0()
                                                            .w(px(6.0))
                                                            .h(px(6.0))
                                                            .rounded_full()
                                                            .bg(status_color(snap.record.status)),
                                                    )
                                                    .child(
                                                        div()
                                                            .min_w_0()
                                                            .truncate()
                                                            .text_size(crate::theme::fs(11.0))
                                                            .text_color(c(TEXT_SECONDARY))
                                                            .child(status_text),
                                                    ),
                                            ),
                                        )
                                    })
                                    .when(pin_to_bottom, |d| {
                                        // Follow async TextView height growth on the same cycle
                                        // (both while streaming and right after mounting a session).
                                        let scroll_handle = self.timeline_scroll_handle.clone();
                                        d.child(
                                            canvas(
                                                |_, _, _| (),
                                                move |_, _, window, _| {
                                                    let max_y =
                                                        f32::from(scroll_handle.max_offset().y);
                                                    let cur_y = f32::from(scroll_handle.offset().y);
                                                    if max_y > 0.0 && (max_y + cur_y) > 1.5 {
                                                        scroll_handle.set_offset(point(
                                                            px(0.0),
                                                            px(-max_y),
                                                        ));
                                                        scroll_handle.scroll_to_bottom();
                                                        window.refresh();
                                                    }
                                                },
                                            )
                                            .w_full()
                                            .h(px(0.0)),
                                        )
                                    }),
                            ),
                    )
                    // Mount scrollbar AFTER scroll viewport so the overlay paints & receives drags on top
                    .vertical_scrollbar(&self.timeline_scroll_handle)
                    .when(show_scroll_to_bottom && slash_suggestions_empty, |d| {
                        // Align right-flush with the 860px content column & composer card
                        d.child(
                            div()
                                .absolute()
                                .bottom(px(12.0))
                                .left_0()
                                .right_0()
                                .px_5()
                                .flex()
                                .justify_center()
                                .child(
                                    div()
                                        .w_full()
                                        .max_w(gpui::rems(56.0))
                                        .flex()
                                        .justify_end()
                                        .child(
                                            div()
                                                .id("scroll-to-bottom-btn")
                                                .w(px(32.0))
                                                .h(px(32.0))
                                                .rounded_full()
                                                .bg(c(BG_CARD))
                                                .border_1()
                                                .border_color(c(BORDER_STRONG))
                                                .shadow(popover_shadow())
                                                .cursor_pointer()
                                                .hover(|s| {
                                                    s.bg(c(BG_HOVER)).border_color(c(TEXT_MUTED))
                                                })
                                                .tooltip(tip("回到底部"))
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                    cx.stop_propagation();
                                                })
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.scroll_timeline_to_bottom(cx);
                                                }))
                                                .child(
                                                    icon(IconName::ArrowDown, 14.0)
                                                        .text_color(c(TEXT_PRIMARY)),
                                                ),
                                        ),
                                ),
                        )
                    }),
            )
            .child(self.render_composer_area(&snap, is_running, cx))
    }
}

pub(super) fn popover_shadow() -> Vec<BoxShadow> {
    vec![BoxShadow {
        color: hsla(0.0, 0.0, 0.0, 0.48),
        offset: point(px(0.0), px(8.0)),
        blur_radius: px(24.0),
        spread_radius: px(0.0),
        inset: false,
    }]
}

/// Collapses newlines and consecutive whitespace into single spaces so fixed-height
/// single-line rows (tool headers, running pills, thought summaries) never overflow vertically.
pub(super) fn single_line_preview(raw: &str, max_chars: usize) -> String {
    let mut out = String::new();
    let mut prev_space = false;
    let mut count = 0usize;
    for ch in raw.trim().chars() {
        if ch.is_whitespace() {
            if !prev_space && !out.is_empty() {
                if count >= max_chars {
                    out.push('…');
                    break;
                }
                out.push(' ');
                count += 1;
                prev_space = true;
            }
        } else {
            if count >= max_chars {
                out.push('…');
                break;
            }
            out.push(ch);
            count += 1;
            prev_space = false;
        }
    }
    out
}

/// Escapes plain text into minimal HTML preserving line breaks so `TextView::html`
/// renders verbatim conversation text with native drag-selection support.
pub(super) fn plain_text_to_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 16);
    out.push_str("<p>");
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\r' => {}
            '\n' => out.push_str("<br/>"),
            other => out.push(other),
        }
    }
    out.push_str("</p>");
    out
}


#[cfg(test)]
mod tests {
    use super::timeline::{collapsible_activity_prefix_len, summarize_activity_group};
    use super::{plain_text_to_html, single_line_preview};
    use aio_agent::ToolCallState;
    use aio_workbench::TimelineItem;

    fn sample_tool(name: &str, status: &str) -> TimelineItem {
        TimelineItem::ToolCall(ToolCallState {
            tool_call_id: format!("id-{name}-{status}"),
            name: name.into(),
            title: None,
            kind: None,
            status: status.into(),
            locations: Vec::new(),
            raw_input: None,
            raw_output: None,
            diff_preview: None,
        })
    }

    #[test]
    fn collapses_alternating_thought_and_tool_steps_while_keeping_running_tail_visible() {
        let items = vec![
            TimelineItem::Thought {
                id: "t1".into(),
                text: "inspect pod".into(),
            },
            sample_tool("run_command", "completed"),
            TimelineItem::Thought {
                id: "t2".into(),
                text: "read output".into(),
            },
            sample_tool("read_file", "completed"),
            sample_tool("run_command", "in_progress"),
        ];
        assert_eq!(collapsible_activity_prefix_len(&items), 4);
        let (heading, summary, has_failure) = summarize_activity_group(&items[..4]);
        assert_eq!(heading, "执行过程 · 2 步");
        assert_eq!(summary, "思考 2 · 读取 1 · 命令 1");
        assert!(!has_failure);

        let all_done = &items[..4];
        assert_eq!(collapsible_activity_prefix_len(all_done), 4);
    }

    #[test]
    fn flattens_multiline_tool_commands_without_vertical_overflow() {
        let cmd = "KUBECONFIG=/home/user/.kube/cfg bash -c '\nPOD=demo-pod\n  echo \"=== Pod status ===\"'";
        let flat = single_line_preview(cmd, 160);
        assert!(!flat.contains('\n'));
        assert!(!flat.contains('\r'));
        assert_eq!(
            flat,
            "KUBECONFIG=/home/user/.kube/cfg bash -c ' POD=demo-pod echo \"=== Pod status ===\"'"
        );

        let short = single_line_preview("第一行内容\n第二行内容", 6);
        assert_eq!(short, "第一行内容 …");
    }

    #[test]
    fn escapes_plain_text_for_selectable_html_preserving_breaks() {
        assert_eq!(
            plain_text_to_html("a < b & c > d\r\n第二行"),
            "<p>a &lt; b &amp; c &gt; d<br/>第二行</p>"
        );
    }

    #[test]
    fn parses_agy_multiple_choice_prompt_and_ignores_normal_numbered_reports() {
        let prompt_text = "\
检测到本机已登录 registry.example.com，请确认要推送的镜像地址？（或选 Other 指定其他仓库与标签）

- [1] (Recommended) registry.example.com/library/app:0.1.0（公共基础镜像库）
- [2] registry.example.com/team/app:0.1.0（项目库）
- [3] 同时推送生产版与轻量版";

        let parsed = super::timeline::parse_interactive_choices(prompt_text)
            .expect("should parse [1]..[3] choice prompt");
        assert!(parsed.preamble.contains("请确认要推送的镜像地址"));
        assert_eq!(parsed.options.len(), 3);
        assert!(parsed.options[0].recommended);
        assert_eq!(parsed.options[0].number, 1);
        assert!(parsed.options[0].label.starts_with("registry.example.com/library/app:0.1.0"));
        assert!(!parsed.options[1].recommended);
        assert_eq!(parsed.options[2].number, 3);

        // Regular numbered weekly summary without question/bracket format must stay plain Markdown.
        let report = "本周主要完成了以下事项：\n\n1. 修复数据库连接超时\n2. 优化构建缓存";
        assert!(super::timeline::parse_interactive_choices(report).is_none());
    }
}
