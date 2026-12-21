use aio_agent::{ConfigKey, SelectOption, ToolCallState};
use aio_workbench::{NoticeLevel, SessionStatus, SessionViewSnapshot, TimelineItem, is_image_path};
use gpui::{
    Anchor, AnyElement, BoxShadow, Context, InteractiveElement, IntoElement, MouseButton,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, canvas, div, hsla, img, point,
    prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::Textarea;
use gpui_component::popover::Popover;
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::text::TextView;
use gpui_component::{Disableable as _, Sizable as _};

use crate::app_view::{AioApp, is_ui_meta_command};
use crate::theme::{
    ACCENT_AMBER, ACCENT_AMBER_BG, ACCENT_BLUE, ACCENT_GREEN, ACCENT_GREEN_BG, ACCENT_RED,
    ACCENT_RED_BG, BG_ACTIVE, BG_CANVAS, BG_CARD, BG_HOVER, BG_PANEL, BORDER_STRONG, BORDER_SUBTLE,
    IconName, SUBBAR_HEIGHT, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, action_button, c, icon,
    status_color, tip,
};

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

        let provider = self.service.provider(snap.record.agent_kind);
        let defaults = provider.options();
        let full_access_mode = provider.full_access_mode();
        let mode_options =
            localized_options(&snap.config.available_modes, defaults.available_modes);
        let thought_options = localized_options(
            &snap.config.available_thought_levels,
            defaults.available_thought_levels,
        );
        let model_options = snap.config.available_models.clone();
        let mode_raw = snap
            .config
            .mode
            .clone()
            .or_else(|| snap.record.mode_id.clone())
            .unwrap_or_default();
        let mode_label = option_label(&mode_options, &mode_raw, "原生策略");

        let model_raw = snap
            .config
            .model
            .clone()
            .or_else(|| snap.record.model_id.clone());
        let model_label = model_raw
            .as_deref()
            .and_then(|val| {
                snap.config
                    .available_models
                    .iter()
                    .find(|o| o.value == val)
                    .map(|o| o.name.clone())
            })
            .or_else(|| model_raw.clone())
            .unwrap_or_else(|| "默认模型".to_string());

        let thought_raw = snap
            .config
            .thought_level
            .clone()
            .or_else(|| snap.record.thought_level.clone())
            .unwrap_or_default();
        let thought_label = option_label(&thought_options, &thought_raw, "原生强度");

        let draft = self.composer.read(cx).value().to_string();
        let has_draft = !draft.trim().is_empty() || !self.pending_images.is_empty();

        // Filter and rank slash commands & `@` workspace files (matches keyboard navigation)
        let slash_suggestions = self.current_slash_suggestions(cx);
        let slash_active_idx = self.slash_selection.clamped(slash_suggestions.len());
        let at_suggestions = if slash_suggestions.is_empty() {
            self.current_at_file_suggestions(cx)
        } else {
            Vec::new()
        };
        let at_active_idx = self.slash_selection.clamped(at_suggestions.len());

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

        let weak_plus = cx.entity().downgrade();
        let weak_mode = cx.entity().downgrade();
        let weak_model = cx.entity().downgrade();
        let weak_thought = cx.entity().downgrade();
        let cur_mode_val = mode_raw.clone();
        let cur_model_val = model_raw.clone().unwrap_or_default();
        let cur_thought_val = thought_raw.clone();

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
                    .when(show_scroll_to_bottom && slash_suggestions.is_empty(), |d| {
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
            .child(
                // Floating Codex-style rounded composer card + slash command popup above it
                div()
                    .w_full()
                    .px_5()
                    .pt_2()
                    .pb_4()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_2()
                    .when(!slash_suggestions.is_empty(), |d| {
                        d.child(
                            div()
                                .w_full()
                                .min_w_0()
                                .max_w(gpui::rems(56.0))
                                .max_h(px(268.0))
                                .id("composer-slash-popup")
                                .track_scroll(self.slash_selection.scroll_handle())
                                .overflow_y_scroll()
                                .rounded_xl()
                                .bg(c(BG_PANEL))
                                .border_1()
                                .border_color(c(BORDER_STRONG))
                                .shadow(popover_shadow())
                                .p_1p5()
                                .flex()
                                .flex_col()
                                .gap_0p5()
                                .children(slash_suggestions.into_iter().enumerate().map(
                                    |(i, cmd)| {
                                        let is_selected = i == slash_active_idx;
                                        let cmd_name = cmd.name.clone();
                                        let cmd_name_click = cmd.name.clone();
                                        let is_meta = is_ui_meta_command(&cmd_name);
                                        let symbol = super::commands::command_icon(
                                            &cmd_name, provider.commands(),
                                        );
                                        let desc = cmd.description.clone();
                                        div()
                                            .id(SharedString::from(format!(
                                                "slash-cmd-{cmd_name}"
                                            )))
                                            .h(px(34.0))
                                            .flex_shrink_0()
                                            .px_3()
                                            .rounded_lg()
                                            .cursor_pointer()
                                            .bg(if is_selected {
                                                c(BG_ACTIVE)
                                            } else {
                                                c(BG_PANEL)
                                            })
                                            .hover(|s| s.bg(c(BG_CARD)))
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .gap_3()
                                            .on_hover(cx.listener(move |this, hovered, _, cx| {
                                                if *hovered && this.slash_selection.index() != i {
                                                    this.slash_selection.set_without_scroll(i);
                                                    cx.notify();
                                                }
                                            }))
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.apply_slash_command(
                                                    &cmd_name_click,
                                                    window,
                                                    cx,
                                                );
                                            }))
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .flex()
                                                    .items_center()
                                                    .gap_2p5()
                                                    .child(
                                                        icon(symbol, 14.0).text_color(
                                                            if is_selected {
                                                                c(TEXT_PRIMARY)
                                                            } else {
                                                                c(TEXT_MUTED)
                                                            },
                                                        ),
                                                    )
                                                    .child(
                                                        div()
                                                            .flex_shrink_0()
                                                            .text_xs()
                                                            .font_weight(gpui::FontWeight::MEDIUM)
                                                            .text_color(c(TEXT_PRIMARY))
                                                            .child(crate::app_view::command_text(&cmd_name)),
                                                    )
                                                    .child(
                                                        div()
                                                            .flex_1()
                                                            .min_w_0()
                                                            .truncate()
                                                            .text_xs()
                                                            .text_color(if is_selected {
                                                                c(TEXT_SECONDARY)
                                                            } else {
                                                                c(TEXT_MUTED)
                                                            })
                                                            .child(desc),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .flex_shrink_0()
                                                    .flex()
                                                    .items_center()
                                                    .gap_1p5()
                                                    .when(is_meta, |d| {
                                                        d.child(
                                                            div()
                                                                .px_1p5()
                                                                .py_0p5()
                                                                .rounded_sm()
                                                                .bg(c(BG_CARD))
                                                                .text_size(crate::theme::fs(10.0))
                                                                .text_color(c(TEXT_MUTED))
                                                                .child("面板"),
                                                        )
                                                    })
                                                    .child(if is_selected {
                                                        div()
                                                            .px_1p5()
                                                            .py_0p5()
                                                            .rounded_sm()
                                                            .bg(c(BG_PANEL))
                                                            .border_1()
                                                            .border_color(c(BORDER_SUBTLE))
                                                            .text_size(crate::theme::fs(10.0))
                                                            .text_color(c(TEXT_SECONDARY))
                                                            .child("Enter")
                                                            .into_any_element()
                                                    } else {
                                                        icon(IconName::ChevronRight, 12.0)
                                                            .text_color(c(TEXT_MUTED))
                                                            .into_any_element()
                                                    }),
                                            )
                                    },
                                )),
                        )
                    })
                    .when(!at_suggestions.is_empty(), |d| {
                        d.child(
                            div()
                                .w_full()
                                .min_w_0()
                                .max_w(gpui::rems(56.0))
                                .max_h(px(268.0))
                                .id("composer-at-popup")
                                .track_scroll(self.slash_selection.scroll_handle())
                                .overflow_y_scroll()
                                .rounded_xl()
                                .bg(c(BG_PANEL))
                                .border_1()
                                .border_color(c(BORDER_STRONG))
                                .shadow(popover_shadow())
                                .p_1p5()
                                .flex()
                                .flex_col()
                                .gap_0p5()
                                .children(at_suggestions.into_iter().enumerate().map(|(i, rel)| {
                                    let is_selected = i == at_active_idx;
                                    let rel_click = rel.clone();
                                    let (dir_part, file_part) = match rel.rsplit_once('/') {
                                        Some((d, f)) => (Some(d.to_string()), f.to_string()),
                                        None => (None, rel.clone()),
                                    };
                                    div()
                                        .id(SharedString::from(format!("at-file-{i}")))
                                        .h(px(32.0))
                                        .flex_shrink_0()
                                        .px_3()
                                        .rounded_lg()
                                        .cursor_pointer()
                                        .bg(if is_selected {
                                            c(BG_ACTIVE)
                                        } else {
                                            c(BG_PANEL)
                                        })
                                        .hover(|s| s.bg(c(BG_CARD)))
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap_3()
                                        .on_hover(cx.listener(move |this, hovered, _, cx| {
                                            if *hovered && this.slash_selection.index() != i {
                                                this.slash_selection.set_without_scroll(i);
                                                cx.notify();
                                            }
                                        }))
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.apply_at_file(&rel_click, window, cx);
                                        }))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .flex()
                                                .items_center()
                                                .gap_2()
                                                .child(
                                                    icon(IconName::FileText, 13.0).text_color(
                                                        if is_selected {
                                                            c(TEXT_PRIMARY)
                                                        } else {
                                                            c(TEXT_MUTED)
                                                        },
                                                    ),
                                                )
                                                .child(
                                                    div()
                                                        .flex_shrink_0()
                                                        .text_xs()
                                                        .font_weight(gpui::FontWeight::MEDIUM)
                                                        .text_color(c(TEXT_PRIMARY))
                                                        .child(file_part),
                                                )
                                                .when_some(dir_part, |d, dir_s| {
                                                    d.child(
                                                        div()
                                                            .flex_1()
                                                            .min_w_0()
                                                            .truncate()
                                                            .text_size(crate::theme::fs(11.0))
                                                            .text_color(c(TEXT_MUTED))
                                                            .child(dir_s),
                                                    )
                                                }),
                                        )
                                        .when(is_selected, |d| {
                                            d.child(
                                                div()
                                                    .px_1p5()
                                                    .py_0p5()
                                                    .rounded_sm()
                                                    .bg(c(BG_PANEL))
                                                    .border_1()
                                                    .border_color(c(BORDER_SUBTLE))
                                                    .text_size(crate::theme::fs(10.0))
                                                    .text_color(c(TEXT_SECONDARY))
                                                    .child("Tab"),
                                            )
                                        })
                                })),
                        )
                    })
                    .when(!snap.queued_prompts.is_empty(), |d| {
                        let queued_sid = snap.record.id.clone();
                        let queued_count = snap.queued_prompts.len();
                        let queued_items = snap.queued_prompts.clone();
                        d.child(
                            div()
                                .w_full()
                                .min_w_0()
                                .max_w(gpui::rems(56.0))
                                .rounded_xl()
                                .bg(c(BG_PANEL))
                                .border_1()
                                .border_color(c(BORDER_SUBTLE))
                                .px_3()
                                .py_2()
                                .flex()
                                .flex_col()
                                .gap_1p5()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap_2()
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap_1p5()
                                                .text_size(crate::theme::fs(11.0))
                                                .text_color(c(TEXT_MUTED))
                                                .child(
                                                    div()
                                                        .w(px(6.0))
                                                        .h(px(6.0))
                                                        .rounded_full()
                                                        .bg(c(ACCENT_BLUE)),
                                                )
                                                .child(format!(
                                                    "待发送队列 · {queued_count} 条{}",
                                                    if is_running {
                                                        "（当前轮次完成后自动发送）"
                                                    } else {
                                                        ""
                                                    }
                                                )),
                                        )
                                        .when(!is_running, |hdr| {
                                            let flush_sid = queued_sid.clone();
                                            hdr.child(
                                                div()
                                                    .id("queued-flush-now")
                                                    .px_2()
                                                    .py_0p5()
                                                    .rounded_sm()
                                                    .cursor_pointer()
                                                    .bg(c(crate::theme::ACCENT_BLUE_BG))
                                                    .text_size(crate::theme::fs(11.0))
                                                    .text_color(c(ACCENT_BLUE))
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.service
                                                            .flush_next_queued_prompt(&flush_sid);
                                                        cx.notify();
                                                    }))
                                                    .child("立即发送"),
                                            )
                                        }),
                                )
                                .children(queued_items.into_iter().enumerate().map(|(qi, item)| {
                                    let rm_sid = queued_sid.clone();
                                    let rm_id = item.id.clone();
                                    let preview = single_line_preview(&item.text, 120);
                                    let img_suffix = if item.image_paths.is_empty() {
                                        String::new()
                                    } else {
                                        format!(" · {} 张图片", item.image_paths.len())
                                    };
                                    div()
                                        .w_full()
                                        .min_w_0()
                                        .px_2()
                                        .py_1()
                                        .rounded_md()
                                        .bg(c(BG_CARD))
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap_2()
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .truncate()
                                                .text_size(crate::theme::fs(12.0))
                                                .text_color(c(TEXT_SECONDARY))
                                                .child(format!("{preview}{img_suffix}")),
                                        )
                                        .child(
                                            div()
                                                .id(SharedString::from(format!(
                                                    "rm-queued-prompt-{qi}"
                                                )))
                                                .flex_shrink_0()
                                                .w(px(18.0))
                                                .h(px(18.0))
                                                .rounded_sm()
                                                .cursor_pointer()
                                                .hover(|s| s.bg(c(BG_HOVER)))
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .tooltip(tip("取消排队"))
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.service
                                                        .remove_queued_prompt(&rm_sid, &rm_id);
                                                    cx.notify();
                                                }))
                                                .child(
                                                    icon(IconName::X, 11.0)
                                                        .text_color(c(TEXT_MUTED)),
                                                ),
                                        )
                                })),
                        )
                    })
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .max_w(gpui::rems(56.0))
                            .rounded_2xl()
                            .bg(c(BG_PANEL))
                            .border_1()
                            .border_color(c(BORDER_STRONG))
                            .shadow(vec![BoxShadow {
                                color: hsla(0.0, 0.0, 0.0, 0.32),
                                offset: point(px(0.0), px(6.0)),
                                blur_radius: px(18.0),
                                spread_radius: px(0.0),
                                inset: false,
                            }])
                            .px_4()
                            .pt_3()
                            .pb_2p5()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .when(!self.pending_images.is_empty(), |d| {
                                d.child(
                                    div()
                                        .w_full()
                                        .flex()
                                        .flex_wrap()
                                        .items_center()
                                        .gap_2()
                                        .children(self.pending_images.iter().enumerate().map(
                                            |(idx, path)| {
                                                let host_path =
                                                    self.current_project_env().to_host_path(path);
                                                let fname = host_path
                                                    .file_name()
                                                    .and_then(|n| n.to_str())
                                                    .unwrap_or("image")
                                                    .to_string();
                                                div()
                                                    .id(SharedString::from(format!(
                                                        "pending-img-{idx}"
                                                    )))
                                                    .h(px(40.0))
                                                    .pl_1()
                                                    .pr_2()
                                                    .rounded_lg()
                                                    .bg(c(BG_CARD))
                                                    .border_1()
                                                    .border_color(c(BORDER_SUBTLE))
                                                    .flex()
                                                    .items_center()
                                                    .gap_2()
                                                    .child(
                                                        img(host_path)
                                                            .w(px(30.0))
                                                            .h(px(30.0))
                                                            .rounded_md(),
                                                    )
                                                    .child(
                                                        div()
                                                            .max_w(px(140.0))
                                                            .truncate()
                                                            .text_size(crate::theme::fs(11.0))
                                                            .text_color(c(TEXT_SECONDARY))
                                                            .child(fname),
                                                    )
                                                    .child(
                                                        div()
                                                            .id(SharedString::from(format!(
                                                                "rm-pending-img-{idx}"
                                                            )))
                                                            .w(px(18.0))
                                                            .h(px(18.0))
                                                            .rounded_sm()
                                                            .cursor_pointer()
                                                            .hover(|s| s.bg(c(BG_HOVER)))
                                                            .flex()
                                                            .items_center()
                                                            .justify_center()
                                                            .on_click(cx.listener(
                                                                move |this, _, _, cx| {
                                                                    this.remove_pending_image(
                                                                        idx, cx,
                                                                    );
                                                                },
                                                            ))
                                                            .child(
                                                                icon(IconName::X, 11.0)
                                                                    .text_color(c(TEXT_MUTED)),
                                                            ),
                                                    )
                                            },
                                        )),
                                )
                            })
                            .child(
                                // Borderless multi-line input area
                                div()
                                    .w_full()
                                    .min_h(px(44.0))
                                    .child(Textarea::new(&self.composer).appearance(false)),
                            )
                            .child(
                                // Compact integrated composer toolbar with upward Popover pickers
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_2()
                                    .child(
                                        // Left: '+' actions Popover (image / clipboard / @file / slash) + upward Mode Popover
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_1p5()
                                            .child(
                                                Popover::new("composer-plus-popover")
                                                    .anchor(Anchor::BottomLeft)
                                                    .appearance(false)
                                                    .trigger(
                                                        Button::new("composer-plus-trigger")
                                                            .ghost()
                                                            .xsmall()
                                                            .compact()
                                                            .tooltip("添加图片、引用文件或命令")
                                                            .child(
                                                                icon(IconName::Plus, 14.0)
                                                                    .text_color(c(TEXT_SECONDARY)),
                                                            ),
                                                    )
                                                    .content(move |_, _, cx| {
                                                        let pop = cx.entity();
                                                        let app = weak_plus.clone();
                                                        let pop_img = pop.clone();
                                                        let app_img = app.clone();
                                                        let pop_paste = pop.clone();
                                                        let app_paste = app.clone();
                                                        let pop_at = pop.clone();
                                                        let app_at = app.clone();
                                                        let pop_slash = pop;
                                                        let app_slash = app;
                                                        div()
                                                            .w(px(224.0))
                                                            .p_1p5()
                                                            .rounded_xl()
                                                            .bg(c(BG_CARD))
                                                            .border_1()
                                                            .border_color(c(BORDER_STRONG))
                                                            .shadow(popover_shadow())
                                                            .flex()
                                                            .flex_col()
                                                            .gap_0p5()
                                                            .child(
                                                                div()
                                                                    .id("plus-attach-img")
                                                                    .px_2p5()
                                                                    .py_1p5()
                                                                    .rounded_lg()
                                                                    .cursor_pointer()
                                                                    .hover(|s| s.bg(c(BG_HOVER)))
                                                                    .flex()
                                                                    .items_center()
                                                                    .justify_between()
                                                                    .on_click(move |_, window, cx| {
                                                                        pop_img.update(cx, |st, cx| {
                                                                            st.dismiss(window, cx);
                                                                        });
                                                                        let _ = app_img.update(
                                                                            cx,
                                                                            |a, cx| {
                                                                                a.open_attach_image_modal(cx);
                                                                            },
                                                                        );
                                                                    })
                                                                    .child(
                                                                        div()
                                                                            .flex()
                                                                            .items_center()
                                                                            .gap_2()
                                                                            .text_xs()
                                                                            .text_color(c(TEXT_PRIMARY))
                                                                            .child(
                                                                                icon(IconName::Image, 13.0)
                                                                                    .text_color(c(TEXT_SECONDARY)),
                                                                            )
                                                                            .child("添加图片附件"),
                                                                    ),
                                                            )
                                                            .child(
                                                                div()
                                                                    .id("plus-paste-img")
                                                                    .px_2p5()
                                                                    .py_1p5()
                                                                    .rounded_lg()
                                                                    .cursor_pointer()
                                                                    .hover(|s| s.bg(c(BG_HOVER)))
                                                                    .flex()
                                                                    .items_center()
                                                                    .justify_between()
                                                                    .on_click(move |_, window, cx| {
                                                                        pop_paste.update(cx, |st, cx| {
                                                                            st.dismiss(window, cx);
                                                                        });
                                                                        let _ = app_paste.update(
                                                                            cx,
                                                                            |a, cx| {
                                                                                if !a.paste_clipboard_image(cx) {
                                                                                    a.show_toast("剪贴板中未检测到图片", cx);
                                                                                }
                                                                            },
                                                                        );
                                                                    })
                                                                    .child(
                                                                        div()
                                                                            .flex()
                                                                            .items_center()
                                                                            .gap_2()
                                                                            .text_xs()
                                                                            .text_color(c(TEXT_PRIMARY))
                                                                            .child(
                                                                                icon(IconName::ClipboardPaste, 13.0)
                                                                                    .text_color(c(TEXT_SECONDARY)),
                                                                            )
                                                                            .child("粘贴剪贴板图片"),
                                                                    )
                                                                    .child(
                                                                        div()
                                                                            .text_size(crate::theme::fs(10.0))
                                                                            .text_color(c(TEXT_MUTED))
                                                                            .child("Ctrl+V"),
                                                                    ),
                                                            )
                                                            .child(
                                                                div()
                                                                    .id("plus-at-file")
                                                                    .px_2p5()
                                                                    .py_1p5()
                                                                    .rounded_lg()
                                                                    .cursor_pointer()
                                                                    .hover(|s| s.bg(c(BG_HOVER)))
                                                                    .flex()
                                                                    .items_center()
                                                                    .justify_between()
                                                                    .on_click(move |_, window, cx| {
                                                                        pop_at.update(cx, |st, cx| {
                                                                            st.dismiss(window, cx);
                                                                        });
                                                                        let _ = app_at.update(
                                                                            cx,
                                                                            |a, cx| {
                                                                                a.ensure_at_file_cache();
                                                                                a.composer.update(cx, |st, cx| {
                                                                                    let cur = st.value().to_string();
                                                                                    let next = if cur.is_empty()
                                                                                        || cur.ends_with(char::is_whitespace)
                                                                                    {
                                                                                        format!("{cur}@")
                                                                                    } else {
                                                                                        format!("{cur} @")
                                                                                    };
                                                                                    st.set_value(next, window, cx);
                                                                                    st.focus(window, cx);
                                                                                });
                                                                                cx.notify();
                                                                            },
                                                                        );
                                                                    })
                                                                    .child(
                                                                        div()
                                                                            .flex()
                                                                            .items_center()
                                                                            .gap_2()
                                                                            .text_xs()
                                                                            .text_color(c(TEXT_PRIMARY))
                                                                            .child(
                                                                                icon(IconName::AtSign, 13.0)
                                                                                    .text_color(c(TEXT_SECONDARY)),
                                                                            )
                                                                            .child("引用项目文件"),
                                                                    )
                                                                    .child(
                                                                        div()
                                                                            .text_size(crate::theme::fs(10.0))
                                                                            .text_color(c(TEXT_MUTED))
                                                                            .child("@"),
                                                                    ),
                                                            )
                                                            .child(
                                                                div()
                                                                    .id("plus-slash-cmd")
                                                                    .px_2p5()
                                                                    .py_1p5()
                                                                    .rounded_lg()
                                                                    .cursor_pointer()
                                                                    .hover(|s| s.bg(c(BG_HOVER)))
                                                                    .flex()
                                                                    .items_center()
                                                                    .justify_between()
                                                                    .on_click(move |_, window, cx| {
                                                                        pop_slash.update(cx, |st, cx| {
                                                                            st.dismiss(window, cx);
                                                                        });
                                                                        let _ = app_slash.update(
                                                                            cx,
                                                                            |a, cx| {
                                                                                a.composer.update(cx, |st, cx| {
                                                                                    let cur = st.value().to_string();
                                                                                    if cur.trim().is_empty() {
                                                                                        st.set_value("/", window, cx);
                                                                                    }
                                                                                    st.focus(window, cx);
                                                                                });
                                                                                cx.notify();
                                                                            },
                                                                        );
                                                                    })
                                                                    .child(
                                                                        div()
                                                                            .flex()
                                                                            .items_center()
                                                                            .gap_2()
                                                                            .text_xs()
                                                                            .text_color(c(TEXT_PRIMARY))
                                                                            .child(
                                                                                icon(IconName::Terminal, 13.0)
                                                                                    .text_color(c(TEXT_SECONDARY)),
                                                                            )
                                                                            .child("斜杠命令"),
                                                                    )
                                                                    .child(
                                                                        div()
                                                                            .text_size(crate::theme::fs(10.0))
                                                                            .text_color(c(TEXT_MUTED))
                                                                            .child("/"),
                                                                    ),
                                                            )
                                                    }),
                                            )
                                            .child(
                                                Popover::new("composer-mode-popover")
                                                    .anchor(Anchor::BottomLeft)
                                                    .appearance(false)
                                                    .trigger(
                                                        Button::new("composer-mode-trigger")
                                                            .ghost()
                                                            .xsmall()
                                                            .compact()
                                                            .tooltip("选择执行权限模式")
                                                            .child(
                                                                div()
                                                                    .px_1p5()
                                                                    .flex()
                                                                    .items_center()
                                                                    .gap_1()
                                                                    .text_xs()
                                                                    .text_color(
                                                                        if Some(cur_mode_val.as_str()) == full_access_mode {
                                                                            c(ACCENT_AMBER)
                                                                        } else {
                                                                            c(TEXT_SECONDARY)
                                                                        },
                                                                    )
                                                                    .child(mode_label)
                                                                    .child(
                                                                        icon(
                                                                            IconName::ChevronDown,
                                                                            11.0,
                                                                        )
                                                                        .text_color(c(TEXT_MUTED)),
                                                                    ),
                                                            ),
                                                    )
                                                    .content(move |_, _, cx| {
                                                        let pop = cx.entity();
                                                        let app = weak_mode.clone();
                                                        let cur = cur_mode_val.clone();
                                                        div()
                                                            .w(px(292.0))
                                                            .p_1p5()
                                                            .rounded_xl()
                                                            .bg(c(BG_CARD))
                                                            .border_1()
                                                            .border_color(c(BORDER_STRONG))
                                                            .shadow(popover_shadow())
                                                            .flex()
                                                            .flex_col()
                                                            .gap_0p5()
                                                            .child(
                                                                div()
                                                                    .px_2p5()
                                                                    .py_1p5()
                                                                    .text_size(crate::theme::fs(11.0))
                                                                    .text_color(c(TEXT_MUTED))
                                                                    .child("执行权限模式"),
                                                            )
                                                            .children(
                                                                mode_options.iter().map(
                                                                    move |opt| {
                                                                        let selected =
                                                                            opt.value == cur;
                                                                        let is_danger =
                                                                            Some(opt.value.as_str()) == full_access_mode;
                                                                        let title =
                                                                            opt.name.clone();
                                                                        let desc = opt.description.clone().unwrap_or_default();
                                                                        let val = opt.value.clone();
                                                                        let pop_c = pop.clone();
                                                                        let app_c = app.clone();
                                                                        div()
                                                                            .id(SharedString::from(
                                                                                format!(
                                                                                    "mode-opt-{val}"
                                                                                ),
                                                                            ))
                                                                            .px_2p5()
                                                                            .py_2()
                                                                            .rounded_lg()
                                                                            .cursor_pointer()
                                                                            .bg(if selected {
                                                                                c(BG_ACTIVE)
                                                                            } else {
                                                                                c(BG_CARD)
                                                                            })
                                                                            .hover(|s| {
                                                                                s.bg(c(BG_HOVER))
                                                                            })
                                                                            .flex()
                                                                            .items_center()
                                                                            .justify_between()
                                                                            .gap_2()
                                                                            .on_click(
                                                                                move |_, window, cx| {
                                                                                    let v =
                                                                                        val.clone();
                                                                                    pop_c.update(
                                                                                        cx,
                                                                                        |st, cx| {
                                                                                            st.dismiss(
                                                                                                window,
                                                                                                cx,
                                                                                            );
                                                                                        },
                                                                                    );
                                                                                    let _ = app_c
                                                                                        .update(
                                                                                            cx,
                                                                                            |a, cx| {
                                                                                                a.set_config(
                                                                                                    ConfigKey::Mode,
                                                                                                    v,
                                                                                                    cx,
                                                                                                );
                                                                                            },
                                                                                        );
                                                                                },
                                                                            )
                                                                            .child(
                                                                                div()
                                                                                    .flex_1()
                                                                                    .min_w_0()
                                                                                    .flex()
                                                                                    .flex_col()
                                                                                    .gap_0p5()
                                                                                    .child(
                                                                                        div()
                                                                                            .text_xs()
                                                                                            .font_weight(
                                                                                                gpui::FontWeight::MEDIUM,
                                                                                            )
                                                                                            .text_color(
                                                                                                if is_danger {
                                                                                                    c(ACCENT_AMBER)
                                                                                                } else {
                                                                                                    c(TEXT_PRIMARY)
                                                                                                },
                                                                                            )
                                                                                            .child(title),
                                                                                    )
                                                                                    .child(
                                                                                        div()
                                                                                            .text_size(crate::theme::fs(11.0))
                                                                                            .text_color(c(TEXT_MUTED))
                                                                                            .child(desc),
                                                                                    ),
                                                                            )
                                                                            .when(selected, |d| {
                                                                                d.child(
                                                                                    icon(
                                                                                        IconName::Check,
                                                                                        13.0,
                                                                                    )
                                                                                    .text_color(c(
                                                                                        TEXT_PRIMARY,
                                                                                    )),
                                                                                )
                                                                            })
                                                                    },
                                                                ),
                                                            )
                                                    }),
                                            ),
                                    )
                                    .child(
                                        // Right: upward Model Popover + Thought Level Popover + circular Send/Stop
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_1p5()
                                            .child(
                                                Popover::new("composer-model-popover")
                                                    .anchor(Anchor::BottomRight)
                                                    .appearance(false)
                                                    .trigger(
                                                        Button::new("composer-model-trigger")
                                                            .ghost()
                                                            .xsmall()
                                                            .compact()
                                                            .tooltip("选择模型")
                                                            .child(
                                                                div()
                                                                    .max_w(px(180.0))
                                                                    .px_1p5()
                                                                    .flex()
                                                                    .items_center()
                                                                    .gap_1()
                                                                    .text_xs()
                                                                    .text_color(c(TEXT_PRIMARY))
                                                                    .child(
                                                                        div()
                                                                            .truncate()
                                                                            .child(model_label),
                                                                    )
                                                                    .child(
                                                                        icon(
                                                                            IconName::ChevronDown,
                                                                            11.0,
                                                                        )
                                                                        .text_color(c(TEXT_MUTED)),
                                                                    ),
                                                            ),
                                                    )
                                                    .content(move |_, _, cx| {
                                                        let pop = cx.entity();
                                                        let app = weak_model.clone();
                                                        let cur = cur_model_val.clone();
                                                        div()
                                                            .w(px(276.0))
                                                            .max_h(px(300.0))
                                                            .id("model-popover-scroll")
                                                            .overflow_y_scroll()
                                                            .p_1p5()
                                                            .rounded_xl()
                                                            .bg(c(BG_CARD))
                                                            .border_1()
                                                            .border_color(c(BORDER_STRONG))
                                                            .shadow(popover_shadow())
                                                            .flex()
                                                            .flex_col()
                                                            .gap_0p5()
                                                            .child(
                                                                div()
                                                                    .px_2p5()
                                                                    .py_1p5()
                                                                    .text_size(crate::theme::fs(11.0))
                                                                    .text_color(c(TEXT_MUTED))
                                                                    .child("选择模型"),
                                                            )
                                                            .when(model_options.is_empty(), |d| {
                                                                d.child(
                                                                    div()
                                                                        .px_2p5()
                                                                        .py_2()
                                                                        .text_xs()
                                                                        .text_color(c(TEXT_MUTED))
                                                                        .child("正在获取可用模型..."),
                                                                )
                                                            })
                                                            .children(
                                                                model_options.iter().map(
                                                                    move |opt| {
                                                                        let selected =
                                                                            opt.value == cur;
                                                                        let val = opt.value.clone();
                                                                        let name = opt.name.clone();
                                                                        let sub = opt
                                                                            .description
                                                                            .clone()
                                                                            .filter(|s| !s.is_empty())
                                                                            .or_else(|| {
                                                                                (opt.value
                                                                                    != opt.name)
                                                                                    .then(|| {
                                                                                        opt.value
                                                                                            .clone()
                                                                                    })
                                                                            });
                                                                        let pop_c = pop.clone();
                                                                        let app_c = app.clone();
                                                                        div()
                                                                            .id(SharedString::from(
                                                                                format!(
                                                                                    "model-opt-{val}"
                                                                                ),
                                                                            ))
                                                                            .px_2p5()
                                                                            .py_1p5()
                                                                            .rounded_lg()
                                                                            .cursor_pointer()
                                                                            .bg(if selected {
                                                                                c(BG_ACTIVE)
                                                                            } else {
                                                                                c(BG_CARD)
                                                                            })
                                                                            .hover(|s| {
                                                                                s.bg(c(BG_HOVER))
                                                                            })
                                                                            .flex()
                                                                            .items_center()
                                                                            .justify_between()
                                                                            .gap_2()
                                                                            .on_click(
                                                                                move |_, window, cx| {
                                                                                    let v =
                                                                                        val.clone();
                                                                                    pop_c.update(
                                                                                        cx,
                                                                                        |st, cx| {
                                                                                            st.dismiss(
                                                                                                window,
                                                                                                cx,
                                                                                            );
                                                                                        },
                                                                                    );
                                                                                    let _ = app_c
                                                                                        .update(
                                                                                            cx,
                                                                                            |a, cx| {
                                                                                                a.set_config(
                                                                                                    ConfigKey::Model,
                                                                                                    v,
                                                                                                    cx,
                                                                                                );
                                                                                            },
                                                                                        );
                                                                                },
                                                                            )
                                                                            .child(
                                                                                div()
                                                                                    .flex_1()
                                                                                    .min_w_0()
                                                                                    .flex()
                                                                                    .flex_col()
                                                                                    .gap_0p5()
                                                                                    .child(
                                                                                        div()
                                                                                            .text_xs()
                                                                                            .font_weight(
                                                                                                gpui::FontWeight::MEDIUM,
                                                                                            )
                                                                                            .text_color(
                                                                                                c(TEXT_PRIMARY),
                                                                                            )
                                                                                            .truncate()
                                                                                            .child(name),
                                                                                    )
                                                                                    .when_some(
                                                                                        sub,
                                                                                        |d, s| {
                                                                                            d.child(
                                                                                                div()
                                                                                                    .text_size(crate::theme::fs(10.0))
                                                                                                    .text_color(c(TEXT_MUTED))
                                                                                                    .truncate()
                                                                                                    .child(s),
                                                                                            )
                                                                                        },
                                                                                    ),
                                                                            )
                                                                            .when(selected, |d| {
                                                                                d.child(
                                                                                    icon(
                                                                                        IconName::Check,
                                                                                        13.0,
                                                                                    )
                                                                                    .text_color(c(
                                                                                        TEXT_PRIMARY,
                                                                                    )),
                                                                                )
                                                                            })
                                                                    },
                                                                ),
                                                            )
                                                    }),
                                            )
                                            .child(
                                                Popover::new("composer-thought-popover")
                                                    .anchor(Anchor::BottomRight)
                                                    .appearance(false)
                                                    .trigger(
                                                        Button::new("composer-thought-trigger")
                                                            .ghost()
                                                            .xsmall()
                                                            .compact()
                                                            .tooltip("选择思考深度")
                                                            .child(
                                                                div()
                                                                    .px_1p5()
                                                                    .flex()
                                                                    .items_center()
                                                                    .gap_0p5()
                                                                    .text_xs()
                                                                    .text_color(c(TEXT_MUTED))
                                                                    .child(thought_label),
                                                            ),
                                                    )
                                                    .content(move |_, _, cx| {
                                                        let pop = cx.entity();
                                                        let app = weak_thought.clone();
                                                        let cur = cur_thought_val.clone();
                                                        div()
                                                            .w(px(196.0))
                                                            .p_1p5()
                                                            .rounded_xl()
                                                            .bg(c(BG_CARD))
                                                            .border_1()
                                                            .border_color(c(BORDER_STRONG))
                                                            .shadow(popover_shadow())
                                                            .flex()
                                                            .flex_col()
                                                            .gap_0p5()
                                                            .child(
                                                                div()
                                                                    .px_2p5()
                                                                    .py_1p5()
                                                                    .text_size(crate::theme::fs(11.0))
                                                                    .text_color(c(TEXT_MUTED))
                                                                    .child("思考深度"),
                                                            )
                                                            .children(
                                                                thought_options
                                                                    .iter()
                                                                    .map(move |opt| {
                                                                        let selected =
                                                                            opt.value == cur;
                                                                        let val = opt.value.clone();
                                                                        let title =
                                                                            opt.name.clone();
                                                                        let desc = opt.description.clone().unwrap_or_default();
                                                                        let pop_c = pop.clone();
                                                                        let app_c = app.clone();
                                                                        div()
                                                                            .id(SharedString::from(
                                                                                format!(
                                                                                    "thought-opt-{val}"
                                                                                ),
                                                                            ))
                                                                            .px_2p5()
                                                                            .py_1p5()
                                                                            .rounded_lg()
                                                                            .cursor_pointer()
                                                                            .bg(if selected {
                                                                                c(BG_ACTIVE)
                                                                            } else {
                                                                                c(BG_CARD)
                                                                            })
                                                                            .hover(|s| {
                                                                                s.bg(c(BG_HOVER))
                                                                            })
                                                                            .flex()
                                                                            .items_center()
                                                                            .justify_between()
                                                                            .gap_2()
                                                                            .on_click(
                                                                                move |_, window, cx| {
                                                                                    let v =
                                                                                        val.clone();
                                                                                    pop_c.update(
                                                                                        cx,
                                                                                        |st, cx| {
                                                                                            st.dismiss(
                                                                                                window,
                                                                                                cx,
                                                                                            );
                                                                                        },
                                                                                    );
                                                                                    let _ = app_c
                                                                                        .update(
                                                                                            cx,
                                                                                            |a, cx| {
                                                                                                a.set_config(
                                                                                                    ConfigKey::ThoughtLevel,
                                                                                                    v,
                                                                                                    cx,
                                                                                                );
                                                                                            },
                                                                                        );
                                                                                },
                                                                            )
                                                                            .child(
                                                                                div()
                                                                                    .flex()
                                                                                    .flex_col()
                                                                                    .gap_0p5()
                                                                                    .child(
                                                                                        div()
                                                                                            .text_xs()
                                                                                            .font_weight(
                                                                                                gpui::FontWeight::MEDIUM,
                                                                                            )
                                                                                            .text_color(
                                                                                                c(TEXT_PRIMARY),
                                                                                            )
                                                                                            .child(title),
                                                                                    )
                                                                                    .child(
                                                                                        div()
                                                                                            .text_size(crate::theme::fs(10.0))
                                                                                            .text_color(c(TEXT_MUTED))
                                                                                            .child(desc),
                                                                                    ),
                                                                            )
                                                                            .when(selected, |d| {
                                                                                d.child(
                                                                                    icon(
                                                                                        IconName::Check,
                                                                                        13.0,
                                                                                    )
                                                                                    .text_color(c(
                                                                                        TEXT_PRIMARY,
                                                                                    )),
                                                                                )
                                                                            })
                                                                    }),
                                                            )
                                                    }),
                                            )
                                            .child(if is_running {
                                                Button::new("cancel-turn-btn")
                                                    .danger()
                                                    .small()
                                                    .ml_1()
                                                    .size(px(30.))
                                                    .rounded(px(15.))
                                                    .tooltip("中断当前生成")
                                                    .icon(IconName::Square)
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.cancel_current_turn(cx);
                                                    }))
                                            } else {
                                                Button::new("send-prompt-btn")
                                                    .small()
                                                    .primary()
                                                    .ml_1()
                                                    .size(px(30.))
                                                    .rounded(px(15.))
                                                    .disabled(!has_draft)
                                                    .tooltip("发送消息 (Enter · Shift+Enter 换行)")
                                                    .icon(IconName::ArrowUp)
                                                    .on_click(cx.listener(|this, _, window, cx| {
                                                        this.submit_prompt(window, cx);
                                                    }))
                                            }),
                                    ),
                            ),
                    ),
            )
    }

    fn render_timeline_item(
        &self,
        session_id: &str,
        idx: usize,
        item: &TimelineItem,
        cwd: &str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        match item {
            TimelineItem::UserMessage {
                text, image_paths, ..
            } => div()
                .w_full()
                .flex()
                .justify_end()
                .child(
                    div()
                        .min_w_0()
                        .max_w(gpui::rems(42.0))
                        .px_4()
                        .py_2p5()
                        .rounded_2xl()
                        .bg(c(BG_CARD))
                        .border_1()
                        .border_color(c(BORDER_SUBTLE))
                        .flex()
                        .flex_col()
                        .gap_2()
                        .when(!text.is_empty(), |d| {
                            d.child(
                                div()
                                    .min_w_0()
                                    .text_sm()
                                    .text_color(c(TEXT_PRIMARY))
                                    .child(
                                        TextView::html(
                                            SharedString::from(format!(
                                                "user-msg-{session_id}-{idx}"
                                            )),
                                            plain_text_to_html(text),
                                        )
                                        .selectable(true),
                                    ),
                            )
                        })
                        .when(!image_paths.is_empty(), |d| {
                            let env = self.current_project_env();
                            d.child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .gap_2()
                                    .children(image_paths.iter().map(|p| {
                                        img(env.to_host_path(p))
                                            .max_h(px(160.0))
                                            .rounded_md()
                                    })),
                            )
                        }),
                )
                .into_any_element(),

            TimelineItem::Thought { id, text } => {
                let key = format!("{idx}-{id}");
                let expanded = self.expanded_thoughts.contains(&key);
                let toggle_key = key.clone();
                let preview = single_line_preview(
                    text.lines()
                        .find(|line| !line.trim().is_empty())
                        .unwrap_or(""),
                    88,
                );

                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .id(SharedString::from(format!("thought-{key}")))
                            .cursor_pointer()
                            .px_1()
                            .py_0p5()
                            .rounded_md()
                            .hover(|s| s.bg(c(BG_PANEL)))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .text_xs()
                            .text_color(c(TEXT_MUTED))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if !this.expanded_thoughts.remove(&toggle_key) {
                                    this.expanded_thoughts.insert(toggle_key.clone());
                                }
                                cx.notify();
                            }))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .child(icon(IconName::Sparkles, 12.0).text_color(c(TEXT_MUTED)))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .child(format!("已思考 · {preview}")),
                                    ),
                            )
                            .child(
                                icon(
                                    if expanded {
                                        IconName::ChevronDown
                                    } else {
                                        IconName::ChevronRight
                                    },
                                    13.0,
                                )
                                .text_color(c(TEXT_MUTED)),
                            ),
                    )
                    .when(expanded, |d| {
                        d.child(
                            div()
                                .ml_1p5()
                                .pl_3()
                                .py_1()
                                .border_l_2()
                                .border_color(c(BORDER_STRONG))
                                .text_xs()
                                .text_color(c(TEXT_SECONDARY))
                                .child(
                                    TextView::html(
                                        SharedString::from(format!(
                                            "thought-body-{session_id}-{idx}"
                                        )),
                                        plain_text_to_html(text),
                                    )
                                    .selectable(true),
                                ),
                        )
                    })
                    .into_any_element()
            }

            TimelineItem::AssistantMessage { text, .. } => {
                let env = self.current_project_env();
                let inline_images =
                    extract_existing_image_paths(text, cwd, &env, &self.inline_image_exists);
                let weak_app = cx.entity().downgrade();
                let copy_key = format!("msg-{idx}");
                let is_copied = self.copied_key.as_deref() == Some(copy_key.as_str());
                let copy_text = text.clone();
                let copy_key_click = copy_key.clone();
                let shell_blocks = super::terminal::shell_blocks(text);

                // Clean borderless editorial column directly on canvas
                div()
                    .w_full()
                    .px_1()
                    .py_0p5()
                    .flex()
                    .flex_col()
                    .gap_2p5()
                    .child(
                        TextView::markdown(
                            SharedString::from(format!("md-{session_id}-{idx}")),
                            text.clone(),
                        )
                        .selectable(true)
                        .on_link_click(move |href, _ev, _window, cx| {
                            let target = href.to_string();
                            if target.starts_with("http://") || target.starts_with("https://") {
                                cx.open_url(&target);
                                return;
                            }
                            if let Some(app) = weak_app.upgrade() {
                                app.update(cx, |this, cx| {
                                    this.open_preview(target, false, cx);
                                });
                            }
                        }),
                    )
                    .when(!inline_images.is_empty(), |d| {
                        d.child(
                            div()
                                .flex()
                                .flex_wrap()
                                .gap_2()
                                .pt_1()
                                .children(inline_images.into_iter().enumerate().map(|(i, p)| {
                                    let click_p = p.clone();
                                    div()
                                        .id(SharedString::from(format!("inline-img-{idx}-{i}")))
                                        .cursor_pointer()
                                        .rounded_lg()
                                        .border_1()
                                        .border_color(c(BORDER_SUBTLE))
                                        .p_1()
                                        .bg(c(BG_PANEL))
                                        .hover(|s| s.border_color(c(BORDER_STRONG)))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.open_preview(click_p.clone(), false, cx);
                                        }))
                                        .child(
                                            img(env.to_host_path(&p))
                                                .max_h(px(240.0))
                                                .rounded_md(),
                                        )
                                })),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .when(!shell_blocks.is_empty(), |d| {
                                d.child(self.command_to_terminal(idx, shell_blocks, cx))
                            })
                            .child(
                                div()
                                    .id(SharedString::from(format!("copy-btn-{idx}")))
                                    .px_1p5()
                                    .py_0p5()
                                    .rounded_sm()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(c(BG_CARD)))
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .text_size(crate::theme::fs(11.0))
                                    .text_color(if is_copied {
                                        c(ACCENT_GREEN)
                                    } else {
                                        c(TEXT_MUTED)
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.copy_text_with_feedback(
                                            copy_key_click.clone(),
                                            copy_text.clone(),
                                            None,
                                            cx,
                                        );
                                    }))
                                    .child(
                                        icon(
                                            if is_copied {
                                                IconName::Check
                                            } else {
                                                IconName::Copy
                                            },
                                            11.0,
                                        )
                                        .text_color(if is_copied {
                                            c(ACCENT_GREEN)
                                        } else {
                                            c(TEXT_MUTED)
                                        }),
                                    )
                                    .child(if is_copied { "已复制" } else { "复制" }),
                            ),
                    )
                    .into_any_element()
            }

            TimelineItem::ToolCall(tc) => {
                self.render_tool_card(idx, tc, cwd, cx).into_any_element()
            }

            TimelineItem::Permission {
                request,
                resolved_option,
            } => {
                let req_id = request.request_id.clone();
                let header_title = single_line_preview(
                    &format!(
                        "等待审批 · {} {}",
                        request.tool_call.name,
                        request.tool_call.title.as_deref().unwrap_or_default()
                    ),
                    180,
                );
                div()
                    .w_full()
                    .min_w_0()
                    .overflow_hidden()
                    .p_3()
                    .rounded_lg()
                    .bg(c(BG_CARD))
                    .border_1()
                    .border_color(if resolved_option.is_some() {
                        c(BORDER_SUBTLE)
                    } else {
                        c(ACCENT_AMBER)
                    })
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(c(ACCENT_AMBER))
                                    .child(header_title),
                            )
                            .when_some(resolved_option.clone(), |d, chosen| {
                                d.child(
                                    div()
                                        .flex_shrink_0()
                                        .text_xs()
                                        .text_color(c(ACCENT_GREEN))
                                        .child(format!("已处理: {chosen}")),
                                )
                            }),
                    )
                    .when_some(request.tool_call.raw_input.as_ref(), |d, inp| {
                        let summary = serde_json::to_string_pretty(inp).unwrap_or_default();
                        d.child(
                            div()
                                .id(SharedString::from(format!("perm-input-{idx}")))
                                .w_full()
                                .min_w_0()
                                .max_h(px(260.0))
                                .overflow_y_scroll()
                                .p_2()
                                .rounded_md()
                                .bg(c(BG_CANVAS))
                                .border_1()
                                .border_color(c(BORDER_SUBTLE))
                                .text_xs()
                                .text_color(c(TEXT_SECONDARY))
                                .child(
                                    TextView::html(
                                        SharedString::from(format!(
                                            "perm-input-body-{session_id}-{idx}"
                                        )),
                                        plain_text_to_html(&summary),
                                    )
                                    .selectable(true),
                                ),
                        )
                    })
                    .when(resolved_option.is_none(), |d| {
                        d.child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .flex_wrap()
                                .children(request.options.iter().map(|opt| {
                                    let opt_id = opt.option_id.clone();
                                    let req_id_btn = req_id.clone();
                                    let is_deny = opt
                                        .kind
                                        .as_deref()
                                        .is_some_and(|k| k.contains("reject"))
                                        || opt.option_id.contains("deny");
                                    let button = action_button(SharedString::from(format!(
                                        "perm-{idx}-{}", opt.option_id
                                    )));
                                    let button = if is_deny {
                                        button.danger()
                                    } else {
                                        button.success()
                                    };
                                    button
                                        .max_w_full()
                                        .label(opt.name.clone())
                                        .tooltip(opt.name.clone())
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.respond_permission(
                                                req_id_btn.clone(),
                                                opt_id.clone(),
                                                cx,
                                            );
                                        }))
                                })),
                        )
                    })
                    .into_any_element()
            }

            TimelineItem::SystemNotice { level, message } => {
                let border = match level {
                    NoticeLevel::Info => c(ACCENT_BLUE),
                    NoticeLevel::Warning => c(ACCENT_AMBER),
                    NoticeLevel::Error => c(ACCENT_RED),
                };
                div()
                    .px_3()
                    .py_2()
                    .rounded_md()
                    .bg(c(BG_CARD))
                    .border_1()
                    .border_color(border)
                    .text_xs()
                    .text_color(c(TEXT_PRIMARY))
                    .child(message.clone())
                    .into_any_element()
            }
        }
    }

    /// Groups consecutive thought/tool activity items and auto-collapses any completed
    /// multi-step activity prefix (`>= 2` items, including alternating thought + tool calls)
    /// into a single expandable summary row, while keeping any currently running step visible.
    fn render_timeline_blocks(
        &self,
        session_id: &str,
        timeline: &[TimelineItem],
        cwd: &str,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut out = Vec::new();
        let mut i = 0;
        while i < timeline.len() {
            if matches!(
                timeline[i],
                TimelineItem::Thought { .. } | TimelineItem::ToolCall(_)
            ) {
                let block_start = i;
                while i < timeline.len()
                    && matches!(
                        timeline[i],
                        TimelineItem::Thought { .. } | TimelineItem::ToolCall(_)
                    )
                {
                    i += 1;
                }
                let block = &timeline[block_start..i];
                let collapsed_len = collapsible_activity_prefix_len(block);
                let mut rows: Vec<AnyElement> = Vec::new();
                if collapsed_len >= 2 {
                    rows.push(
                        self.render_activity_group(
                            session_id,
                            block_start,
                            &block[..collapsed_len],
                            cwd,
                            cx,
                        )
                        .into_any_element(),
                    );
                }
                let tail_start = if collapsed_len >= 2 {
                    block_start + collapsed_len
                } else {
                    block_start
                };
                for (offset, item) in timeline[tail_start..i].iter().enumerate() {
                    rows.push(
                        self.render_timeline_item(session_id, tail_start + offset, item, cwd, cx)
                            .into_any_element(),
                    );
                }
                out.push(
                    div()
                        .w_full()
                        .flex()
                        .flex_col()
                        .gap_0p5()
                        .children(rows)
                        .into_any_element(),
                );
            } else {
                out.push(
                    self.render_timeline_item(session_id, i, &timeline[i], cwd, cx)
                        .into_any_element(),
                );
                i += 1;
            }
        }
        out
    }

    fn render_activity_group(
        &self,
        session_id: &str,
        start_idx: usize,
        items: &[TimelineItem],
        cwd: &str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let group_key = format!("activity-grp-{session_id}-{start_idx}");
        let expanded = self.expanded_tool_groups.contains(&group_key);
        let toggle_key = group_key.clone();
        let (heading, summary, has_failure) = summarize_activity_group(items);

        div()
            .w_full()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .id(SharedString::from(group_key))
                    .h(gpui::rems(1.75))
                    .overflow_hidden()
                    .px_1p5()
                    .rounded_md()
                    .cursor_pointer()
                    .hover(|s| s.bg(c(BG_PANEL)))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.expanded_tool_groups.remove(&toggle_key) {
                            this.expanded_tool_groups.insert(toggle_key.clone());
                        }
                        cx.notify();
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
                                    .w(px(6.0))
                                    .h(px(6.0))
                                    .rounded_full()
                                    .bg(c(if has_failure {
                                        ACCENT_AMBER
                                    } else {
                                        ACCENT_GREEN
                                    })),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(c(TEXT_SECONDARY))
                                    .child(heading),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_xs()
                                    .text_color(c(TEXT_MUTED))
                                    .child(summary),
                            ),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap_1()
                            .text_size(crate::theme::fs(11.0))
                            .text_color(c(TEXT_MUTED))
                            .child(if expanded { "收起" } else { "展开" })
                            .child(
                                icon(
                                    if expanded {
                                        IconName::ChevronDown
                                    } else {
                                        IconName::ChevronRight
                                    },
                                    12.0,
                                )
                                .text_color(c(TEXT_MUTED)),
                            ),
                    ),
            )
            .when(expanded, |d| {
                d.child(
                    div()
                        .ml_2()
                        .pl_2p5()
                        .border_l_1()
                        .border_color(c(BORDER_SUBTLE))
                        .flex()
                        .flex_col()
                        .gap_0p5()
                        .children(items.iter().enumerate().map(|(offset, item)| {
                            self.render_timeline_item(session_id, start_idx + offset, item, cwd, cx)
                                .into_any_element()
                        })),
                )
            })
    }

    fn render_tool_card(
        &self,
        idx: usize,
        tc: &ToolCallState,
        cwd: &str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let key = format!("{idx}-{}", tc.tool_call_id);
        let expanded = self.expanded_tools.contains(&key);
        let toggle_key = key.clone();
        let copy_out_key = format!("tool-out-{key}");
        let out_copied = self.copied_key.as_deref() == Some(copy_out_key.as_str());
        let diff_stats = tc.diff_preview.as_deref().map(count_diff_changes);
        let out_lines = tc
            .raw_output
            .as_deref()
            .map(|s| s.lines().count())
            .unwrap_or(0);
        let is_failed = matches!(tc.status.as_str(), "failed" | "error");
        let is_running = !is_failed && tc.status != "completed";
        let dot_color = if is_failed {
            c(ACCENT_RED)
        } else if is_running {
            c(ACCENT_BLUE)
        } else {
            c(ACCENT_GREEN)
        };
        let action_label = human_tool_action(&tc.name);
        let primary_loc = tc.locations.first().map(|loc| {
            let display = compact_path_label(&loc.path, cwd);
            let label = match loc.line {
                Some(ln) => format!("{display}:{ln}"),
                None => display,
            };
            (loc.path.clone(), label)
        });
        let raw_title = tc
            .title
            .as_deref()
            .filter(|t| !t.trim().is_empty())
            .unwrap_or(&tc.name);
        let header_title = single_line_preview(raw_title, 160);

        div()
            .w_full()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .id(SharedString::from(format!("tool-hdr-{key}")))
                    .h(gpui::rems(1.75))
                    .overflow_hidden()
                    .px_1p5()
                    .rounded_md()
                    .cursor_pointer()
                    .hover(|s| s.bg(c(BG_PANEL)))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.expanded_tools.remove(&toggle_key) {
                            this.expanded_tools.insert(toggle_key.clone());
                        }
                        cx.notify();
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
                                    .w(px(6.0))
                                    .h(px(6.0))
                                    .rounded_full()
                                    .bg(dot_color),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(c(TEXT_SECONDARY))
                                    .child(action_label.to_string()),
                            )
                            .child(match primary_loc {
                                Some((loc_path, loc_label)) => div()
                                    .id(SharedString::from(format!("tool-inline-loc-{key}")))
                                    .min_w_0()
                                    .truncate()
                                    .px_1p5()
                                    .py_0p5()
                                    .rounded_sm()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(c(BG_CARD)).text_color(c(TEXT_PRIMARY)))
                                    .tooltip(tip("点击在右侧预览文件"))
                                    .text_xs()
                                    .text_color(c(TEXT_MUTED))
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation();
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.open_preview(loc_path.clone(), false, cx);
                                    }))
                                    .child(loc_label)
                                    .into_any_element(),
                                None => div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_xs()
                                    .text_color(c(TEXT_MUTED))
                                    .child(header_title)
                                    .into_any_element(),
                            }),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .when(is_failed, |d| {
                                d.child(
                                    div()
                                        .text_size(crate::theme::fs(11.0))
                                        .text_color(c(ACCENT_RED))
                                        .child("失败"),
                                )
                            })
                            .when(is_running, |d| {
                                d.child(
                                    div()
                                        .text_size(crate::theme::fs(11.0))
                                        .text_color(c(ACCENT_BLUE))
                                        .child("执行中"),
                                )
                            })
                            .when_some(
                                (!is_failed && !is_running).then_some(diff_stats).flatten(),
                                |d, (added, removed)| {
                                    d.child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .text_size(crate::theme::fs(11.0))
                                            .when(added > 0, |s| {
                                                s.child(
                                                    div()
                                                        .text_color(c(ACCENT_GREEN))
                                                        .child(format!("+{added}")),
                                                )
                                            })
                                            .when(removed > 0, |s| {
                                                s.child(
                                                    div()
                                                        .text_color(c(ACCENT_RED))
                                                        .child(format!("-{removed}")),
                                                )
                                            }),
                                    )
                                },
                            )
                            .when(
                                !is_failed && !is_running && diff_stats.is_none() && out_lines > 0,
                                |d| {
                                    d.child(
                                        div()
                                            .text_size(crate::theme::fs(11.0))
                                            .text_color(c(TEXT_MUTED))
                                            .child(format!("{out_lines} 行")),
                                    )
                                },
                            )
                            .child(
                                icon(
                                    if expanded {
                                        IconName::ChevronDown
                                    } else {
                                        IconName::ChevronRight
                                    },
                                    12.0,
                                )
                                .text_color(c(TEXT_MUTED)),
                            ),
                    ),
            )
            .when(expanded, |d| {
                let extra_locs = tc.locations.len() > 1;
                d.child(
                    div()
                        .ml_2()
                        .pl_2p5()
                        .py_1()
                        .border_l_1()
                        .border_color(c(BORDER_STRONG))
                        .flex()
                        .flex_col()
                        .gap_1p5()
                        .when_some(tc.diff_preview.as_ref(), |inner, diff| {
                            inner.child(render_diff_block_limited(diff, 200))
                        })
                        .when(extra_locs, |inner| {
                            inner.child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .gap_1()
                                    .children(tc.locations.iter().enumerate().map(|(li, loc)| {
                                        let path_click = loc.path.clone();
                                        let display = compact_path_label(&loc.path, cwd);
                                        let label = match loc.line {
                                            Some(ln) => format!("{display}:{ln}"),
                                            None => display,
                                        };
                                        div()
                                            .id(SharedString::from(format!("loc-{key}-{li}")))
                                            .px_1p5()
                                            .py_0p5()
                                            .rounded_sm()
                                            .bg(c(BG_CARD))
                                            .border_1()
                                            .border_color(c(BORDER_SUBTLE))
                                            .cursor_pointer()
                                            .hover(|s| {
                                                s.bg(c(BG_HOVER)).text_color(c(TEXT_PRIMARY))
                                            })
                                            .text_size(crate::theme::fs(11.0))
                                            .text_color(c(TEXT_SECONDARY))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.open_preview(path_click.clone(), false, cx);
                                            }))
                                            .child(label)
                                    })),
                            )
                        })
                        .when_some(tc.raw_output.as_ref(), |inner, out| {
                            let clipped: String = out.chars().take(8000).collect();
                            let full_out = out.clone();
                            let copy_key_btn = copy_out_key.clone();
                            inner.child(
                                div()
                                    .rounded_md()
                                    .bg(c(BG_PANEL))
                                    .border_1()
                                    .border_color(c(BORDER_SUBTLE))
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .px_2p5()
                                            .py_1()
                                            .border_b_1()
                                            .border_color(c(BORDER_SUBTLE))
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .child(
                                                div()
                                                    .text_size(crate::theme::fs(10.0))
                                                    .text_color(c(TEXT_MUTED))
                                                    .child(format!(
                                                        "{} · {} 行",
                                                        tc.name, out_lines
                                                    )),
                                            )
                                            .child(
                                                div()
                                                    .id(SharedString::from(format!(
                                                        "copy-tool-{key}"
                                                    )))
                                                    .px_1p5()
                                                    .py_0p5()
                                                    .rounded_sm()
                                                    .cursor_pointer()
                                                    .hover(|s| s.bg(c(BG_CARD)))
                                                    .flex()
                                                    .items_center()
                                                    .gap_1()
                                                    .text_size(crate::theme::fs(10.0))
                                                    .text_color(if out_copied {
                                                        c(ACCENT_GREEN)
                                                    } else {
                                                        c(TEXT_MUTED)
                                                    })
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.copy_text_with_feedback(
                                                            copy_key_btn.clone(),
                                                            full_out.clone(),
                                                            None,
                                                            cx,
                                                        );
                                                    }))
                                                    .child(
                                                        icon(
                                                            if out_copied {
                                                                IconName::Check
                                                            } else {
                                                                IconName::Copy
                                                            },
                                                            10.0,
                                                        )
                                                        .text_color(if out_copied {
                                                            c(ACCENT_GREEN)
                                                        } else {
                                                            c(TEXT_MUTED)
                                                        }),
                                                    )
                                                    .child(if out_copied {
                                                        "已复制"
                                                    } else {
                                                        "复制输出"
                                                    }),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .id(SharedString::from(format!(
                                                "tool-out-scroll-{key}"
                                            )))
                                            .max_h(px(280.0))
                                            .overflow_y_scroll()
                                            .p_2()
                                            .text_xs()
                                            .text_color(c(TEXT_SECONDARY))
                                            .child(
                                                TextView::html(
                                                    SharedString::from(format!("tool-out-{key}")),
                                                    plain_text_to_html(&clipped),
                                                )
                                                .selectable(true),
                                            ),
                                    ),
                            )
                        })
                        .when(tc.raw_output.is_none() && tc.diff_preview.is_none(), |inner| {
                            inner.child(
                                div()
                                    .text_size(crate::theme::fs(11.0))
                                    .text_color(c(TEXT_MUTED))
                                    .child(format!("{} · 状态: {}", tc.name, tc.status)),
                            )
                        }),
                )
            })
    }
}

pub fn render_diff_block(diff: &str) -> impl IntoElement {
    render_diff_block_limited(diff, 120)
}

fn render_diff_block_limited(diff: &str, max_lines: usize) -> impl IntoElement {
    div()
        .p_2()
        .rounded_md()
        .bg(c(BG_CANVAS))
        .border_1()
        .border_color(c(BORDER_SUBTLE))
        .flex()
        .flex_col()
        .gap_0p5()
        .children(diff.lines().take(max_lines).map(|line| {
            let (bg, fg) = if line.starts_with('+') && !line.starts_with("+++") {
                (c(ACCENT_GREEN_BG), c(ACCENT_GREEN))
            } else if line.starts_with('-') && !line.starts_with("---") {
                (c(ACCENT_RED_BG), c(ACCENT_RED))
            } else if line.starts_with("@@") {
                (c(BG_CANVAS), c(ACCENT_BLUE))
            } else {
                (c(BG_CANVAS), c(TEXT_SECONDARY))
            };
            div()
                .px_1p5()
                .bg(bg)
                .text_xs()
                .text_color(fg)
                .child(line.to_string())
        }))
}

fn count_diff_changes(diff: &str) -> (usize, usize) {
    let mut added = 0;
    let mut removed = 0;
    for line in diff.lines() {
        if line.starts_with('+') && !line.starts_with("+++") {
            added += 1;
        } else if line.starts_with('-') && !line.starts_with("---") {
            removed += 1;
        }
    }
    (added, removed)
}

fn looks_like_has_image_ext(markdown: &str) -> bool {
    let bytes = markdown.as_bytes();
    bytes.iter().enumerate().any(|(i, &b)| {
        if b != b'.' {
            return false;
        }
        let rest = &bytes[i..];
        let matches_ext = |ext: &[u8]| {
            rest.len() >= ext.len() && rest[..ext.len()].eq_ignore_ascii_case(ext)
        };
        matches_ext(b".png")
            || matches_ext(b".jpg")
            || matches_ext(b".jpeg")
            || matches_ext(b".webp")
            || matches_ext(b".gif")
            || matches_ext(b".bmp")
            || matches_ext(b".svg")
    })
}

fn extract_existing_image_paths(
    markdown: &str,
    cwd: &str,
    env: &aio_platform::ExecutionEnv,
    exists_cache: &std::cell::RefCell<std::collections::HashMap<String, bool>>,
) -> Vec<String> {
    if !looks_like_has_image_ext(markdown) {
        return Vec::new();
    }
    let mut found = Vec::new();
    for token in markdown.split_whitespace() {
        let cleaned = token.trim_matches(|ch: char| {
            matches!(ch, '(' | ')' | '[' | ']' | '"' | '\'' | '`' | ',' | ';' | '<' | '>')
        });
        let candidate = cleaned.strip_prefix("file://").unwrap_or(cleaned);
        if !is_image_path(candidate) {
            continue;
        }
        let full = if candidate.starts_with('/') || aio_platform::env::is_windows_host_path(candidate)
        {
            candidate.to_string()
        } else {
            format!("{}/{}", cwd.trim_end_matches('/'), candidate)
        };
        let host_path = env.to_host_path(&full);
        let cache_key = host_path.to_string_lossy().into_owned();
        let exists = {
            let mut cache = exists_cache.borrow_mut();
            if let Some(&cached) = cache.get(&cache_key) {
                cached
            } else {
                if cache.len() >= 512 {
                    cache.clear();
                }
                let ok = host_path.exists();
                cache.insert(cache_key, ok);
                ok
            }
        };
        if exists && !found.contains(&full) {
            found.push(full);
        }
    }
    found
}

fn shorten_path(path: &str) -> String {
    if let Ok(home) = std::env::var("HOME")
        && let Some(rest) = path.strip_prefix(&home)
    {
        return format!("~{rest}");
    }
    path.to_string()
}

fn compact_path_label(path: &str, cwd: &str) -> String {
    let base = cwd.trim_end_matches('/');
    if !base.is_empty()
        && let Some(rel) = path.strip_prefix(base)
        && let Some(trimmed) = rel.strip_prefix('/')
        && !trimmed.is_empty()
    {
        return trimmed.to_string();
    }
    shorten_path(path)
}

fn human_tool_action(name: &str) -> &str {
    match name {
        "read_file" | "view_file" | "read" | "Read" => "读取",
        "edit_file" | "replace_file_content" | "multi_replace_file_content" | "edit" | "Edit" => {
            "编辑"
        }
        "write_file" | "write_to_file" | "write" | "Write" => "写入",
        "run_command" | "bash" | "shell" | "execute" | "Bash" => "命令",
        "grep_search" | "find_by_name" | "list_dir" | "glob" | "grep" | "search_web" => "搜索",
        other => other,
    }
}

fn collapsible_activity_prefix_len(items: &[TimelineItem]) -> usize {
    items
        .iter()
        .position(|item| {
            matches!(
                item,
                TimelineItem::ToolCall(tc)
                    if !matches!(tc.status.as_str(), "completed" | "failed" | "error")
            )
        })
        .unwrap_or(items.len())
}

fn summarize_activity_group(items: &[TimelineItem]) -> (String, String, bool) {
    let mut thoughts = 0usize;
    let mut read = 0usize;
    let mut edit = 0usize;
    let mut cmd = 0usize;
    let mut search = 0usize;
    let mut other = 0usize;
    let mut failed = 0usize;
    for item in items {
        match item {
            TimelineItem::Thought { .. } => thoughts += 1,
            TimelineItem::ToolCall(tc) => {
                if matches!(tc.status.as_str(), "failed" | "error") {
                    failed += 1;
                }
                match human_tool_action(&tc.name) {
                    "读取" => read += 1,
                    "编辑" | "写入" => edit += 1,
                    "命令" => cmd += 1,
                    "搜索" => search += 1,
                    _ => other += 1,
                }
            }
            _ => {}
        }
    }
    let tool_count = read + edit + cmd + search + other;
    let heading = if tool_count > 0 {
        format!("执行过程 · {tool_count} 步")
    } else {
        format!("思考过程 · {thoughts} 段")
    };
    let mut parts = Vec::new();
    if thoughts > 0 && tool_count > 0 {
        parts.push(format!("思考 {thoughts}"));
    }
    if read > 0 {
        parts.push(format!("读取 {read}"));
    }
    if edit > 0 {
        parts.push(format!("修改 {edit}"));
    }
    if cmd > 0 {
        parts.push(format!("命令 {cmd}"));
    }
    if search > 0 {
        parts.push(format!("搜索 {search}"));
    }
    if other > 0 {
        parts.push(format!("其他 {other}"));
    }
    if failed > 0 {
        parts.push(format!("失败 {failed}"));
    }
    (heading, parts.join(" · "), failed > 0)
}

fn localized_options(available: &[SelectOption], labels: Vec<SelectOption>) -> Vec<SelectOption> {
    if available.is_empty() {
        return labels;
    }
    available
        .iter()
        .map(|option| {
            labels
                .iter()
                .find(|label| label.value == option.value)
                .unwrap_or(option)
                .clone()
        })
        .collect()
}

fn option_label(options: &[SelectOption], value: &str, native: &str) -> String {
    options
        .iter()
        .find(|o| o.value == value)
        .map(|o| o.name.clone())
        .unwrap_or_else(|| if value.is_empty() { native } else { value }.to_owned())
}

fn popover_shadow() -> Vec<BoxShadow> {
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
fn single_line_preview(raw: &str, max_chars: usize) -> String {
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
fn plain_text_to_html(text: &str) -> String {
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
    use super::{
        collapsible_activity_prefix_len, plain_text_to_html, single_line_preview,
        summarize_activity_group,
    };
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
}
