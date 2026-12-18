use std::path::PathBuf;

use aio_agent_agy::ToolCallState;
use aio_workbench::{NoticeLevel, SessionStatus, SessionViewSnapshot, TimelineItem, is_image_path};
use gpui::{
    BoxShadow, Context, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, hsla, img, point, prelude::FluentBuilder as _, px,
};
use gpui_component::input::Textarea;
use gpui_component::text::TextView;

use crate::app_view::{AioApp, InspectorTab};
use crate::theme::{
    ACCENT_AMBER, ACCENT_AMBER_BG, ACCENT_BLUE, ACCENT_BLUE_BG, ACCENT_GREEN, ACCENT_GREEN_BG,
    ACCENT_RED, ACCENT_RED_BG, BG_CANVAS, BG_CARD, BG_HOVER, BG_PANEL, BORDER_STRONG,
    BORDER_SUBTLE, IconName, SUBBAR_HEIGHT, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, c, icon,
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
                        .text_size(px(10.0))
                        .text_color(c(TEXT_SECONDARY))
                        .child(keys),
                )
                .child(
                    div()
                        .text_size(px(11.0))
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
                            div()
                                .id("empty-new-session")
                                .h(px(34.0))
                                .px_4()
                                .rounded_md()
                                .bg(c(ACCENT_BLUE_BG))
                                .border_1()
                                .border_color(c(ACCENT_BLUE))
                                .hover(|s| s.bg(c(ACCENT_BLUE)))
                                .cursor_pointer()
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .text_xs()
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(c(TEXT_PRIMARY))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.open_new_session_modal_for_current(window, cx);
                                }))
                                .child(icon(IconName::Plus, 14.0).text_color(c(TEXT_PRIMARY)))
                                .child("新建会话"),
                        )
                        .child(
                            div()
                                .id("empty-import-history")
                                .h(px(34.0))
                                .px_4()
                                .rounded_md()
                                .bg(c(BG_PANEL))
                                .border_1()
                                .border_color(c(BORDER_SUBTLE))
                                .hover(|s| s.bg(c(BG_CARD)).border_color(c(BORDER_STRONG)))
                                .cursor_pointer()
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .text_xs()
                                .text_color(c(TEXT_SECONDARY))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.open_import_native_modal(pid.clone(), cx);
                                }))
                                .child(
                                    icon(IconName::Download, 13.0).text_color(c(TEXT_SECONDARY)),
                                )
                                .child("导入历史对话"),
                        )
                    })
                    .when(proj_id.is_none(), |d| {
                        d.child(
                            div()
                                .id("empty-add-project")
                                .h(px(34.0))
                                .px_4()
                                .rounded_md()
                                .bg(c(ACCENT_BLUE_BG))
                                .border_1()
                                .border_color(c(ACCENT_BLUE))
                                .hover(|s| s.bg(c(ACCENT_BLUE)))
                                .cursor_pointer()
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .text_xs()
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(c(TEXT_PRIMARY))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.open_add_project_modal(window, cx);
                                }))
                                .child(
                                    icon(IconName::FolderPlus, 14.0).text_color(c(TEXT_PRIMARY)),
                                )
                                .child("添加项目"),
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
                    .child(kbd("Ctrl Enter", "发送消息")),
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

        let mode_raw = snap
            .config
            .mode
            .clone()
            .or_else(|| snap.record.mode_id.clone())
            .unwrap_or_else(|| "default".to_string());
        let mode_label = display_mode_zh(&mode_raw);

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
            .or(model_raw)
            .unwrap_or_else(|| "默认模型".to_string());

        let thought_raw = snap
            .config
            .thought_level
            .clone()
            .or_else(|| snap.record.thought_level.clone())
            .unwrap_or_else(|| "high".to_string());
        let thought_label = display_thought_zh(&thought_raw);
        let has_draft = !self.composer.read(cx).value().trim().is_empty();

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
                                    .text_size(px(10.0))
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
                                    .min_w_0()
                                    .truncate()
                                    .px_1p5()
                                    .py_0p5()
                                    .rounded_sm()
                                    .bg(c(BG_CARD))
                                    .text_size(px(11.0))
                                    .text_color(c(TEXT_MUTED))
                                    .child(short_cwd),
                            ),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .when(needs_reconnect, |d| {
                                d.child(
                                    div()
                                        .id("reconnect-session-btn")
                                        .px_2()
                                        .py_0p5()
                                        .rounded_sm()
                                        .bg(c(ACCENT_AMBER_BG))
                                        .border_1()
                                        .border_color(c(ACCENT_AMBER))
                                        .cursor_pointer()
                                        .text_xs()
                                        .text_color(c(ACCENT_AMBER))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.connect_session(sid_reconnect.clone(), cx);
                                        }))
                                        .child("连接 / 原会话续接"),
                                )
                            })
                            .child(
                                div()
                                    .id("subbar-diff-btn")
                                    .px_2()
                                    .py_0p5()
                                    .rounded_sm()
                                    .bg(c(BG_CARD))
                                    .border_1()
                                    .border_color(c(BORDER_SUBTLE))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(c(BG_HOVER)).text_color(c(TEXT_PRIMARY)))
                                    .text_xs()
                                    .text_color(c(TEXT_SECONDARY))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.open_inspector_tab(InspectorTab::Changes, cx);
                                    }))
                                    .child("变更 Diff"),
                            ),
                    ),
            )
            .child(
                // Scrollable rich conversation canvas (deep pure carbon #0E0F12)
                div()
                    .flex_1()
                    .id("timeline-scroll")
                    .overflow_y_scroll()
                    .px_5()
                    .py_4()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .children(snap.timeline.iter().enumerate().map(|(idx, item)| {
                        self.render_timeline_item(idx, item, &snap.record.cwd, cx)
                            .into_any_element()
                    })),
            )
            .child(
                // Floating Codex-style rounded composer card on pure carbon canvas
                div()
                    .w_full()
                    .px_5()
                    .pt_2()
                    .pb_4()
                    .flex()
                    .justify_center()
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .max_w(px(860.0))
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
                            .child(
                                // Borderless multi-line input area
                                div()
                                    .w_full()
                                    .min_h(px(44.0))
                                    .child(Textarea::new(&self.composer).appearance(false)),
                            )
                            .child(
                                // Compact integrated composer toolbar
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_2()
                                    .child(
                                        // Left: quick '+' command trigger + approval mode switcher
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_1p5()
                                            .child(
                                                div()
                                                    .id("composer-slash-btn")
                                                    .w(px(26.0))
                                                    .h(px(26.0))
                                                    .rounded_md()
                                                    .cursor_pointer()
                                                    .hover(|s| s.bg(c(BG_HOVER)))
                                                    .tooltip(tip("插入斜杠命令 /"))
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .on_click(cx.listener(|this, _, window, cx| {
                                                        this.composer.update(cx, |st, cx| {
                                                            let cur = st.value().to_string();
                                                            if cur.trim().is_empty() {
                                                                st.set_value("/", window, cx);
                                                            }
                                                        });
                                                        cx.notify();
                                                    }))
                                                    .child(
                                                        icon(IconName::Plus, 14.0)
                                                            .text_color(c(TEXT_SECONDARY)),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .id("composer-cycle-mode")
                                                    .h(px(26.0))
                                                    .px_2()
                                                    .rounded_md()
                                                    .cursor_pointer()
                                                    .hover(|s| {
                                                        s.bg(c(BG_HOVER))
                                                            .text_color(c(TEXT_PRIMARY))
                                                    })
                                                    .tooltip(tip("切换执行权限模式"))
                                                    .flex()
                                                    .items_center()
                                                    .gap_1()
                                                    .text_xs()
                                                    .text_color(c(TEXT_SECONDARY))
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.cycle_config("mode", cx);
                                                    }))
                                                    .child(mode_label),
                                            ),
                                    )
                                    .child(
                                        // Right: model + reasoning effort + circular Send/Stop action
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_2()
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap_1()
                                                    .child(
                                                        div()
                                                            .id("composer-cycle-model")
                                                            .h(px(26.0))
                                                            .max_w(px(180.0))
                                                            .px_2()
                                                            .rounded_md()
                                                            .cursor_pointer()
                                                            .hover(|s| s.bg(c(BG_HOVER)))
                                                            .tooltip(tip("切换模型"))
                                                            .flex()
                                                            .items_center()
                                                            .text_xs()
                                                            .text_color(c(TEXT_PRIMARY))
                                                            .on_click(cx.listener(
                                                                |this, _, _, cx| {
                                                                    this.cycle_config("model", cx);
                                                                },
                                                            ))
                                                            .child(
                                                                div().truncate().child(model_label),
                                                            ),
                                                    )
                                                    .child(
                                                        div()
                                                            .id("composer-cycle-thought")
                                                            .h(px(26.0))
                                                            .px_1p5()
                                                            .rounded_md()
                                                            .cursor_pointer()
                                                            .hover(|s| {
                                                                s.bg(c(BG_HOVER))
                                                                    .text_color(c(TEXT_PRIMARY))
                                                            })
                                                            .tooltip(tip("切换思考深度"))
                                                            .flex()
                                                            .items_center()
                                                            .text_xs()
                                                            .text_color(c(TEXT_MUTED))
                                                            .on_click(cx.listener(
                                                                |this, _, _, cx| {
                                                                    this.cycle_config(
                                                                        "thought_level",
                                                                        cx,
                                                                    );
                                                                },
                                                            ))
                                                            .child(thought_label),
                                                    ),
                                            )
                                            .child(if is_running {
                                                div()
                                                    .id("cancel-turn-btn")
                                                    .w(px(30.0))
                                                    .h(px(30.0))
                                                    .rounded_full()
                                                    .bg(c(ACCENT_RED_BG))
                                                    .border_1()
                                                    .border_color(c(ACCENT_RED))
                                                    .cursor_pointer()
                                                    .hover(|s| s.opacity(0.9))
                                                    .tooltip(tip("中断当前生成"))
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.cancel_current_turn(cx);
                                                    }))
                                                    .child(
                                                        icon(IconName::Square, 11.0)
                                                            .text_color(c(ACCENT_RED)),
                                                    )
                                            } else {
                                                div()
                                                    .id("send-prompt-btn")
                                                    .w(px(30.0))
                                                    .h(px(30.0))
                                                    .rounded_full()
                                                    .bg(if has_draft {
                                                        c(TEXT_PRIMARY)
                                                    } else {
                                                        c(BG_CARD)
                                                    })
                                                    .border_1()
                                                    .border_color(if has_draft {
                                                        c(TEXT_PRIMARY)
                                                    } else {
                                                        c(BORDER_SUBTLE)
                                                    })
                                                    .cursor_pointer()
                                                    .hover(|s| s.opacity(0.9))
                                                    .tooltip(tip("发送消息 (Ctrl+Enter)"))
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .on_click(cx.listener(
                                                        |this, _, window, cx| {
                                                            this.submit_prompt(window, cx);
                                                        },
                                                    ))
                                                    .child(icon(IconName::ArrowUp, 14.0).text_color(
                                                        if has_draft {
                                                            c(BG_CANVAS)
                                                        } else {
                                                            c(TEXT_MUTED)
                                                        },
                                                    ))
                                            }),
                                    ),
                            ),
                    ),
            )
    }

    fn render_timeline_item(
        &self,
        idx: usize,
        item: &TimelineItem,
        cwd: &str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        match item {
            TimelineItem::UserMessage {
                text, image_paths, ..
            } => div()
                .px_3p5()
                .py_2p5()
                .rounded_lg()
                .bg(c(BG_CARD))
                .border_1()
                .border_color(c(BORDER_STRONG))
                .flex()
                .flex_col()
                .gap_1p5()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .child(
                            div()
                                .text_xs()
                                .font_weight(gpui::FontWeight::BOLD)
                                .text_color(c(ACCENT_BLUE))
                                .child("❯"),
                        )
                        .child(
                            div()
                                .text_xs()
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(c(TEXT_PRIMARY))
                                .child(text.clone()),
                        ),
                )
                .when(!image_paths.is_empty(), |d| {
                    d.child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_2()
                            .children(image_paths.iter().map(|p| {
                                img(PathBuf::from(p))
                                    .max_h(px(160.0))
                                    .rounded_md()
                            })),
                    )
                })
                .into_any_element(),

            TimelineItem::Thought { id, text } => {
                let key = format!("{idx}-{id}");
                let expanded = self.expanded_thoughts.contains(&key);
                let toggle_key = key.clone();
                let preview: String = text.lines().next().unwrap_or("").chars().take(88).collect();

                div()
                    .px_3()
                    .py_1p5()
                    .rounded_md()
                    .bg(c(BG_PANEL))
                    .border_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .child(
                        div()
                            .id(SharedString::from(format!("thought-{key}")))
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .justify_between()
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
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .child(icon(IconName::Sparkles, 12.0).text_color(c(TEXT_MUTED)))
                                    .child(format!("思考 · {preview}")),
                            )
                            .child(icon(
                                if expanded {
                                    IconName::ChevronDown
                                } else {
                                    IconName::ChevronRight
                                },
                                13.0,
                            ).text_color(c(TEXT_MUTED))),
                    )
                    .when(expanded, |d| {
                        d.child(
                            div()
                                .text_xs()
                                .text_color(c(TEXT_SECONDARY))
                                .child(text.clone()),
                        )
                    })
                    .into_any_element()
            }

            TimelineItem::AssistantMessage { text, .. } => {
                let inline_images = extract_existing_image_paths(text, cwd);
                let weak_app = cx.entity().downgrade();

                div()
                    .px_3p5()
                    .py_3()
                    .rounded_lg()
                    .bg(c(BG_PANEL))
                    .border_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        TextView::markdown(
                            SharedString::from(format!("md-{idx}")),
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
                                        .rounded_md()
                                        .border_1()
                                        .border_color(c(BORDER_STRONG))
                                        .p_1()
                                        .bg(c(BG_CARD))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.open_preview(click_p.clone(), false, cx);
                                        }))
                                        .child(
                                            img(PathBuf::from(p))
                                                .max_h(px(220.0))
                                                .rounded_sm(),
                                        )
                                })),
                        )
                    })
                    .into_any_element()
            }

            TimelineItem::ToolCall(tc) => self.render_tool_card(idx, tc, cx).into_any_element(),

            TimelineItem::Permission {
                request,
                resolved_option,
            } => {
                let req_id = request.request_id.clone();
                div()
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
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(c(ACCENT_AMBER))
                                    .child(format!(
                                        "等待审批 · {} {}",
                                        request.tool_call.name,
                                        request.tool_call.title.clone().unwrap_or_default()
                                    )),
                            )
                            .when_some(resolved_option.clone(), |d, chosen| {
                                d.child(
                                    div()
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
                                .p_2()
                                .rounded_md()
                                .bg(c(BG_CANVAS))
                                .border_1()
                                .border_color(c(BORDER_SUBTLE))
                                .text_xs()
                                .text_color(c(TEXT_SECONDARY))
                                .child(summary),
                        )
                    })
                    .when(resolved_option.is_none(), |d| {
                        d.child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .children(request.options.iter().map(|opt| {
                                    let opt_id = opt.option_id.clone();
                                    let req_id_btn = req_id.clone();
                                    let is_deny = opt
                                        .kind
                                        .as_deref()
                                        .is_some_and(|k| k.contains("reject"))
                                        || opt.option_id.contains("deny");
                                    div()
                                        .id(SharedString::from(format!(
                                            "perm-{idx}-{}",
                                            opt.option_id
                                        )))
                                        .px_3()
                                        .py_1()
                                        .rounded_md()
                                        .cursor_pointer()
                                        .bg(if is_deny {
                                            c(ACCENT_RED_BG)
                                        } else {
                                            c(ACCENT_GREEN_BG)
                                        })
                                        .border_1()
                                        .border_color(if is_deny {
                                            c(ACCENT_RED)
                                        } else {
                                            c(ACCENT_GREEN)
                                        })
                                        .text_xs()
                                        .font_weight(gpui::FontWeight::MEDIUM)
                                        .text_color(if is_deny {
                                            c(ACCENT_RED)
                                        } else {
                                            c(ACCENT_GREEN)
                                        })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.respond_permission(
                                                req_id_btn.clone(),
                                                opt_id.clone(),
                                                cx,
                                            );
                                        }))
                                        .child(opt.name.clone())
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

    fn render_tool_card(
        &self,
        idx: usize,
        tc: &ToolCallState,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let key = format!("{idx}-{}", tc.tool_call_id);
        let expanded = self.expanded_tools.contains(&key);
        let toggle_key = key.clone();
        let dot_color = match tc.status.as_str() {
            "completed" => c(ACCENT_GREEN),
            "failed" | "error" => c(ACCENT_RED),
            _ => c(ACCENT_BLUE),
        };
        let header_title = tc
            .title
            .clone()
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| tc.name.clone());

        div()
            .p_2p5()
            .rounded_md()
            .bg(c(BG_CARD))
            .border_1()
            .border_color(c(BORDER_SUBTLE))
            .flex()
            .flex_col()
            .gap_1p5()
            .child(
                div()
                    .id(SharedString::from(format!("tool-hdr-{key}")))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_between()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.expanded_tools.remove(&toggle_key) {
                            this.expanded_tools.insert(toggle_key.clone());
                        }
                        cx.notify();
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(div().w(px(6.0)).h(px(6.0)).rounded_full().bg(dot_color))
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(c(TEXT_PRIMARY))
                                    .child(tc.name.clone()),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(c(TEXT_SECONDARY))
                                    .child(header_title),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(c(TEXT_MUTED))
                            .child(format!(
                                "{} · {}",
                                tc.status,
                                if expanded { "收起" } else { "详情" }
                            )),
                    ),
            )
            .when(!tc.locations.is_empty(), |d| {
                d.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_1()
                        .children(tc.locations.iter().enumerate().map(|(li, loc)| {
                            let path_click = loc.path.clone();
                            let label = match loc.line {
                                Some(ln) => format!("{}:{ln}", loc.path),
                                None => loc.path.clone(),
                            };
                            div()
                                .id(SharedString::from(format!("loc-{key}-{li}")))
                                .px_1p5()
                                .py_0p5()
                                .rounded_sm()
                                .bg(c(ACCENT_BLUE_BG))
                                .cursor_pointer()
                                .hover(|s| s.bg(c(BG_HOVER)))
                                .text_xs()
                                .text_color(c(ACCENT_BLUE))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.open_preview(path_click.clone(), false, cx);
                                }))
                                .child(label)
                        })),
                )
            })
            .when_some(tc.diff_preview.as_ref(), |d, diff| {
                d.child(render_diff_block(diff))
            })
            .when(expanded, |d| {
                d.when_some(tc.raw_output.as_ref(), |inner, out| {
                    let clipped: String = out.chars().take(2000).collect();
                    inner.child(
                        div()
                            .p_2()
                            .rounded_sm()
                            .bg(c(BG_CANVAS))
                            .border_1()
                            .border_color(c(BORDER_SUBTLE))
                            .text_xs()
                            .text_color(c(TEXT_SECONDARY))
                            .child(clipped),
                    )
                })
            })
    }
}

pub fn render_diff_block(diff: &str) -> impl IntoElement {
    div()
        .p_2()
        .rounded_md()
        .bg(c(BG_CANVAS))
        .border_1()
        .border_color(c(BORDER_SUBTLE))
        .flex()
        .flex_col()
        .gap_0p5()
        .children(diff.lines().take(120).map(|line| {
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

fn extract_existing_image_paths(markdown: &str, cwd: &str) -> Vec<String> {
    let mut found = Vec::new();
    for token in markdown.split_whitespace() {
        let cleaned = token.trim_matches(|ch: char| {
            matches!(ch, '(' | ')' | '[' | ']' | '"' | '\'' | '`' | ',' | ';' | '<' | '>')
        });
        let candidate = cleaned.strip_prefix("file://").unwrap_or(cleaned);
        if !is_image_path(candidate) {
            continue;
        }
        let full = if candidate.starts_with('/') {
            candidate.to_string()
        } else {
            format!("{}/{}", cwd.trim_end_matches('/'), candidate)
        };
        if std::path::Path::new(&full).exists() && !found.contains(&full) {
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

fn display_mode_zh(mode: &str) -> &'static str {
    match mode {
        "default" => "请求批准",
        "accept-edits" => "自动编辑",
        "auto" => "全自动",
        "plan" => "规划模式",
        _ => "请求批准",
    }
}

fn display_thought_zh(level: &str) -> &'static str {
    match level {
        "low" => "低",
        "medium" => "中",
        "high" => "高",
        "xhigh" => "极高",
        _ => "高",
    }
}
