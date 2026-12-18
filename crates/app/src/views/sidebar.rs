use gpui::{
    Context, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder as _, px,
};
use gpui_component::input::Input;

use crate::app_view::AioApp;
use crate::theme::{
    ACCENT_AMBER, ACCENT_AMBER_BG, ACCENT_BLUE, ACCENT_BLUE_BG, ACCENT_RED, BG_ACTIVE, BG_CARD,
    BG_HOVER, BG_PANEL, BORDER_STRONG, BORDER_SUBTLE, IconName, SIDEBAR_WIDTH, TEXT_MUTED,
    TEXT_PRIMARY, TEXT_SECONDARY, c, icon, status_color,
};

impl AioApp {
    pub fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let projects = self.service.list_projects();
        let sessions = self
            .service
            .list_sessions(self.selected_project_id.as_deref());

        div()
            .w(px(SIDEBAR_WIDTH))
            .h_full()
            .bg(c(BG_PANEL))
            .border_r_1()
            .border_color(c(BORDER_SUBTLE))
            .flex()
            .flex_col()
            .child(
                // Projects header
                div()
                    .px_3()
                    .h(px(34.0))
                    .border_b_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(c(TEXT_SECONDARY))
                            .child("工作区项目"),
                    )
                    .child(
                        div()
                            .id("add-project-toggle")
                            .px_1p5()
                            .py_0p5()
                            .rounded_sm()
                            .cursor_pointer()
                            .hover(|s| s.bg(c(BG_HOVER)).text_color(c(TEXT_PRIMARY)))
                            .text_xs()
                            .text_color(c(TEXT_SECONDARY))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.show_add_project = !this.show_add_project;
                                cx.notify();
                            }))
                            .child("+ 添加"),
                    ),
            )
            .when(self.show_add_project, |d| {
                d.child(
                    div()
                        .p_2()
                        .bg(c(BG_CARD))
                        .border_b_1()
                        .border_color(c(BORDER_SUBTLE))
                        .flex()
                        .flex_col()
                        .gap_1p5()
                        .child(Input::new(&self.project_path_input))
                        .child(
                            div()
                                .id("confirm-add-project")
                                .px_2()
                                .py_1()
                                .rounded_sm()
                                .bg(c(ACCENT_BLUE))
                                .cursor_pointer()
                                .text_xs()
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(c(TEXT_PRIMARY))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.confirm_add_project(window, cx);
                                }))
                                .child("确认添加路径"),
                        ),
                )
            })
            .child(
                // Project list
                div()
                    .max_h(px(136.0))
                    .id("project-list-scroll")
                    .overflow_y_scroll()
                    .border_b_1()
                    .border_color(c(BORDER_SUBTLE))
                    .p_1p5()
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .children(projects.into_iter().map(|proj| {
                        let selected = self.selected_project_id.as_deref() == Some(&proj.id);
                        let pid = proj.id.clone();
                        div()
                            .id(SharedString::from(format!("proj-{}", proj.id)))
                            .px_2()
                            .py_1p5()
                            .rounded_md()
                            .cursor_pointer()
                            .bg(if selected { c(BG_ACTIVE) } else { c(BG_PANEL) })
                            .hover(|s| s.bg(c(BG_HOVER)))
                            .flex()
                            .items_center()
                            .justify_between()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.selected_project_id = Some(pid.clone());
                                let next_sid = this
                                    .service
                                    .list_sessions(Some(&pid))
                                    .into_iter()
                                    .next()
                                    .map(|s| s.id);
                                if let Some(sid) = next_sid {
                                    this.select_session(sid, cx);
                                } else {
                                    this.selected_session_id = None;
                                    cx.notify();
                                }
                            }))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .child(
                                        icon(IconName::FolderGit2, 13.0).text_color(if selected {
                                            c(TEXT_PRIMARY)
                                        } else {
                                            c(TEXT_MUTED)
                                        }),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(if selected {
                                                gpui::FontWeight::MEDIUM
                                            } else {
                                                gpui::FontWeight::NORMAL
                                            })
                                            .text_color(if selected {
                                                c(TEXT_PRIMARY)
                                            } else {
                                                c(TEXT_SECONDARY)
                                            })
                                            .child(proj.name),
                                    ),
                            )
                            .child(
                                div()
                                    .px_1()
                                    .rounded_sm()
                                    .bg(c(BG_CARD))
                                    .text_size(px(10.0))
                                    .text_color(c(TEXT_MUTED))
                                    .child(proj.env.label()),
                            )
                    })),
            )
            .child(
                // Sessions header + controls
                div()
                    .px_3()
                    .py_2()
                    .border_b_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(c(TEXT_SECONDARY))
                                    .child(format!("Agy 会话 ({})", sessions.len())),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .child(
                                        div()
                                            .id("toggle-wt-btn")
                                            .px_1p5()
                                            .py_0p5()
                                            .rounded_sm()
                                            .cursor_pointer()
                                            .bg(if self.use_worktree_for_new {
                                                c(ACCENT_AMBER_BG)
                                            } else {
                                                c(BG_CARD)
                                            })
                                            .border_1()
                                            .border_color(if self.use_worktree_for_new {
                                                c(ACCENT_AMBER)
                                            } else {
                                                c(BORDER_SUBTLE)
                                            })
                                            .text_size(px(10.0))
                                            .text_color(if self.use_worktree_for_new {
                                                c(ACCENT_AMBER)
                                            } else {
                                                c(TEXT_MUTED)
                                            })
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.use_worktree_for_new =
                                                    !this.use_worktree_for_new;
                                                cx.notify();
                                            }))
                                            .child("WT"),
                                    )
                                    .child(
                                        div()
                                            .id("new-session-btn")
                                            .px_2()
                                            .py_0p5()
                                            .rounded_sm()
                                            .bg(c(ACCENT_BLUE))
                                            .cursor_pointer()
                                            .text_xs()
                                            .font_weight(gpui::FontWeight::MEDIUM)
                                            .text_color(c(TEXT_PRIMARY))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.create_new_session(cx);
                                            }))
                                            .child("+ 新建"),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .id("import-native-btn")
                            .px_2()
                            .py_1()
                            .rounded_sm()
                            .bg(c(BG_CARD))
                            .border_1()
                            .border_color(c(BORDER_SUBTLE))
                            .cursor_pointer()
                            .hover(|s| s.bg(c(BG_HOVER)).text_color(c(TEXT_PRIMARY)))
                            .text_xs()
                            .text_color(c(TEXT_SECONDARY))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.toggle_native_import(cx);
                            }))
                            .child(if self.show_native_import {
                                "收起本机 agy 历史会话"
                            } else {
                                "导入 / 续接本机 agy 历史会话"
                            }),
                    ),
            )
            .when(self.show_native_import, |d| {
                d.child(
                    div()
                        .max_h(px(180.0))
                        .id("native-import-scroll")
                        .overflow_y_scroll()
                        .bg(c(BG_CARD))
                        .border_b_1()
                        .border_color(c(BORDER_STRONG))
                        .p_2()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .when(self.native_loading, |inner| {
                            inner.child(
                                div()
                                    .text_xs()
                                    .text_color(c(TEXT_MUTED))
                                    .child("正在通过 ACP 查询原生会话..."),
                            )
                        })
                        .when(!self.native_loading && self.native_sessions.is_empty(), |inner| {
                            inner.child(
                                div()
                                    .text_xs()
                                    .text_color(c(TEXT_MUTED))
                                    .child("当前项目目录下暂无可导入的原生 agy 会话。"),
                            )
                        })
                        .children(self.native_sessions.iter().take(12).cloned().map(|item| {
                            let label = item.title.clone();
                            let sid_key = item.session_id.clone();
                            div()
                                .id(SharedString::from(format!("native-{sid_key}")))
                                .px_2()
                                .py_1()
                                .rounded_sm()
                                .bg(c(BG_PANEL))
                                .border_1()
                                .border_color(c(BORDER_SUBTLE))
                                .cursor_pointer()
                                .hover(|s| s.bg(c(BG_HOVER)))
                                .text_xs()
                                .text_color(c(TEXT_PRIMARY))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.import_native_session(item.clone(), cx);
                                }))
                                .child(label)
                        })),
                )
            })
            .child(
                // Session list
                div()
                    .flex_1()
                    .id("session-list-scroll")
                    .overflow_y_scroll()
                    .p_1p5()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .when(sessions.is_empty(), |d| {
                        d.child(
                            div()
                                .p_3()
                                .text_xs()
                                .text_color(c(TEXT_MUTED))
                                .child("暂无会话，点击上方「+ 新建」开始。"),
                        )
                    })
                    .children(sessions.into_iter().map(|sess| {
                        let selected = self.selected_session_id.as_deref() == Some(&sess.id);
                        let sid = sess.id.clone();
                        let sid_del = sess.id.clone();
                        let has_wt = sess.worktree_branch.is_some();
                        let ctx_pct = if sess.context_size > 0 {
                            format!(
                                " · {}%",
                                ((sess.context_used as f64 / sess.context_size as f64) * 100.0)
                                    .round() as u32
                            )
                        } else {
                            String::new()
                        };
                        div()
                            .id(SharedString::from(format!("sess-{}", sess.id)))
                            .p_2()
                            .rounded_md()
                            .cursor_pointer()
                            .bg(if selected { c(BG_CARD) } else { c(BG_PANEL) })
                            .border_1()
                            .border_color(if selected {
                                c(BORDER_STRONG)
                            } else {
                                c(BG_PANEL)
                            })
                            .hover(|s| s.bg(c(BG_HOVER)))
                            .flex()
                            .flex_col()
                            .gap_1()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.select_session(sid.clone(), cx);
                            }))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_1()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_1p5()
                                            .child(
                                                div()
                                                    .w(px(6.0))
                                                    .h(px(6.0))
                                                    .rounded_full()
                                                    .bg(status_color(sess.status)),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .font_weight(if selected {
                                                        gpui::FontWeight::MEDIUM
                                                    } else {
                                                        gpui::FontWeight::NORMAL
                                                    })
                                                    .text_color(c(TEXT_PRIMARY))
                                                    .child(sess.title),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .id(SharedString::from(format!("del-{}", sess.id)))
                                            .px_1()
                                            .rounded_sm()
                                            .text_xs()
                                            .text_color(c(TEXT_MUTED))
                                            .hover(|s| s.text_color(c(ACCENT_RED)))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                this.delete_session(sid_del.clone(), has_wt, cx);
                                            }))
                                            .child("×"),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .text_size(px(11.0))
                                    .text_color(c(TEXT_MUTED))
                                    .child(format!("{}{}", sess.status.display_zh(), ctx_pct))
                                    .when_some(sess.worktree_branch, |d, br| {
                                        d.child(
                                            div()
                                                .px_1()
                                                .rounded_sm()
                                                .bg(c(ACCENT_AMBER_BG))
                                                .text_color(c(ACCENT_AMBER))
                                                .child(br),
                                        )
                                    }),
                            )
                    })),
            )
            .child(
                // Compact footer hint
                div()
                    .px_3()
                    .py_1p5()
                    .border_t_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_size(px(10.0))
                    .text_color(c(TEXT_MUTED))
                    .child("复用本机 agy 登录态")
                    .child(
                        div()
                            .px_1p5()
                            .rounded_sm()
                            .bg(c(ACCENT_BLUE_BG))
                            .text_color(c(ACCENT_BLUE))
                            .child("ACP"),
                    ),
            )
    }
}
