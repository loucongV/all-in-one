mod composer;
mod mentions;
mod timeline;
mod tools;

pub use mentions::{
    AtMentionSuggestion, DbMentionTarget, PendingContextRef, build_at_mention_suggestions,
    format_database_for_agent, format_host_for_agent,
};
pub(crate) use timeline::{InteractiveChoicePrompt, TimelineBlock};

use std::rc::Rc;

use aio_agent::AgentKind;
use aio_workbench::{SessionStatus, SessionViewSnapshot, TimelineItem, WIKI_PROJECT_ID};
use gpui::{
    Anchor, BoxShadow, Context, FollowMode, InteractiveElement, IntoElement, MouseButton,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, div, list,
    prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::popover::Popover;
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::Sizable as _;

use crate::app_view::{AioApp, DomainTab};
use crate::theme::{
    ACCENT_AMBER, ACCENT_AMBER_BG, ACCENT_BLUE, ACCENT_GREEN, ACCENT_RED, ACCENT_RED_BG, BG_ACTIVE,
    BG_CANVAS, BG_CARD, BG_CHROME, BG_HOVER, BG_PANEL, BORDER_STRONG, BORDER_SUBTLE, IconName,
    SUBBAR_HEIGHT, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, action_button, agent_icon, c, icon,
    icon_button, primary_button, status_color, tip,
};
use crate::views::workspace_sidebar::InspectorLayout;
use timeline::build_timeline_blocks;
pub use tools::render_diff_block;
use tools::shorten_path;

impl AioApp {
    pub fn render_agent_stage(&self, cx: &mut Context<Self>) -> impl IntoElement {
        self.render_agent_stage_inner(false, cx)
    }

    pub fn render_wiki_agent_split_pane(
        &self,
        inspector: InspectorLayout,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let snap = self
            .current_snapshot()
            .filter(|s| s.record.project_id == WIKI_PROJECT_ID);
        let active_sid = snap.as_ref().map(|s| s.record.id.clone());
        let wiki_sessions: Vec<_> = self
            .service
            .list_sessions(Some(WIKI_PROJECT_ID))
            .into_iter()
            .filter(|s| !s.archived)
            .collect();
        let agent_settings = self.service.agent_settings();
        let agent_choices: Vec<(AgentKind, bool)> = AgentKind::ALL
            .into_iter()
            .map(|k| {
                let enabled = agent_settings.agents.get(&k).is_some_and(|cfg| cfg.enabled);
                (k, enabled)
            })
            .collect();

        let header_title = snap
            .as_ref()
            .map(|s| s.record.title.clone())
            .unwrap_or_else(|| "AI 知识库助手".to_string());
        let header_status = snap.as_ref().map(|s| s.record.status);
        let header_agent = snap.as_ref().map(|s| s.record.agent_kind);
        let needs_reconnect = snap.as_ref().is_some_and(|s| {
            !s.connected
                || matches!(
                    s.record.status,
                    SessionStatus::Interrupted | SessionStatus::Error
                )
        });
        let enabled = snap
            .as_ref()
            .is_none_or(|s| agent_settings.is_enabled(s.record.agent_kind));
        let sid_reconnect = snap.as_ref().map(|s| s.record.id.clone());

        let weak_app = cx.entity().downgrade();
        let trigger_width = (inspector.width - 116.0).clamp(140.0, 320.0);
        let popover_width = trigger_width.max(308.0);

        inspector
            .panel()
            .overflow_hidden()
            .child(
                div()
                    .h(px(SUBBAR_HEIGHT))
                    .w_full()
                    .flex_shrink_0()
                    .px_2p5()
                    .bg(c(BG_PANEL))
                    .border_b_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_1p5()
                    .child(
                        Popover::new("wiki-agent-session-popover")
                            .anchor(Anchor::TopLeft)
                            .appearance(false)
                            .trigger(
                                Button::new("wiki-agent-session-trigger")
                                    .ghost()
                                    .xsmall()
                                    .compact()
                                    .w(px(trigger_width))
                                    .h(px(26.0))
                                    .px_2()
                                    .rounded_md()
                                    .bg(c(BG_CARD))
                                    .border_1()
                                    .border_color(c(BORDER_SUBTLE))
                                    .child(
                                        div()
                                            .w_full()
                                            .min_w_0()
                                            .flex()
                                            .items_center()
                                            .gap_1p5()
                                            .child(match header_status {
                                                Some(st) => div()
                                                    .flex_shrink_0()
                                                    .w(px(7.0))
                                                    .h(px(7.0))
                                                    .rounded_full()
                                                    .bg(status_color(st))
                                                    .into_any_element(),
                                                None => icon(IconName::Sparkles, 12.0)
                                                    .text_color(c(ACCENT_BLUE))
                                                    .into_any_element(),
                                            })
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .truncate()
                                                    .text_xs()
                                                    .font_weight(gpui::FontWeight::MEDIUM)
                                                    .text_color(c(TEXT_PRIMARY))
                                                    .child(header_title),
                                            )
                                            .when_some(header_agent, |d, kind| {
                                                d.child(
                                                    div()
                                                        .flex_shrink_0()
                                                        .px_1()
                                                        .rounded_sm()
                                                        .bg(c(BG_PANEL))
                                                        .flex()
                                                        .items_center()
                                                        .gap_1()
                                                        .child(agent_icon(kind, 11.0))
                                                        .child(
                                                            div()
                                                                .text_size(crate::theme::fs(9.5))
                                                                .text_color(c(TEXT_MUTED))
                                                                .child(kind.name()),
                                                        ),
                                                )
                                            })
                                            .child(
                                                icon(IconName::ChevronDown, 12.0)
                                                    .text_color(c(TEXT_MUTED)),
                                            ),
                                    ),
                            )
                            .content(move |_, _, cx| {
                                let pop = cx.entity();
                                let sessions_list = wiki_sessions.clone();
                                let active_id = active_sid.clone();
                                let weak = weak_app.clone();
                                let agents = agent_choices.clone();

                                crate::ui::menu_panel()
                                    .w(px(popover_width))
                                    .gap_1p5()
                                    .child(crate::ui::menu_section_header(
                                        "知识库会话（工作区已固定为本地知识库）",
                                        None,
                                    ))
                                    .child(
                                        div()
                                            .id("wiki-agent-session-list")
                                            .max_h(px(260.0))
                                            .overflow_y_scroll()
                                            .flex()
                                            .flex_col()
                                            .gap_1()
                                            .when(sessions_list.is_empty(), |d| {
                                                d.child(
                                                    div()
                                                        .px_3()
                                                        .py_3p5()
                                                        .text_xs()
                                                        .text_color(c(TEXT_MUTED))
                                                        .child("暂无知识库会话，请在下方新建"),
                                                )
                                            })
                                            .children(sessions_list.into_iter().map(|rec| {
                                                let is_active =
                                                    active_id.as_deref() == Some(rec.id.as_str());
                                                let sid = rec.id.clone();
                                                let sid_del = rec.id.clone();
                                                let title = rec.title.clone();
                                                let kind = rec.agent_kind;
                                                let status = rec.status;
                                                let pop_item = pop.clone();
                                                let app_item = weak.clone();
                                                let pop_del = pop.clone();
                                                let app_del = weak.clone();
                                                div()
                                                    .id(SharedString::from(format!(
                                                        "wiki-split-sess-{}",
                                                        rec.id
                                                    )))
                                                    .w_full()
                                                    .px_3()
                                                    .py_2()
                                                    .rounded_lg()
                                                    .cursor_pointer()
                                                    .bg(if is_active {
                                                        c(BG_ACTIVE)
                                                    } else {
                                                        c(BG_CARD)
                                                    })
                                                    .hover(|s| s.bg(c(BG_HOVER)))
                                                    .flex()
                                                    .items_center()
                                                    .justify_between()
                                                    .gap_2p5()
                                                    .on_click(move |_, window, cx| {
                                                        pop_item.update(cx, |st, cx| {
                                                            st.dismiss(window, cx);
                                                        });
                                                        let _ = app_item.update(cx, |app, cx| {
                                                            app.select_wiki_session(
                                                                sid.clone(),
                                                                window,
                                                                cx,
                                                            );
                                                        });
                                                    })
                                                    .child(
                                                        div()
                                                            .flex_1()
                                                            .min_w_0()
                                                            .flex()
                                                            .items_center()
                                                            .gap_2p5()
                                                            .child(
                                                                div()
                                                                    .flex_shrink_0()
                                                                    .w(px(7.0))
                                                                    .h(px(7.0))
                                                                    .rounded_full()
                                                                    .bg(status_color(status)),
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
                                                                            .truncate()
                                                                            .text_xs()
                                                                            .font_weight(
                                                                                if is_active {
                                                                                    gpui::FontWeight::SEMIBOLD
                                                                                } else {
                                                                                    gpui::FontWeight::NORMAL
                                                                                },
                                                                            )
                                                                            .text_color(c(
                                                                                TEXT_PRIMARY,
                                                                            ))
                                                                            .child(title),
                                                                    )
                                                                    .child(
                                                                        div()
                                                                            .flex()
                                                                            .items_center()
                                                                            .gap_1p5()
                                                                            .child(agent_icon(
                                                                                kind, 11.0,
                                                                            ))
                                                                            .child(
                                                                                div()
                                                                                    .text_size(crate::theme::fs(10.5))
                                                                                    .text_color(c(TEXT_MUTED))
                                                                                    .child(kind.name()),
                                                                            ),
                                                                    ),
                                                            ),
                                                    )
                                                    .child(
                                                        div()
                                                            .flex_shrink_0()
                                                            .flex()
                                                            .items_center()
                                                            .gap_1p5()
                                                            .when(is_active, |d| {
                                                                d.child(
                                                                    icon(IconName::Check, 13.0)
                                                                        .text_color(c(ACCENT_BLUE)),
                                                                )
                                                            })
                                                            .child(
                                                                div()
                                                                    .id(SharedString::from(format!(
                                                                        "wiki-split-del-{}",
                                                                        rec.id
                                                                    )))
                                                                    .w(px(24.0))
                                                                    .h(px(24.0))
                                                                    .rounded_md()
                                                                    .cursor_pointer()
                                                                    .hover(|s| {
                                                                        s.bg(c(ACCENT_RED_BG))
                                                                    })
                                                                    .tooltip(tip("删除此会话"))
                                                                    .flex()
                                                                    .items_center()
                                                                    .justify_center()
                                                                    .on_mouse_down(
                                                                        MouseButton::Left,
                                                                        |_, _, cx| {
                                                                            cx.stop_propagation()
                                                                        },
                                                                    )
                                                                    .on_click(
                                                                        move |_, window, cx| {
                                                                            pop_del.update(
                                                                                cx,
                                                                                |st, cx| {
                                                                                    st.dismiss(
                                                                                        window, cx,
                                                                                    );
                                                                                },
                                                                            );
                                                                            let _ = app_del.update(
                                                                                cx,
                                                                                |app, cx| {
                                                                                    app.delete_wiki_session(
                                                                                        sid_del.clone(),
                                                                                        cx,
                                                                                    );
                                                                                },
                                                                            );
                                                                        },
                                                                    )
                                                                    .child(
                                                                        icon(IconName::Trash, 12.5)
                                                                            .text_color(c(
                                                                                TEXT_MUTED,
                                                                            )),
                                                                    ),
                                                            ),
                                                    )
                                            })),
                                    )
                                    .child(div().h(px(1.0)).w_full().bg(c(BORDER_SUBTLE)))
                                    .children(agents.into_iter().map(|(kind, is_enabled)| {
                                        let pop_new = pop.clone();
                                        let app_new = weak.clone();
                                        div()
                                            .id(SharedString::from(format!(
                                                "wiki-split-new-{}",
                                                kind.name()
                                            )))
                                            .w_full()
                                            .px_3()
                                            .py_2()
                                            .rounded_lg()
                                            .cursor_pointer()
                                            .hover(|s| s.bg(c(BG_HOVER)))
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .gap_3()
                                            .on_click(move |_, window, cx| {
                                                pop_new.update(cx, |st, cx| {
                                                    st.dismiss(window, cx);
                                                });
                                                let _ = app_new.update(cx, |app, cx| {
                                                    if is_enabled {
                                                        app.create_wiki_session(
                                                            Some(kind),
                                                            window,
                                                            cx,
                                                        );
                                                    } else {
                                                        app.open_settings(window, cx);
                                                    }
                                                });
                                            })
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap_2()
                                                    .child(agent_icon(kind, 13.0))
                                                    .child(
                                                        div()
                                                            .text_xs()
                                                            .font_weight(gpui::FontWeight::MEDIUM)
                                                            .text_color(if is_enabled {
                                                                c(ACCENT_BLUE)
                                                            } else {
                                                                c(TEXT_MUTED)
                                                            })
                                                            .child(format!(
                                                                "新建 {} 会话",
                                                                kind.name()
                                                            )),
                                                    ),
                                            )
                                            .when(!is_enabled, |d| {
                                                d.child(
                                                    div()
                                                        .text_size(crate::theme::fs(10.0))
                                                        .text_color(c(TEXT_MUTED))
                                                        .child("未启用"),
                                                )
                                            })
                                    }))
                            }),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap_1()
                            .when_some(
                                needs_reconnect.then_some(sid_reconnect).flatten(),
                                |d, sid| {
                                    d.child(
                                        Button::new("wiki-split-reconnect")
                                            .xsmall()
                                            .primary()
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                if enabled {
                                                    this.connect_session(sid.clone(), cx);
                                                } else {
                                                    this.open_settings(window, cx);
                                                }
                                            }))
                                            .label(if enabled { "重连" } else { "设置" }),
                                    )
                                },
                            )
                            .child(
                                icon_button("wiki-split-header-new")
                                    .icon(IconName::MessageSquarePlus)
                                    .tooltip("新建知识库会话")
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.create_wiki_session(header_agent, window, cx);
                                    })),
                            )
                            .child(
                                icon_button("wiki-split-header-close")
                                    .icon(IconName::X)
                                    .tooltip("收起 AI 知识库助手")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.set_wiki_ai_open(false, cx);
                                    })),
                            ),
                    ),
            )
            .child(if snap.is_some() {
                self.render_agent_stage_inner(true, cx).into_any_element()
            } else {
                div()
                    .flex_1()
                    .min_h_0()
                    .bg(c(BG_CANVAS))
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap_3()
                    .p_6()
                    .child(icon(IconName::Sparkles, 24.0).text_color(c(ACCENT_BLUE)))
                    .child(
                        div()
                            .text_sm()
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(c(TEXT_PRIMARY))
                            .child("启用 AI 知识库助手"),
                    )
                    .child(
                        div()
                            .text_center()
                            .text_xs()
                            .text_color(c(TEXT_MUTED))
                            .child("请先在设置中启用至少一个 Agent（Antigravity / Codex），或点击下方新建知识库会话。"),
                    )
                    .child(
                        primary_button("wiki-split-empty-start")
                            .icon(IconName::Plus)
                            .label("新建知识库会话")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.create_wiki_session(None, window, cx);
                            })),
                    )
                    .into_any_element()
            })
    }

    pub fn render_code_agent_split_pane(
        &self,
        width: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let snap = if self.code_split_awaiting_session {
            None
        } else {
            self.current_snapshot()
        };
        let active_sid = self.selected_session_id.clone();
        let matching_pid = self.matching_project_id_for_code_workspace(cx);
        let projects = self.service.list_projects();
        let project_names: std::collections::HashMap<String, String> = projects
            .iter()
            .map(|p| (p.id.clone(), p.name.clone()))
            .collect();

        let all_sessions: Vec<_> = self
            .service
            .list_sessions(None)
            .into_iter()
            .filter(|s| !s.archived)
            .collect();
        let (matching_sessions, other_sessions): (Vec<_>, Vec<_>) = all_sessions
            .into_iter()
            .partition(|s| matching_pid.as_deref() == Some(s.project_id.as_str()));

        let header_title = snap
            .as_ref()
            .map(|s| s.record.title.clone())
            .unwrap_or_else(|| "选择或新建会话".to_string());
        let header_status = snap.as_ref().map(|s| s.record.status);
        let header_agent = snap.as_ref().map(|s| s.record.agent_kind.name());
        let needs_reconnect = snap.as_ref().is_some_and(|s| {
            !s.connected
                || matches!(
                    s.record.status,
                    SessionStatus::Interrupted | SessionStatus::Error
                )
        });
        let enabled = snap.as_ref().is_none_or(|s| {
            self.service.agent_settings().is_enabled(s.record.agent_kind)
        });
        let sid_reconnect = snap.as_ref().map(|s| s.record.id.clone());

        let weak_app = cx.entity().downgrade();
        let trigger_width = (width - 134.0).clamp(150.0, 320.0);
        let popover_width = trigger_width.max(280.0);

        div()
            .w(px(width))
            .flex_shrink_0()
            .h_full()
            .bg(c(BG_CANVAS))
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(
                div()
                    .h(px(32.0))
                    .w_full()
                    .flex_shrink_0()
                    .px_2()
                    .bg(c(BG_CHROME))
                    .border_b_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_1p5()
                    .child(
                        Popover::new("code-agent-session-popover")
                            .anchor(Anchor::TopLeft)
                            .appearance(false)
                            .trigger(
                                Button::new("code-agent-session-trigger")
                                    .ghost()
                                    .xsmall()
                                    .compact()
                                    .w(px(trigger_width))
                                    .h(px(23.0))
                                    .px_2()
                                    .rounded_md()
                                    .bg(c(BG_CARD))
                                    .border_1()
                                    .border_color(c(BORDER_SUBTLE))
                                    .child(
                                        div()
                                            .w_full()
                                            .min_w_0()
                                            .flex()
                                            .items_center()
                                            .gap_1p5()
                                            .child(match header_status {
                                                Some(st) => div()
                                                    .flex_shrink_0()
                                                    .w(px(7.0))
                                                    .h(px(7.0))
                                                    .rounded_full()
                                                    .bg(status_color(st))
                                                    .into_any_element(),
                                                None => icon(IconName::Sparkles, 12.0)
                                                    .text_color(c(ACCENT_BLUE))
                                                    .into_any_element(),
                                            })
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .truncate()
                                                    .text_xs()
                                                    .font_weight(gpui::FontWeight::MEDIUM)
                                                    .text_color(c(TEXT_PRIMARY))
                                                    .child(header_title),
                                            )
                                            .when_some(header_agent, |d, agent_name| {
                                                d.child(
                                                    div()
                                                        .flex_shrink_0()
                                                        .px_1()
                                                        .rounded_sm()
                                                        .bg(c(BG_PANEL))
                                                        .text_size(crate::theme::fs(9.5))
                                                        .text_color(c(TEXT_MUTED))
                                                        .child(agent_name),
                                                )
                                            })
                                            .child(
                                                icon(IconName::ChevronDown, 12.0)
                                                    .text_color(c(TEXT_MUTED)),
                                            ),
                                    ),
                            )
                            .content(move |_, _, cx| {
                                let pop = cx.entity();
                                let render_group =
                                    |group_label: &'static str,
                                     sessions: &[aio_workbench::SessionRecord]| {
                                        let items: Vec<_> = sessions
                                            .iter()
                                            .map(|rec| {
                                                let is_active =
                                                    active_sid.as_deref() == Some(rec.id.as_str());
                                                let sid = rec.id.clone();
                                                let title = rec.title.clone();
                                                let agent_name = rec.agent_kind.name();
                                                let proj_label = project_names
                                                    .get(&rec.project_id)
                                                    .cloned()
                                                    .unwrap_or_default();
                                                let status = rec.status;
                                                let pop_item = pop.clone();
                                                let app_item = weak_app.clone();
                                                div()
                                                    .id(SharedString::from(format!(
                                                        "code-split-sess-{}",
                                                        rec.id
                                                    )))
                                                    .w_full()
                                                    .px_2p5()
                                                    .py_1p5()
                                                    .rounded_lg()
                                                    .cursor_pointer()
                                                    .bg(if is_active {
                                                        c(BG_ACTIVE)
                                                    } else {
                                                        c(BG_CARD)
                                                    })
                                                    .hover(|s| s.bg(c(BG_HOVER)))
                                                    .flex()
                                                    .items_center()
                                                    .justify_between()
                                                    .gap_2()
                                                    .on_click(move |_, window, cx| {
                                                        pop_item.update(cx, |st, cx| {
                                                            st.dismiss(window, cx);
                                                        });
                                                        let _ = app_item.update(cx, |app, cx| {
                                                            app.select_session(sid.clone(), cx);
                                                            app.focus_composer(window, cx);
                                                        });
                                                    })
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
                                                                    .w(px(7.0))
                                                                    .h(px(7.0))
                                                                    .rounded_full()
                                                                    .bg(status_color(status)),
                                                            )
                                                            .child(
                                                                div()
                                                                    .flex_1()
                                                                    .min_w_0()
                                                                    .flex()
                                                                    .flex_col()
                                                                    .child(
                                                                        div()
                                                                            .truncate()
                                                                            .text_xs()
                                                                            .font_weight(
                                                                                if is_active {
                                                                                    gpui::FontWeight::SEMIBOLD
                                                                                } else {
                                                                                    gpui::FontWeight::NORMAL
                                                                                },
                                                                            )
                                                                            .text_color(c(
                                                                                TEXT_PRIMARY,
                                                                            ))
                                                                            .child(title),
                                                                    )
                                                                    .when(
                                                                        !proj_label.is_empty(),
                                                                        |d| {
                                                                            d.child(
                                                                                div()
                                                                                    .truncate()
                                                                                    .text_size(crate::theme::fs(10.0))
                                                                                    .text_color(c(TEXT_MUTED))
                                                                                    .child(format!(
                                                                                        "{proj_label} · {agent_name}"
                                                                                    )),
                                                                            )
                                                                        },
                                                                    ),
                                                            ),
                                                    )
                                                    .when(is_active, |d| {
                                                        d.child(
                                                            icon(IconName::Check, 12.5)
                                                                .text_color(c(ACCENT_BLUE)),
                                                        )
                                                    })
                                            })
                                            .collect();

                                        div()
                                            .w_full()
                                            .flex()
                                            .flex_col()
                                            .gap_0p5()
                                            .child(
                                                div()
                                                    .px_2()
                                                    .pt_1()
                                                    .pb_0p5()
                                                    .text_size(crate::theme::fs(10.0))
                                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                                    .text_color(c(TEXT_MUTED))
                                                    .child(group_label),
                                            )
                                            .children(items)
                                    };

                                let pop_new = pop.clone();
                                let app_new = weak_app.clone();
                                let empty =
                                    matching_sessions.is_empty() && other_sessions.is_empty();

                                crate::ui::menu_panel()
                                    .w(px(popover_width))
                                    .child(
                                        div()
                                            .id("code-agent-session-list")
                                            .max_h(px(320.0))
                                            .overflow_y_scroll()
                                            .flex()
                                            .flex_col()
                                            .gap_1()
                                            .when(!matching_sessions.is_empty(), |d| {
                                                d.child(render_group(
                                                    "当前代码工作区会话",
                                                    &matching_sessions,
                                                ))
                                            })
                                            .when(!other_sessions.is_empty(), |d| {
                                                d.child(render_group(
                                                    if matching_sessions.is_empty() {
                                                        "全部会话"
                                                    } else {
                                                        "其他工作区会话"
                                                    },
                                                    &other_sessions,
                                                ))
                                            })
                                            .when(empty, |d| {
                                                d.child(
                                                    div()
                                                        .px_3()
                                                        .py_4()
                                                        .text_xs()
                                                        .text_color(c(TEXT_MUTED))
                                                        .child("暂无活跃会话，请点击下方新建"),
                                                )
                                            }),
                                    )
                                    .child(div().h(px(1.0)).w_full().bg(c(BORDER_SUBTLE)))
                                    .child(
                                        div()
                                            .id("code-split-new-session")
                                            .w_full()
                                            .px_2p5()
                                            .py_1p5()
                                            .rounded_lg()
                                            .cursor_pointer()
                                            .hover(|s| s.bg(c(BG_HOVER)))
                                            .flex()
                                            .items_center()
                                            .gap_2()
                                            .text_xs()
                                            .font_weight(gpui::FontWeight::MEDIUM)
                                            .text_color(c(ACCENT_BLUE))
                                            .on_click(move |_, window, cx| {
                                                pop_new.update(cx, |st, cx| {
                                                    st.dismiss(window, cx);
                                                });
                                                let _ = app_new.update(cx, |app, cx| {
                                                    app.open_new_session_modal_for_code_split(
                                                        window, cx,
                                                    );
                                                });
                                            })
                                            .child(
                                                icon(IconName::Plus, 13.0)
                                                    .text_color(c(ACCENT_BLUE)),
                                            )
                                            .child("新建会话"),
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
                                snap.as_ref().and_then(|snap| {
                                    let proj_env = self
                                        .service
                                        .get_project(&snap.record.project_id)
                                        .map(|p| p.env)
                                        .unwrap_or(aio_platform::ExecutionEnv::Local);
                                    let sess_host = proj_env.to_host_path(&snap.record.cwd);
                                    let sess_host_str = sess_host.to_string_lossy().into_owned();
                                    let matches_active_ws = self
                                        .code
                                        .read(cx)
                                        .active_workspace_root()
                                        .is_some_and(|ws_root| {
                                            crate::views::code::workspace_browser::same_workspace_root(
                                                &ws_root.to_string_lossy(),
                                                &sess_host_str,
                                            )
                                        });
                                    (!matches_active_ws).then(|| {
                                        (
                                            snap.record.id.clone(),
                                            snap.record.worktree_branch.is_some(),
                                        )
                                    })
                                }),
                                |d, (sid_sync, is_wt_sync)| {
                                    d.child(
                                        div()
                                            .id("code-split-sync-workspace")
                                            .w(px(24.0))
                                            .h(px(24.0))
                                            .rounded_md()
                                            .cursor_pointer()
                                            .hover(|s| s.bg(c(BG_HOVER)))
                                            .tooltip(tip(if is_wt_sync {
                                                "在左侧工作区打开此会话的 Worktree"
                                            } else {
                                                "在左侧工作区打开此会话的目录"
                                            }))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.open_session_in_code(
                                                    &sid_sync,
                                                    None,
                                                    window,
                                                    cx,
                                                );
                                            }))
                                            .child(
                                                icon(IconName::FolderOpen, 13.0)
                                                    .text_color(c(ACCENT_BLUE)),
                                            ),
                                    )
                                },
                            )
                            .when_some(
                                needs_reconnect.then_some(sid_reconnect).flatten(),
                                |d, sid| {
                                    d.child(
                                        Button::new("code-split-reconnect")
                                            .xsmall()
                                            .primary()
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                if enabled {
                                                    this.connect_session(sid.clone(), cx);
                                                } else {
                                                    this.open_settings(window, cx);
                                                }
                                            }))
                                            .label(if enabled { "重连" } else { "设置" }),
                                    )
                                },
                            )
                            .child(
                                div()
                                    .id("code-split-header-new")
                                    .w(px(24.0))
                                    .h(px(24.0))
                                    .rounded_md()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(c(BG_HOVER)))
                                    .tooltip(tip("新建会话"))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.open_new_session_modal_for_code_split(window, cx);
                                    }))
                                    .child(
                                        icon(IconName::MessageSquarePlus, 13.5)
                                            .text_color(c(TEXT_SECONDARY)),
                                    ),
                            )
                            .child(
                                div()
                                    .id("code-split-header-expand")
                                    .w(px(24.0))
                                    .h(px(24.0))
                                    .rounded_md()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(c(BG_HOVER)))
                                    .tooltip(tip("切换到完整智能体视图"))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.domain = DomainTab::Agent;
                                        cx.notify();
                                    }))
                                    .child(
                                        icon(IconName::Maximize2, 13.0)
                                            .text_color(c(TEXT_SECONDARY)),
                                    ),
                            )
                            .child(
                                div()
                                    .id("code-split-header-close")
                                    .w(px(24.0))
                                    .h(px(24.0))
                                    .rounded_md()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(c(BG_HOVER)))
                                    .tooltip(tip("收起对话分屏 (Alt+7)"))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.toggle_code_agent_split(window, cx);
                                    }))
                                    .child(
                                        icon(IconName::Minus, 13.5).text_color(c(TEXT_SECONDARY)),
                                    ),
                            ),
                    ),
            )
            .child(if self.code_split_awaiting_session || snap.is_none() {
                self.render_code_split_session_picker(cx).into_any_element()
            } else {
                self.render_agent_stage_inner(true, cx).into_any_element()
            })
    }

    fn render_code_split_session_picker(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let sessions = self.build_code_agent_session_options(cx);
        let (matching, others): (Vec<_>, Vec<_>) =
            sessions.into_iter().partition(|s| s.matches_workspace);
        let has_refs = !self.pending_code_refs.is_empty();

        let render_section = |title: &'static str,
                              items: Vec<crate::views::code::CodeAgentSessionOption>,
                              cx: &mut Context<Self>| {
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .px_1()
                        .text_size(crate::theme::fs(11.0))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(c(TEXT_MUTED))
                        .child(title),
                )
                .children(items.into_iter().map(|sess| {
                    let sid = sess.id.clone();
                    let subtitle = if sess.project_name.is_empty() {
                        sess.agent_name.to_string()
                    } else {
                        format!("{} · {}", sess.project_name, sess.agent_name)
                    };
                    div()
                        .id(SharedString::from(format!("code-split-pick-{}", sess.id)))
                        .w_full()
                        .px_3()
                        .py_2()
                        .rounded_lg()
                        .cursor_pointer()
                        .bg(c(BG_PANEL))
                        .border_1()
                        .border_color(if sess.is_active {
                            c(ACCENT_BLUE)
                        } else {
                            c(BORDER_SUBTLE)
                        })
                        .hover(|s| s.bg(c(BG_HOVER)).border_color(c(BORDER_STRONG)))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.select_session(sid.clone(), cx);
                            this.focus_composer(window, cx);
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
                                        .w(px(7.0))
                                        .h(px(7.0))
                                        .rounded_full()
                                        .bg(status_color(sess.status)),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .flex_col()
                                        .child(
                                            div()
                                                .truncate()
                                                .text_xs()
                                                .font_weight(gpui::FontWeight::MEDIUM)
                                                .text_color(c(TEXT_PRIMARY))
                                                .child(sess.title),
                                        )
                                        .child(
                                            div()
                                                .truncate()
                                                .text_size(crate::theme::fs(10.5))
                                                .text_color(c(TEXT_MUTED))
                                                .child(subtitle),
                                        ),
                                ),
                        )
                        .child(icon(IconName::ChevronRight, 13.0).text_color(c(TEXT_MUTED)))
                }))
        };

        let empty = matching.is_empty() && others.is_empty();
        div()
            .id("code-split-session-picker-scroll")
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_y_scroll()
            .p_4()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .text_sm()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(c(TEXT_PRIMARY))
                            .child(icon(IconName::Sparkles, 15.0).text_color(c(ACCENT_BLUE)))
                            .child(if has_refs {
                                "选择接收代码引用的目标会话"
                            } else {
                                "选择或新建 AI Agent 会话"
                            }),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(c(TEXT_MUTED))
                            .child(if has_refs {
                                "已暂存下方代码片段，指定会话后自动附加到输入框。"
                            } else {
                                "系统不会自动替你切换会话，请手动指定目标会话或新建会话。"
                            }),
                    ),
            )
            .when(has_refs, |d| {
                d.child(
                    div()
                        .w_full()
                        .p_2p5()
                        .rounded_lg()
                        .bg(c(BG_PANEL))
                        .border_1()
                        .border_color(c(BORDER_SUBTLE))
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_1p5()
                        .children(self.pending_code_refs.iter().enumerate().map(|(idx, r)| {
                            div()
                                .id(SharedString::from(format!("picker-code-ref-{idx}")))
                                .h(px(24.0))
                                .pl_2()
                                .pr_1()
                                .rounded_md()
                                .bg(c(crate::theme::ACCENT_BLUE_BG))
                                .border_1()
                                .border_color(c(BORDER_STRONG))
                                .flex()
                                .items_center()
                                .gap_1()
                                .child(icon(IconName::FileCode, 11.5).text_color(c(ACCENT_BLUE)))
                                .child(
                                    div()
                                        .text_size(crate::theme::fs(11.0))
                                        .text_color(c(TEXT_PRIMARY))
                                        .child(r.chip_label()),
                                )
                                .child(
                                    div()
                                        .id(SharedString::from(format!(
                                            "picker-rm-code-ref-{idx}"
                                        )))
                                        .w(px(16.0))
                                        .h(px(16.0))
                                        .rounded_sm()
                                        .cursor_pointer()
                                        .hover(|s| s.bg(c(BG_HOVER)))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.remove_pending_code_ref(idx, cx);
                                        }))
                                        .child(
                                            icon(IconName::X, 10.0)
                                                .text_color(c(TEXT_SECONDARY)),
                                        ),
                                )
                        })),
                )
            })
            .when(!matching.is_empty(), |d| {
                d.child(render_section("当前代码工作区会话", matching, cx))
            })
            .when(!others.is_empty(), |d| {
                d.child(render_section(
                    if self
                        .matching_project_id_for_code_workspace(cx)
                        .is_some()
                    {
                        "其他工作区会话"
                    } else {
                        "全部会话"
                    },
                    others,
                    cx,
                ))
            })
            .when(empty, |d| {
                d.child(
                    div()
                        .py_6()
                        .text_xs()
                        .text_color(c(TEXT_MUTED))
                        .child("暂无活跃会话，请点击下方按钮新建一个会话。"),
                )
            })
            .child(
                div().pt_1().child(
                    action_button("code-split-picker-new-session")
                        .primary()
                        .icon(IconName::Plus)
                        .label(if has_refs {
                            "新建会话并带入引用"
                        } else {
                            "新建会话"
                        })
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_new_session_modal_for_code_split(window, cx);
                        })),
                ),
            )
    }

    fn render_agent_stage_inner(
        &self,
        embedded_in_code: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let snap = self.current_snapshot();
        let banner = self.banner_message.clone();

        div()
            .flex_1()
            .min_w_0()
            .min_h_0()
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
                Some(snap) => self
                    .render_active_session(snap, embedded_in_code, cx)
                    .into_any_element(),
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
        embedded_in_code: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let is_running = matches!(
            snap.record.status,
            SessionStatus::Running | SessionStatus::Connecting | SessionStatus::WaitingPermission
        );
        let enabled = self.service.agent_settings().is_enabled(snap.record.agent_kind);
        let needs_reconnect = !snap.connected
            || matches!(
                snap.record.status,
                SessionStatus::Interrupted | SessionStatus::Error
            );
        let sid_reconnect = snap.record.id.clone();

        let project_env = Rc::new(self.current_project_env());
        let env_tag = snap
            .record
            .worktree_branch
            .clone()
            .map(|b| format!("Worktree: {b}"))
            .unwrap_or_else(|| project_env.label());
        let is_wt = snap.record.worktree_branch.is_some();
        let multi_wt_status = (!embedded_in_code && is_wt)
            .then(|| {
                self.multi_wt_status_cache
                    .as_ref()
                    .filter(|(cached_sid, _)| cached_sid == &snap.record.id)
                    .and_then(|(_, status)| status.clone())
            })
            .flatten();
        let wt_sid = snap.record.id.clone();
        let wt_busy_repo = self.worktree_busy_repo.clone();
        let wt_fetch_on = self.worktree_fetch_remote;
        let weak_wt = cx.entity().downgrade();

        let short_cwd = shorten_path(&snap.record.cwd);
        let slash_suggestions = self.current_slash_suggestions(cx);
        let slash_suggestions_empty = slash_suggestions.is_empty();

        let full_cwd = snap.record.cwd.clone();
        let sid_open_code = snap.record.id.clone();
        let wt_branch_label = snap.record.worktree_branch.clone();
        let cwd_copied = self.copied_key.as_deref() == Some("subbar-cwd");
        let is_scrollable = self.timeline_list_state.max_offset_for_scrollbar().y > px(1.0);
        let show_scroll_to_bottom = if !is_scrollable {
            false
        } else {
            match self.timeline_list_state.is_scrolled_to_end() {
                Some(at_end) => !at_end,
                None => !self.timeline_list_state.is_following_tail(),
            }
        };

        // Gate block splitting, fingerprinting, and running-status derivation on
        // `(session_id, timeline_revision, is_running)` so hover/typing frames are O(1).
        let (blocks, running_status_text) = {
            let mut sync = self.timeline_list_sync.borrow_mut();
            let unchanged = sync.session_id == snap.record.id
                && sync.timeline_revision == snap.timeline_revision
                && sync.is_running == is_running
                && (!sync.blocks.is_empty() || snap.timeline.is_empty());
            if unchanged {
                (Rc::clone(&sync.blocks), sync.running_status_text.clone())
            } else {
                let running_text = derive_running_status_text(snap.record.status, &snap.timeline);
                let new_blocks = Rc::new(build_timeline_blocks(&snap.timeline, is_running));
                let block_fingerprints: Vec<u64> = new_blocks
                    .iter()
                    .map(|b| fingerprint_timeline_block(b, &snap.timeline))
                    .collect();
                let block_count = new_blocks.len();
                if sync.session_id != snap.record.id {
                    self.timeline_text_views.borrow_mut().clear();
                    self.timeline_list_state.reset_with_uniform_height(
                        block_count,
                        px(TIMELINE_ESTIMATED_BLOCK_HEIGHT),
                    );
                    self.timeline_list_state.set_follow_mode(FollowMode::Tail);
                    self.timeline_list_state.scroll_to_end();
                    sync.session_id = snap.record.id.clone();
                    sync.block_fingerprints = block_fingerprints;
                } else {
                    let diff = diff_timeline_blocks(&sync.block_fingerprints, &block_fingerprints);
                    if let Some((range, count)) = diff.splice {
                        if count == 0 {
                            let mut tvs = self.timeline_text_views.borrow_mut();
                            tvs.retain(|&ix, _| ix < range.start);
                        }
                        self.timeline_list_state.splice(range, count);
                    }
                    if let Some(range) = diff.remeasure {
                        self.timeline_list_state.remeasure_items(range);
                    }
                    if sync.block_fingerprints != block_fingerprints {
                        sync.block_fingerprints = block_fingerprints;
                    }
                }
                sync.timeline_revision = snap.timeline_revision;
                sync.is_running = is_running;
                sync.blocks = Rc::clone(&new_blocks);
                sync.running_status_text = running_text.clone();
                (new_blocks, running_text)
            }
        };

        let snap_rc = Rc::new(snap);
        let app_entity = cx.entity();
        let blocks_for_list = Rc::clone(&blocks);
        let snap_for_list = Rc::clone(&snap_rc);
        let env_for_list = Rc::clone(&project_env);

        div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .h_full()
            .overflow_hidden()
            .flex()
            .flex_col()
            .when(!embedded_in_code, |outer| {
                outer.child(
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
                                        .bg(status_color(snap_rc.record.status)),
                                )
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .max_w(px(200.0))
                                        .truncate()
                                        .text_xs()
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                        .text_color(c(TEXT_PRIMARY))
                                        .child(snap_rc.record.title.clone()),
                                )
                                .when(self.side_parents.contains_key(&snap_rc.record.id), |d| {
                                    let child = snap_rc.record.id.clone();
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
                                .when(snap_rc.config.fast_mode == Some(true), |d| {
                                    d.child(div().text_xs().text_color(c(ACCENT_AMBER)).child("快速"))
                                })
                                .child(if let Some(wt_status) = multi_wt_status {
                                    let isolated_count = wt_status.isolated_repos.len();
                                    let trigger_label = format!(
                                        "{env_tag} · {isolated_count} 仓库"
                                    );
                                    Popover::new("subbar-worktree-repos-popover")
                                        .anchor(Anchor::TopLeft)
                                        .appearance(false)
                                        .trigger(
                                            Button::new("subbar-worktree-repos-trigger")
                                                .ghost()
                                                .xsmall()
                                                .compact()
                                                .h(px(21.0))
                                                .px_1p5()
                                                .rounded_sm()
                                                .bg(c(ACCENT_AMBER_BG))
                                                .tooltip("管理多仓库 Worktree（可动态纳入或移回子仓库）")
                                                .child(
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .gap_1()
                                                        .text_size(crate::theme::fs(10.0))
                                                        .font_weight(gpui::FontWeight::MEDIUM)
                                                        .text_color(c(ACCENT_AMBER))
                                                        .child(trigger_label)
                                                        .child(
                                                            icon(IconName::ChevronDown, 10.5)
                                                                .text_color(c(ACCENT_AMBER)),
                                                        ),
                                                ),
                                        )
                                        .content(move |_, _, cx| {
                                            let pop = cx.entity();
                                            let st = wt_status.clone();
                                            let sid = wt_sid.clone();
                                            let busy = wt_busy_repo.clone();
                                            let weak = weak_wt.clone();
                                            let can_demote = st.isolated_repos.len() > 1;
                                            let weak_fetch = weak.clone();
                                            crate::ui::menu_panel()
                                                .w(px(336.0))
                                                .p_3()
                                                .gap_2p5()
                                                .child(
                                                    div()
                                                        .flex()
                                                        .flex_col()
                                                        .gap_0p5()
                                                        .child(
                                                            div()
                                                                .text_xs()
                                                                .font_weight(
                                                                    gpui::FontWeight::SEMIBOLD,
                                                                )
                                                                .text_color(c(TEXT_PRIMARY))
                                                                .child("多仓库 Worktree 管理"),
                                                        )
                                                        .child(
                                                            div()
                                                                .text_size(crate::theme::fs(10.5))
                                                                .text_color(c(TEXT_MUTED))
                                                                .child(match &st.base_ref {
                                                                    Some(b) => format!(
                                                                        "分支 {} · 基准 {}",
                                                                        st.branch, b
                                                                    ),
                                                                    None => format!(
                                                                        "分支 {} · 动态调整子仓库隔离",
                                                                        st.branch
                                                                    ),
                                                                }),
                                                        ),
                                                )
                                                .child(
                                                    div()
                                                        .flex()
                                                        .flex_col()
                                                        .gap_1()
                                                        .child(
                                                            div()
                                                                .text_size(crate::theme::fs(10.5))
                                                                .font_weight(
                                                                    gpui::FontWeight::MEDIUM,
                                                                )
                                                                .text_color(c(TEXT_SECONDARY))
                                                                .child(format!(
                                                                    "已隔离的子仓库 ({})",
                                                                    st.isolated_repos.len()
                                                                )),
                                                        )
                                                        .children(
                                                            st.isolated_repos.iter().map(|repo| {
                                                                let r = repo.clone();
                                                                let sid_d = sid.clone();
                                                                let weak_d = weak.clone();
                                                                let pop_d = pop.clone();
                                                                let is_busy = busy.as_deref()
                                                                    == Some(repo.as_str());
                                                                div()
                                                                    .px_2p5()
                                                                    .py_1p5()
                                                                    .rounded_lg()
                                                                    .bg(c(BG_PANEL))
                                                                    .flex()
                                                                    .items_center()
                                                                    .justify_between()
                                                                    .gap_2()
                                                                    .child(
                                                                        div()
                                                                            .min_w_0()
                                                                            .flex()
                                                                            .items_center()
                                                                            .gap_2()
                                                                            .child(
                                                                                div()
                                                                                    .size(px(6.0))
                                                                                    .rounded_full()
                                                                                    .bg(c(ACCENT_GREEN)),
                                                                            )
                                                                            .child(
                                                                                div()
                                                                                    .truncate()
                                                                                    .text_xs()
                                                                                    .text_color(c(
                                                                                        TEXT_PRIMARY,
                                                                                    ))
                                                                                    .child(r.clone()),
                                                                            ),
                                                                    )
                                                                    .when(can_demote, |row| {
                                                                        row.child(
                                                                            div()
                                                                                .id(SharedString::from(
                                                                                    format!(
                                                                                        "wt-demote-{r}"
                                                                                    ),
                                                                                ))
                                                                                .px_2()
                                                                                .py(px(2.0))
                                                                                .rounded_md()
                                                                                .cursor_pointer()
                                                                                .hover(|s| {
                                                                                    s.bg(c(BG_HOVER))
                                                                                })
                                                                                .text_size(
                                                                                    crate::theme::fs(
                                                                                        10.5,
                                                                                    ),
                                                                                )
                                                                                .text_color(c(
                                                                                    TEXT_MUTED,
                                                                                ))
                                                                                .on_click(
                                                                                    move |_,
                                                                                          window,
                                                                                          cx| {
                                                                                        pop_d.update(
                                                                                            cx,
                                                                                            |p, cx| {
                                                                                                p.dismiss(
                                                                                                    window,
                                                                                                    cx,
                                                                                                );
                                                                                            },
                                                                                        );
                                                                                        let _ = weak_d.update(
                                                                                            cx,
                                                                                            |app, cx| {
                                                                                                app.demote_worktree_repo(
                                                                                                    sid_d.clone(),
                                                                                                    r.clone(),
                                                                                                    cx,
                                                                                                );
                                                                                            },
                                                                                        );
                                                                                    },
                                                                                )
                                                                                .child(if is_busy {
                                                                                    "处理中…"
                                                                                } else {
                                                                                    "移回软链"
                                                                                }),
                                                                        )
                                                                    })
                                                            }),
                                                        ),
                                                )
                                                .when(!st.available_repos.is_empty(), |col| {
                                                    col.child(
                                                        div()
                                                            .h(px(1.0))
                                                            .w_full()
                                                            .bg(c(BORDER_SUBTLE)),
                                                    )
                                                    .child(
                                                        div()
                                                            .flex()
                                                            .items_center()
                                                            .justify_between()
                                                            .child(
                                                                div()
                                                                    .text_size(crate::theme::fs(
                                                                        10.5,
                                                                    ))
                                                                    .font_weight(
                                                                        gpui::FontWeight::MEDIUM,
                                                                    )
                                                                    .text_color(c(TEXT_SECONDARY))
                                                                    .child(format!(
                                                                        "可额外纳入的子仓库 ({})",
                                                                        st.available_repos.len()
                                                                    )),
                                                            )
                                                            .child(
                                                                div()
                                                                    .id("wt-pop-fetch-toggle")
                                                                    .cursor_pointer()
                                                                    .text_size(crate::theme::fs(
                                                                        10.5,
                                                                    ))
                                                                    .text_color(if wt_fetch_on {
                                                                        c(ACCENT_BLUE)
                                                                    } else {
                                                                        c(TEXT_MUTED)
                                                                    })
                                                                    .on_click(
                                                                        move |_, _, cx| {
                                                                            let _ = weak_fetch
                                                                                .update(
                                                                                    cx,
                                                                                    |app, cx| {
                                                                                        app.worktree_fetch_remote = !app.worktree_fetch_remote;
                                                                                        cx.notify();
                                                                                    },
                                                                                );
                                                                        },
                                                                    )
                                                                    .child(if wt_fetch_on {
                                                                        "✓ 纳入前 fetch"
                                                                    } else {
                                                                        "纳入前 fetch"
                                                                    }),
                                                            ),
                                                    )
                                                    .child(
                                                        div()
                                                            .id("wt-available-repos-scroll")
                                                            .max_h(px(180.0))
                                                            .overflow_y_scroll()
                                                            .flex()
                                                            .flex_col()
                                                            .gap_1()
                                                            .children(
                                                                st.available_repos.iter().map(
                                                                    |repo| {
                                                                        let r = repo.clone();
                                                                        let sid_p = sid.clone();
                                                                        let weak_p = weak.clone();
                                                                        let pop_p = pop.clone();
                                                                        let is_busy = busy.as_deref()
                                                                            == Some(repo.as_str());
                                                                        div()
                                                                            .px_2p5()
                                                                            .py_1p5()
                                                                            .rounded_lg()
                                                                            .bg(c(BG_PANEL))
                                                                            .flex()
                                                                            .items_center()
                                                                            .justify_between()
                                                                            .gap_2()
                                                                            .child(
                                                                                div()
                                                                                    .min_w_0()
                                                                                    .flex()
                                                                                    .items_center()
                                                                                    .gap_2()
                                                                                    .child(
                                                                                        icon(
                                                                                            IconName::Link2,
                                                                                            11.5,
                                                                                        )
                                                                                        .text_color(
                                                                                            c(TEXT_MUTED),
                                                                                        ),
                                                                                    )
                                                                                    .child(
                                                                                        div()
                                                                                            .truncate()
                                                                                            .text_xs()
                                                                                            .text_color(c(
                                                                                                TEXT_SECONDARY,
                                                                                            ))
                                                                                            .child(r.clone()),
                                                                                    ),
                                                                            )
                                                                            .child(
                                                                                div()
                                                                                    .id(SharedString::from(
                                                                                        format!(
                                                                                            "wt-promote-{r}"
                                                                                        ),
                                                                                    ))
                                                                                    .px_2()
                                                                                    .py(px(2.0))
                                                                                    .rounded_md()
                                                                                    .cursor_pointer()
                                                                                    .bg(c(crate::theme::ACCENT_BLUE_BG))
                                                                                    .hover(|s| {
                                                                                        s.bg(c(BG_HOVER))
                                                                                    })
                                                                                    .text_size(
                                                                                        crate::theme::fs(
                                                                                            10.5,
                                                                                        ),
                                                                                    )
                                                                                    .font_weight(
                                                                                        gpui::FontWeight::MEDIUM,
                                                                                    )
                                                                                    .text_color(c(
                                                                                        0x97C4FF,
                                                                                    ))
                                                                                    .on_click(
                                                                                        move |_,
                                                                                              window,
                                                                                              cx| {
                                                                                            pop_p.update(
                                                                                                cx,
                                                                                                |p, cx| {
                                                                                                    p.dismiss(
                                                                                                        window,
                                                                                                        cx,
                                                                                                    );
                                                                                                },
                                                                                            );
                                                                                            let _ = weak_p.update(
                                                                                                cx,
                                                                                                |app, cx| {
                                                                                                    app.promote_worktree_repo(
                                                                                                        sid_p.clone(),
                                                                                                        r.clone(),
                                                                                                        cx,
                                                                                                    );
                                                                                                },
                                                                                            );
                                                                                        },
                                                                                    )
                                                                                    .child(if is_busy {
                                                                                        "纳入中…"
                                                                                    } else {
                                                                                        "+ 纳入隔离"
                                                                                    }),
                                                                            )
                                                                    },
                                                                ),
                                                            ),
                                                    )
                                                })
                                        })
                                        .into_any_element()
                                } else {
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
                                        .child(env_tag)
                                        .into_any_element()
                                })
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
                        .child(
                            div()
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .child(
                                    Button::new("subbar-open-in-code")
                                        .xsmall()
                                        .ghost()
                                        .icon(IconName::FolderOpen)
                                        .label("打开工作区")
                                        .tooltip(if let Some(br) = wt_branch_label {
                                            format!("在工作区中打开当前 Worktree（{br}）")
                                        } else {
                                            "在工作区中打开当前目录".to_owned()
                                        })
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.open_session_in_code(
                                                &sid_open_code,
                                                None,
                                                window,
                                                cx,
                                            );
                                        })),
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
                                            .label(if enabled {
                                                "连接 / 原会话续接"
                                            } else {
                                                "已停用 · 前往设置"
                                            }),
                                    )
                                }),
                        ),
                )
            })
            .child(
                // Virtualized conversation canvas (`gpui::list`) + native vertical scrollbar + floating scroll-to-bottom button
                div()
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .child(
                        list(self.timeline_list_state.clone(), move |ix, _window, cx| {
                            let Some(block) = blocks_for_list.get(ix) else {
                                return div().into_any_element();
                            };
                            let total = blocks_for_list.len();
                            let snap_ref = &snap_for_list;
                            let content = app_entity.update(cx, |this, cx| {
                                this.render_timeline_block(
                                    timeline::TimelineBlockContext {
                                        block_ix: ix,
                                        session_id: &snap_ref.record.id,
                                        cwd: &snap_ref.record.cwd,
                                        env: &env_for_list,
                                    },
                                    &snap_ref.timeline,
                                    block,
                                    cx,
                                )
                            });
                            div()
                                .w_full()
                                .min_w_0()
                                .overflow_x_hidden()
                                .when(embedded_in_code, |d| d.px_3())
                                .when(!embedded_in_code, |d| d.px_5())
                                .pt(if ix == 0 { px(16.0) } else { px(0.0) })
                                .pb(if ix + 1 == total { px(28.0) } else { px(18.0) })
                                .flex()
                                .justify_center()
                                .child(
                                    div()
                                        .w_full()
                                        .min_w_0()
                                        .max_w(gpui::rems(56.0))
                                        .overflow_x_hidden()
                                        .child(content),
                                )
                                .into_any_element()
                        })
                        .size_full(),
                    )
                    // Mount scrollbar AFTER list viewport so overlay paints & receives drags on top
                    .vertical_scrollbar(&self.timeline_list_state)
                    .when(show_scroll_to_bottom && slash_suggestions_empty, |d| {
                        // Align right-flush with the 860px content column & composer card
                        d.child(
                            div()
                                .absolute()
                                .bottom(px(12.0))
                                .left_0()
                                .right_0()
                                .when(embedded_in_code, |d| d.px_3())
                                .when(!embedded_in_code, |d| d.px_5())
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
            .child({
                let composer_ctx = if self.domain == DomainTab::Vault {
                    composer::ComposerContext::Wiki {
                        mode: self.wiki_composer_mode,
                        raw_count: self.vault.read(cx).raw_doc_count(),
                    }
                } else {
                    composer::ComposerContext::Standard
                };
                self.render_composer_area(
                    &snap_rc,
                    is_running,
                    running_status_text,
                    slash_suggestions,
                    composer_ctx,
                    embedded_in_code,
                    cx,
                )
            })
    }
}

pub(super) fn popover_shadow() -> Vec<BoxShadow> {
    crate::ui::popover_shadow()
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
        assert_eq!(parsed.questions.len(), 1);
        assert!(parsed.questions[0].prompt.contains("请确认要推送的镜像地址"));
        assert_eq!(parsed.questions[0].options.len(), 3);
        assert!(parsed.questions[0].options[0].recommended);
        assert_eq!(parsed.questions[0].options[0].number, 1);
        assert!(
            parsed.questions[0].options[0]
                .label
                .starts_with("registry.example.com/library/app:0.1.0")
        );
        assert!(!parsed.questions[0].options[1].recommended);
        assert_eq!(parsed.questions[0].options[2].number, 3);

        // Multi-question ask_question prompt must parse EVERY question instead of only the last one.
        let multi = "\
知识库首版（MVP）包含哪些条目类型？

- [1] (Recommended) 4 种全带：凭证 + 命令 + 笔记 + 常用链接
- [2] 只做 3 种：凭证 + 命令 + 笔记

密码/凭证的加密与解锁方式偏好？

- [1] (Recommended) 本机系统加密静默读取
- [2] 增加主密码解锁

将凭证引用给 AI Agent 时，聊天界面如何展示？

- [1] (Recommended) 聊天记录脱敏展示
- [2] 按普通文本明文插入

敲定以上选项后的下一步？

- [1] (Recommended) 确认后直接开始分步实现
- [2] 先输出详细设计方案";

        let multi_parsed = super::timeline::parse_interactive_choices(multi)
            .expect("should parse all 4 ask_question blocks");
        assert!(multi_parsed.preamble.is_empty());
        assert_eq!(multi_parsed.questions.len(), 4);
        assert!(multi_parsed.questions[0].prompt.contains("条目类型"));
        assert!(multi_parsed.questions[1].prompt.contains("加密与解锁"));
        assert!(multi_parsed.questions[2].prompt.contains("聊天界面"));
        assert!(multi_parsed.questions[3].prompt.contains("下一步"));
        for q in &multi_parsed.questions {
            assert_eq!(q.options.len(), 2);
            assert!(q.options[0].recommended);
        }

        // Regular numbered weekly summary without question/bracket format must stay plain Markdown.
        let report = "本周主要完成了以下事项：\n\n1. 修复数据库连接超时\n2. 优化构建缓存";
        assert!(super::timeline::parse_interactive_choices(report).is_none());
    }

    #[test]
    fn diff_timeline_blocks_updates_incrementally_without_resetting() {
        use super::{TimelineListDiff, diff_timeline_blocks};

        // Identical fingerprints -> zero mutations.
        assert_eq!(
            diff_timeline_blocks(&[10, 20, 30], &[10, 20, 30]),
            TimelineListDiff {
                splice: None,
                remeasure: None,
            }
        );

        // Streaming update in the last block -> remeasure only that block.
        assert_eq!(
            diff_timeline_blocks(&[10, 20, 30], &[10, 20, 31]),
            TimelineListDiff {
                splice: None,
                remeasure: Some(2..3),
            }
        );

        // ActivityRun behind a trailing RunningStatus changed -> remeasure the ActivityRun too.
        assert_eq!(
            diff_timeline_blocks(&[10, 20, 99], &[10, 21, 99]),
            TimelineListDiff {
                splice: None,
                remeasure: Some(1..2),
            }
        );

        // New block appended while previous tail also changed (e.g. RunningStatus shifted right).
        assert_eq!(
            diff_timeline_blocks(&[10, 99], &[10, 20, 99]),
            TimelineListDiff {
                splice: Some((2..2, 1)),
                remeasure: Some(1..2),
            }
        );

        // Trailing RunningStatus removed (e.g. Connecting -> Idle or Running -> Idle):
        // must splice away only the removed tail index so upward scroll position is preserved.
        assert_eq!(
            diff_timeline_blocks(&[10, 20, 30, 99], &[10, 20, 30]),
            TimelineListDiff {
                splice: Some((3..4, 0)),
                remeasure: None,
            }
        );

        // Trailing RunningStatus removed AND previous block updated (e.g. interactive choices unlocked).
        assert_eq!(
            diff_timeline_blocks(&[10, 20, 30, 99], &[10, 20, 31]),
            TimelineListDiff {
                splice: Some((3..4, 0)),
                remeasure: Some(2..3),
            }
        );
    }

    #[test]
    fn running_status_stays_visible_while_waiting_on_background_subagents_or_streaming() {
        use super::derive_running_status_text;
        use aio_workbench::SessionStatus;

        let mut subagent_tc = sample_tool("tool", "completed");
        subagent_tc = match subagent_tc {
            TimelineItem::ToolCall(mut tc) => {
                tc.raw_output = Some("Created the following subagent:\n{\"conversationId\":\"abc\"}".into());
                TimelineItem::ToolCall(tc)
            }
            other => other,
        };

        let timeline = vec![
            TimelineItem::UserMessage {
                id: "u1".into(),
                text: "先做深度调研".into(),
                image_paths: Vec::new(),
                vault_refs: Vec::new(),
            },
            subagent_tc.clone(),
            subagent_tc.clone(),
            subagent_tc.clone(),
            subagent_tc,
            TimelineItem::AssistantMessage {
                id: "a1".into(),
                text: "已启动 4 个并行深度调研分支...".into(),
                agent_kind: None,
            },
        ];

        assert_eq!(
            derive_running_status_text(SessionStatus::Running, &timeline).as_deref(),
            Some("后台子任务执行中 · 4 个子代理...")
        );
        assert_eq!(
            derive_running_status_text(SessionStatus::Idle, &timeline),
            None
        );

        let streaming = vec![
            TimelineItem::UserMessage {
                id: "u2".into(),
                text: "hi".into(),
                image_paths: Vec::new(),
                vault_refs: Vec::new(),
            },
            TimelineItem::AssistantMessage {
                id: "a2".into(),
                text: "正在分析...".into(),
                agent_kind: None,
            },
        ];
        assert_eq!(
            derive_running_status_text(SessionStatus::Running, &streaming).as_deref(),
            Some("回复生成中...")
        );
    }
}

fn is_subagent_tool(tc: &aio_agent::ToolCallState) -> bool {
    let name_lower = tc.name.to_ascii_lowercase();
    if name_lower.contains("subagent")
        || name_lower.contains("swarm")
        || name_lower.contains("workflow")
    {
        return true;
    }
    if tc.title.as_deref().is_some_and(|t| {
        let lower = t.to_ascii_lowercase();
        lower.contains("subagent") || lower.contains("workflow") || t.contains("子代理")
    }) {
        return true;
    }
    tc.raw_output
        .as_deref()
        .is_some_and(|out| out.contains("Created the following subagent"))
}

fn is_background_task_tool(tc: &aio_agent::ToolCallState) -> bool {
    tc.raw_output.as_deref().is_some_and(|out| {
        out.contains("running as a background task") || out.contains("running in the background")
    })
}

/// Derives the live tail status pill text whenever a session is actively executing.
/// Always returns `Some(...)` while `Connecting`, `WaitingPermission`, or `Running` so
/// waiting on background subagents / async commands after an interim message never looks idle.
fn derive_running_status_text(
    status: SessionStatus,
    timeline: &[TimelineItem],
) -> Option<String> {
    match status {
        SessionStatus::Connecting => Some("连接中...".to_string()),
        SessionStatus::WaitingPermission => Some("等待审批...".to_string()),
        SessionStatus::Running => {
            if let Some(TimelineItem::SystemNotice { message, .. }) = timeline.last() {
                if message.contains("自动生成交接摘要") {
                    return Some("正在生成交接摘要...".to_string());
                }
                if message.contains("正在提炼引用会话") {
                    return Some("正在提炼引用会话...".to_string());
                }
            }
            let turn_start = timeline
                .iter()
                .rposition(|item| matches!(item, TimelineItem::UserMessage { .. }))
                .map_or(0, |ix| ix + 1);
            let current_turn = &timeline[turn_start..];

            if let Some(active_tool) = current_turn.iter().rev().find_map(|item| match item {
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
            }) {
                return Some(active_tool);
            }

            let has_tail_reply = matches!(
                current_turn.last(),
                Some(TimelineItem::AssistantMessage { text, .. }) if !text.trim().is_empty()
            );
            if has_tail_reply {
                let subagent_count = current_turn
                    .iter()
                    .filter(|item| matches!(item, TimelineItem::ToolCall(tc) if is_subagent_tool(tc)))
                    .count();
                if subagent_count > 1 {
                    return Some(format!("后台子任务执行中 · {subagent_count} 个子代理..."));
                }
                if subagent_count == 1 {
                    return Some("后台子任务执行中...".to_string());
                }
                let has_bg_task = current_turn.iter().any(
                    |item| matches!(item, TimelineItem::ToolCall(tc) if is_background_task_tool(tc)),
                );
                if has_bg_task {
                    return Some("后台任务执行中...".to_string());
                }
                return Some("回复生成中...".to_string());
            }

            Some("思考中...".to_string())
        }
        SessionStatus::Idle | SessionStatus::Interrupted | SessionStatus::Error => None,
    }
}

const TIMELINE_ESTIMATED_BLOCK_HEIGHT: f32 = 120.0;

#[derive(Debug, Clone, PartialEq, Eq)]
struct TimelineListDiff {
    splice: Option<(std::ops::Range<usize>, usize)>,
    remeasure: Option<std::ops::Range<usize>>,
}

fn diff_timeline_blocks(old: &[u64], new: &[u64]) -> TimelineListDiff {
    let common_prefix = old.iter().zip(new.iter()).take_while(|(a, b)| a == b).count();
    if old.len() == new.len() {
        if common_prefix == new.len() {
            return TimelineListDiff {
                splice: None,
                remeasure: None,
            };
        }
        let last_diff = (common_prefix..new.len())
            .rev()
            .find(|&i| old[i] != new[i])
            .unwrap_or(common_prefix);
        TimelineListDiff {
            splice: None,
            remeasure: Some(common_prefix..last_diff + 1),
        }
    } else if new.len() > old.len() {
        TimelineListDiff {
            splice: Some((old.len()..old.len(), new.len() - old.len())),
            remeasure: (common_prefix < old.len()).then_some(common_prefix..old.len()),
        }
    } else {
        TimelineListDiff {
            splice: Some((new.len()..old.len(), 0)),
            remeasure: (common_prefix < new.len()).then_some(common_prefix..new.len()),
        }
    }
}

fn fingerprint_timeline_item(item: &TimelineItem, hasher: &mut std::collections::hash_map::DefaultHasher) {
    use std::hash::Hash as _;
    match item {
        TimelineItem::UserMessage {
            text,
            image_paths,
            vault_refs,
            ..
        } => {
            1u8.hash(hasher);
            text.len().hash(hasher);
            image_paths.len().hash(hasher);
            vault_refs.len().hash(hasher);
        }
        TimelineItem::AssistantMessage { text, .. } => {
            2u8.hash(hasher);
            text.len().hash(hasher);
        }
        TimelineItem::Thought { id, text } => {
            3u8.hash(hasher);
            id.hash(hasher);
            text.len().hash(hasher);
        }
        TimelineItem::ToolCall(tc) => {
            4u8.hash(hasher);
            tc.tool_call_id.hash(hasher);
            tc.status.hash(hasher);
            tc.title.as_ref().map(String::len).hash(hasher);
            tc.raw_output.as_ref().map(String::len).hash(hasher);
            tc.diff_preview.as_ref().map(String::len).hash(hasher);
            tc.locations.len().hash(hasher);
        }
        TimelineItem::Permission {
            request,
            resolved_option,
        } => {
            5u8.hash(hasher);
            request.request_id.hash(hasher);
            resolved_option.hash(hasher);
        }
        TimelineItem::SystemNotice { level, message, .. } => {
            6u8.hash(hasher);
            std::mem::discriminant(level).hash(hasher);
            message.len().hash(hasher);
        }
        TimelineItem::AgentSwitched {
            from,
            to,
            inherited_turns,
        } => {
            7u8.hash(hasher);
            std::mem::discriminant(from).hash(hasher);
            std::mem::discriminant(to).hash(hasher);
            inherited_turns.hash(hasher);
        }
    }
}

fn fingerprint_timeline_block(
    block: &timeline::TimelineBlock,
    timeline: &[TimelineItem],
) -> u64 {
    use std::hash::{Hash as _, Hasher as _};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    match block {
        timeline::TimelineBlock::ActivityRun {
            block_start,
            block_end,
            collapsed_len,
        } => {
            1u8.hash(&mut hasher);
            block_start.hash(&mut hasher);
            block_end.hash(&mut hasher);
            collapsed_len.hash(&mut hasher);
            for item in &timeline[*block_start..*block_end] {
                fingerprint_timeline_item(item, &mut hasher);
            }
        }
        timeline::TimelineBlock::SingleItem {
            idx,
            allow_interactive_choices,
            is_streaming,
        } => {
            2u8.hash(&mut hasher);
            idx.hash(&mut hasher);
            allow_interactive_choices.hash(&mut hasher);
            is_streaming.hash(&mut hasher);
            if let Some(item) = timeline.get(*idx) {
                fingerprint_timeline_item(item, &mut hasher);
            }
        }
    }
    hasher.finish()
}
