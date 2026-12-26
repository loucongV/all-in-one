use std::sync::Arc;

use aio_agent::AgentKind;
use aio_workbench::{SessionStatus, WIKI_PROJECT_ID};
use gpui::{
    Anchor, Context, InteractiveElement, IntoElement, MouseButton, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder as _, px,
};
use gpui_component::Sizable as _;
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::popover::Popover;

use crate::app_view::{AioApp, DomainTab};
use crate::theme::{
    ACCENT_BLUE, ACCENT_RED_BG, BG_ACTIVE, BG_CANVAS, BG_CARD, BG_HOVER, BG_PANEL,
    BORDER_STRONG, BORDER_SUBTLE, IconName, SUBBAR_HEIGHT, TEXT_MUTED, TEXT_PRIMARY,
    TEXT_SECONDARY, action_button, agent_icon, c, icon, primary_button, status_color, tip,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentSplitHost {
    Code,
    Terminal,
}

#[derive(Clone, Copy)]
struct SplitHostIds {
    popover: &'static str,
    trigger: &'static str,
    list: &'static str,
    item_prefix: &'static str,
    new_in_popover: &'static str,
    reconnect: &'static str,
    header_new: &'static str,
    header_expand: &'static str,
    header_close: &'static str,
}

impl AgentSplitHost {
    const fn ids(self) -> SplitHostIds {
        match self {
            Self::Code => SplitHostIds {
                popover: "code-agent-session-popover",
                trigger: "code-agent-session-trigger",
                list: "code-agent-session-list",
                item_prefix: "code-split-sess-",
                new_in_popover: "code-split-new-session",
                reconnect: "code-split-reconnect",
                header_new: "code-split-header-new",
                header_expand: "code-split-header-expand",
                header_close: "code-split-header-close",
            },
            Self::Terminal => SplitHostIds {
                popover: "term-agent-session-popover",
                trigger: "term-agent-session-trigger",
                list: "term-agent-session-list",
                item_prefix: "term-split-sess-",
                new_in_popover: "term-split-new-session",
                reconnect: "term-split-reconnect",
                header_new: "term-split-header-new",
                header_expand: "term-split-header-expand",
                header_close: "term-split-header-close",
            },
        }
    }
}

fn render_split_session_trigger(
    trigger_id: &'static str,
    width: f32,
    height: f32,
    status: Option<SessionStatus>,
    title: String,
    agent_kind: Option<AgentKind>,
) -> Button {
    Button::new(trigger_id)
        .ghost()
        .xsmall()
        .compact()
        .max_w(px(width))
        .h(px(height))
        .px_2()
        .rounded(px(crate::theme::RADIUS_MD))
        .child(
            div()
                .min_w_0()
                .flex()
                .items_center()
                .gap_2()
                .child(match status {
                    Some(st) => div()
                        .flex_shrink_0()
                        .w(px(7.0))
                        .h(px(7.0))
                        .rounded_full()
                        .bg(status_color(st))
                        .into_any_element(),
                    None => icon(IconName::Sparkles, 14.0)
                        .text_color(c(ACCENT_BLUE))
                        .into_any_element(),
                })
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(crate::theme::text_ui())
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(c(TEXT_PRIMARY))
                        .child(title),
                )
                .when_some(agent_kind, |d, kind| {
                    d.child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(agent_icon(kind, 12.0)),
                    )
                })
                .child(icon(IconName::ChevronDown, 12.0).text_color(c(TEXT_MUTED))),
        )
}

fn render_split_reconnect_button(
    id: &'static str,
    sid: String,
    enabled: bool,
    cx: &mut Context<AioApp>,
) -> impl IntoElement {
    crate::ui::reconnect_tag(id, enabled).on_click(cx.listener(move |this, _, window, cx| {
        if enabled {
            this.connect_session(sid.clone(), cx);
        } else {
            this.open_settings(window, cx);
        }
    }))
}

impl AioApp {
    pub fn render_wiki_agent_split_pane(
        &self,
        width: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let header_meta = self.selected_session_id.as_deref().and_then(|sid| {
            self.service.with_session(sid, |s| {
                (s.record.project_id == WIKI_PROJECT_ID).then(|| {
                    (
                        s.record.id.clone(),
                        s.record.title.clone(),
                        s.record.status,
                        s.record.agent_kind,
                        s.connected,
                    )
                })
            })
            .flatten()
        });
        let has_active_wiki_session = header_meta.is_some();
        let active_sid = header_meta.as_ref().map(|m| m.0.clone());
        let header_title = header_meta
            .as_ref()
            .map(|m| m.1.clone())
            .unwrap_or_else(|| "AI 知识库助手".to_string());
        let header_status = header_meta.as_ref().map(|m| m.2);
        let header_agent = header_meta.as_ref().map(|m| m.3);
        let needs_reconnect = header_meta
            .as_ref()
            .is_some_and(|m| super::session_needs_reconnect(m.4, m.2));
        let enabled = header_agent.is_none_or(|kind| self.service.is_agent_enabled(kind));
        let sid_reconnect = active_sid.clone();

        let service_for_pop = Arc::clone(&self.service);
        let weak_app = cx.entity().downgrade();
        let trigger_width = (width - 110.0).clamp(150.0, 320.0);
        let popover_width = trigger_width.max(280.0);

        div()
            .w(px(width))
            .flex_shrink_0()
            .h_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(
                // Aligned pixel-for-pixel with Code & Terminal AI split headers
                div()
                    .h(px(SUBBAR_HEIGHT))
                    .w_full()
                    .flex_shrink_0()
                    .px_3()
                    .border_b_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        Popover::new("wiki-agent-session-popover")
                            .anchor(Anchor::TopLeft)
                            .appearance(false)
                            .trigger(render_split_session_trigger(
                                "wiki-agent-session-trigger",
                                trigger_width,
                                28.0,
                                header_status,
                                header_title,
                                header_agent,
                            ))
                            .content(move |_, _, cx| {
                                let pop = cx.entity();
                                // 仅在弹窗展开时拉取会话列表与 Agent 开关，关闭状态下每帧零查询。
                                let sessions_list: Vec<_> = service_for_pop
                                    .list_sessions(Some(WIKI_PROJECT_ID))
                                    .into_iter()
                                    .filter(|s| !s.archived)
                                    .collect();
                                let agent_settings = service_for_pop.agent_settings();
                                let agents: Vec<(AgentKind, bool)> = AgentKind::ALL
                                    .into_iter()
                                    .map(|k| (k, agent_settings.is_enabled(k)))
                                    .collect();
                                let active_id = active_sid.clone();
                                let weak = weak_app.clone();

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
                                                        .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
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
                                                                            .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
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
                                                                                    .text_size(crate::theme::text_micro())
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
                                                            .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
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
                                                        .text_size(crate::theme::text_caption())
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
                                    d.child(render_split_reconnect_button(
                                        "wiki-split-reconnect",
                                        sid,
                                        enabled,
                                        cx,
                                    ))
                                },
                            )
                            .child(
                                crate::ui::toolbar_group()
                                    .child(
                                        crate::ui::toolbar_group_item(
                                            "wiki-split-header-new",
                                            false,
                                        )
                                        .w(px(26.0))
                                        .tooltip(tip("新建知识库会话"))
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.create_wiki_session(header_agent, window, cx);
                                        }))
                                        .child(icon(IconName::MessageSquarePlus, 14.0)),
                                    )
                                    .child(crate::ui::toolbar_group_divider())
                                    .child(
                                        crate::ui::toolbar_group_item(
                                            "wiki-split-header-close",
                                            false,
                                        )
                                        .w(px(26.0))
                                        .tooltip(tip("收起 AI 知识库助手"))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.set_wiki_ai_open(false, cx);
                                        }))
                                        .child(icon(IconName::X, 14.0)),
                                    ),
                            ),
                    ),
            )
            .child(if has_active_wiki_session {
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
                            .text_size(crate::theme::text_ui()).line_height(crate::theme::lh_ui())
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(c(TEXT_PRIMARY))
                            .child("启用 AI 知识库助手"),
                    )
                    .child(
                        div()
                            .text_center()
                            .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                            .text_color(c(TEXT_MUTED))
                            .child("请先在设置中启用至少一个 Agent，或点击下方新建知识库会话。"),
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
        self.render_agent_split_pane(AgentSplitHost::Code, width, cx)
    }

    pub fn render_terminal_agent_split_pane(
        &self,
        width: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        self.render_agent_split_pane(AgentSplitHost::Terminal, width, cx)
    }

    pub fn render_agent_split_pane(
        &self,
        host: AgentSplitHost,
        width: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let awaiting_session =
            host == AgentSplitHost::Code && self.code_split_awaiting_session;
        let header_meta = (!awaiting_session)
            .then(|| {
                self.selected_session_id.as_deref().and_then(|sid| {
                    self.service.with_session(sid, |s| {
                        (
                            s.record.id.clone(),
                            s.record.title.clone(),
                            s.record.status,
                            s.record.agent_kind,
                            s.connected,
                            s.record.project_id.clone(),
                            s.record.cwd.clone(),
                            s.record.worktree_branch.is_some(),
                        )
                    })
                })
            })
            .flatten();
        let has_active_session = header_meta.is_some();
        let active_sid = self.selected_session_id.clone();

        let header_title = header_meta
            .as_ref()
            .map(|m| m.1.clone())
            .unwrap_or_else(|| "选择或新建会话".to_string());
        let header_status = header_meta.as_ref().map(|m| m.2);
        let header_agent = header_meta.as_ref().map(|m| m.3);
        let needs_reconnect = header_meta
            .as_ref()
            .is_some_and(|m| super::session_needs_reconnect(m.4, m.2));
        let enabled = header_agent.is_none_or(|kind| self.service.is_agent_enabled(kind));
        let sid_reconnect = header_meta.as_ref().map(|m| m.0.clone());

        let service_for_pop = Arc::clone(&self.service);
        let weak_app = cx.entity().downgrade();
        let trigger_width = (width - 134.0).clamp(150.0, 320.0);
        let popover_width = trigger_width.max(280.0);
        let ids = host.ids();

        div()
            .w(px(width))
            .flex_shrink_0()
            .h_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(
                // Aligned pixel-for-pixel with the host workspace's 40px SUBBAR_HEIGHT inside the unified island
                div()
                    .h(px(SUBBAR_HEIGHT))
                    .w_full()
                    .flex_shrink_0()
                    .px_3()
                    .border_b_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        Popover::new(ids.popover)
                            .anchor(Anchor::TopLeft)
                            .appearance(false)
                            .trigger(render_split_session_trigger(
                                ids.trigger,
                                trigger_width,
                                28.0,
                                header_status,
                                header_title,
                                header_agent,
                            ))
                            .content(move |_, _, cx| {
                                let pop = cx.entity();
                                // 仅在下拉展开时查项目/会话列表，关闭时每帧零扫描。
                                let matching_pid = if host == AgentSplitHost::Code {
                                    weak_app.upgrade().and_then(|app| {
                                        app.read(cx).matching_project_id_for_code_workspace(cx)
                                    })
                                } else {
                                    None
                                };
                                let project_names: std::collections::HashMap<String, String> =
                                    service_for_pop
                                        .list_projects()
                                        .into_iter()
                                        .map(|p| (p.id, p.name))
                                        .collect();
                                let all_sessions: Vec<_> = service_for_pop
                                    .list_sessions(None)
                                    .into_iter()
                                    .filter(|s| !s.archived)
                                    .collect();
                                let (matching_sessions, other_sessions): (Vec<_>, Vec<_>) =
                                    all_sessions.into_iter().partition(|s| {
                                        matching_pid.as_deref() == Some(s.project_id.as_str())
                                    });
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
                                                        "{}{}",
                                                        ids.item_prefix,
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
                                                                            .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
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
                                                                                    .text_size(crate::theme::text_micro())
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
                                                    .text_size(crate::theme::text_micro())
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
                                            .id(ids.list)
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
                                                        .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                                                        .text_color(c(TEXT_MUTED))
                                                        .child("暂无活跃会话，请点击下方新建"),
                                                )
                                            }),
                                    )
                                    .child(div().h(px(1.0)).w_full().bg(c(BORDER_SUBTLE)))
                                    .child(
                                        div()
                                            .id(ids.new_in_popover)
                                            .w_full()
                                            .px_2p5()
                                            .py_1p5()
                                            .rounded_lg()
                                            .cursor_pointer()
                                            .hover(|s| s.bg(c(BG_HOVER)))
                                            .flex()
                                            .items_center()
                                            .gap_2()
                                            .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                                            .font_weight(gpui::FontWeight::MEDIUM)
                                            .text_color(c(ACCENT_BLUE))
                                            .on_click(move |_, window, cx| {
                                                pop_new.update(cx, |st, cx| {
                                                    st.dismiss(window, cx);
                                                });
                                                let _ = app_new.update(cx, |app, cx| {
                                                    match host {
                                                        AgentSplitHost::Code => {
                                                            app.open_new_session_modal_for_code_split(
                                                                window, cx,
                                                            );
                                                        }
                                                        AgentSplitHost::Terminal => {
                                                            app.open_new_session_modal_for_terminal_split(
                                                                window, cx,
                                                            );
                                                        }
                                                    }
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
                                (host == AgentSplitHost::Code)
                                    .then(|| {
                                        header_meta.as_ref().and_then(|meta| {
                                            let proj_env = self
                                                .service
                                                .get_project(&meta.5)
                                                .map(|p| p.env)
                                                .unwrap_or(aio_platform::ExecutionEnv::Local);
                                            let sess_host = proj_env.to_host_path(&meta.6);
                                            let sess_host_str =
                                                sess_host.to_string_lossy().into_owned();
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
                                            (!matches_active_ws).then(|| (meta.0.clone(), meta.7))
                                        })
                                    })
                                    .flatten(),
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
                                    d.child(render_split_reconnect_button(
                                        ids.reconnect,
                                        sid,
                                        enabled,
                                        cx,
                                    ))
                                },
                            )
                            .child(
                                crate::ui::toolbar_group()
                                    .child(
                                        crate::ui::toolbar_group_item(ids.header_new, false)
                                            .w(px(26.0))
                                            .tooltip(tip("新建会话"))
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                match host {
                                                    AgentSplitHost::Code => {
                                                        this.open_new_session_modal_for_code_split(
                                                            window, cx,
                                                        );
                                                    }
                                                    AgentSplitHost::Terminal => {
                                                        this.open_new_session_modal_for_terminal_split(
                                                            window, cx,
                                                        );
                                                    }
                                                }
                                            }))
                                            .child(icon(IconName::MessageSquarePlus, 14.0)),
                                    )
                                    .child(crate::ui::toolbar_group_divider())
                                    .child(
                                        crate::ui::toolbar_group_item(ids.header_expand, false)
                                            .w(px(26.0))
                                            .tooltip(tip("切换到完整智能体视图"))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.domain = DomainTab::Agent;
                                                cx.notify();
                                            }))
                                            .child(icon(IconName::Maximize2, 14.0)),
                                    )
                                    .child(crate::ui::toolbar_group_divider())
                                    .child(
                                        crate::ui::toolbar_group_item(ids.header_close, false)
                                            .w(px(26.0))
                                            .tooltip(tip("收起对话分屏 (Alt+7)"))
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                match host {
                                                    AgentSplitHost::Code => {
                                                        this.toggle_code_agent_split(window, cx);
                                                    }
                                                    AgentSplitHost::Terminal => {
                                                        this.toggle_terminal_ai_split(window, cx);
                                                    }
                                                }
                                            }))
                                            .child(icon(IconName::Minus, 14.0)),
                                    ),
                            ),
                    ),
            )
            .child(if awaiting_session || !has_active_session {
                self.render_code_split_session_picker(host, cx)
                    .into_any_element()
            } else {
                self.render_agent_stage_inner(true, cx).into_any_element()
            })
    }

    fn render_code_split_session_picker(
        &self,
        host: AgentSplitHost,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let sessions = self.build_code_agent_session_options(cx);
        let (matching, others): (Vec<_>, Vec<_>) = if host == AgentSplitHost::Code {
            sessions.into_iter().partition(|s| s.matches_workspace)
        } else {
            (Vec::new(), sessions)
        };
        let has_refs = host == AgentSplitHost::Code && !self.pending_code_refs.is_empty();

        let render_section = |title: &'static str,
                              items: Vec<super::QuoteSessionItem>,
                              cx: &mut Context<Self>| {
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .px_1()
                        .text_size(crate::theme::text_caption())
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
                                                .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                                                .font_weight(gpui::FontWeight::MEDIUM)
                                                .text_color(c(TEXT_PRIMARY))
                                                .child(sess.title),
                                        )
                                        .child(
                                            div()
                                                .truncate()
                                                .text_size(crate::theme::text_micro())
                                                .text_color(c(TEXT_MUTED))
                                                .child(subtitle),
                                        ),
                                ),
                        )
                        .child(icon(IconName::ChevronRight, 13.0).text_color(c(TEXT_MUTED)))
                }))
        };

        let has_matching = !matching.is_empty();
        let has_others = !others.is_empty();
        let empty = !has_matching && !has_others;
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
                            .text_size(crate::theme::text_ui()).line_height(crate::theme::lh_ui())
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
                            .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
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
                                        .text_size(crate::theme::text_caption())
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
            .when(has_matching, |d| {
                d.child(render_section("当前代码工作区会话", matching, cx))
            })
            .when(has_others, |d| {
                d.child(render_section(
                    if has_matching {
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
                        .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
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
                        .on_click(cx.listener(move |this, _, window, cx| {
                            match host {
                                AgentSplitHost::Code => {
                                    this.open_new_session_modal_for_code_split(window, cx);
                                }
                                AgentSplitHost::Terminal => {
                                    this.open_new_session_modal_for_terminal_split(window, cx);
                                }
                            }
                        })),
                ),
            )
    }
}
