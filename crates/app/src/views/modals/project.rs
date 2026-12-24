use aio_platform::ExecutionEnv;
use aio_platform::worktree::RepoKind;
use gpui::{
    Context, InteractiveElement, IntoElement, MouseButton, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::ButtonVariants as _;

use super::{field_label, field_label_with_error, form_input, inline_error, modal_shadow};
use crate::app_view::{AioApp, ModalErrorField};
use crate::theme::{
    ACCENT_AMBER, ACCENT_AMBER_BG, ACCENT_BLUE, ACCENT_BLUE_BG, ACCENT_RED, BG_ACTIVE, BG_CANVAS,
    BG_CARD, BG_CHROME, BG_HOVER, BG_PANEL, BORDER_STRONG, BORDER_SUBTLE, IconName, ModalSize,
    TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, action_button, c, icon, tip,
};

impl AioApp {
    pub(super) fn render_add_project_modal(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let subdirs = self.project_browse_entries.clone();
        let name_err = self.field_error(ModalErrorField::ProjectName);
        let path_err = self.field_error(ModalErrorField::ProjectPath);
        let general_err = self.field_error(ModalErrorField::General);
        let subtitle = if self.wsl_distros.is_empty() {
            Some(ExecutionEnv::current_local_label())
        } else {
            Some("选择本地或 WSL 项目目录".to_string())
        };

        div()
            .w(px(ModalSize::Lg.width_px()))
            .max_w_full()
            .rounded_xl()
            .bg(c(BG_PANEL))
            .border_1()
            .border_color(c(BORDER_STRONG))
            .shadow(modal_shadow())
            .flex()
            .flex_col()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(self.render_modal_header("添加项目", subtitle, "modal-close-add-proj", cx))
            .child(
                div()
                    .p_5()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1p5()
                            .child(field_label_with_error("项目名称", None, true, name_err.clone()))
                            .child(form_input(&self.project_name_input, name_err.is_some())),
                    )
                    .when(!self.wsl_distros.is_empty(), |d| {
                        let local_label = ExecutionEnv::current_local_label();
                        d.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_1p5()
                                .child(field_label("执行环境", None, false))
                                .child(
                                    div()
                                        .flex()
                                        .flex_wrap()
                                        .gap_1p5()
                                        .child(self.env_pill(ExecutionEnv::Local, &local_label, cx))
                                        .children(self.wsl_distros.iter().cloned().map(|distro| {
                                            let label = format!("WSL: {distro}");
                                            self.env_pill(ExecutionEnv::Wsl { distro }, &label, cx)
                                        })),
                                ),
                        )
                    })
                    .child(
                        div()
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
                                            .gap_2()
                                            .child(field_label("项目目录", None, true))
                                            .when_some(path_err.clone(), |d, err| {
                                                d.child(
                                                    div()
                                                        .text_size(crate::theme::text_caption())
                                                        .text_color(c(ACCENT_RED))
                                                        .child(err),
                                                )
                                            }),
                                    )
                                    .child(
                                        // Clean borderless icon toolbar (Up / Home / Toggle hidden)
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_0p5()
                                            .child(
                                                div()
                                                    .id("browse-parent-btn")
                                                    .w(px(24.0))
                                                    .h(px(24.0))
                                                    .rounded_sm()
                                                    .cursor_pointer()
                                                    .hover(|s| s.bg(c(BG_HOVER)))
                                                    .tooltip(tip("返回上级目录"))
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .on_click(cx.listener(|this, _, window, cx| {
                                                        this.browse_parent_dir(window, cx);
                                                    }))
                                                    .child(
                                                        icon(IconName::ArrowUp, 13.0)
                                                            .text_color(c(TEXT_SECONDARY)),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .id("browse-home-btn")
                                                    .w(px(24.0))
                                                    .h(px(24.0))
                                                    .rounded_sm()
                                                    .cursor_pointer()
                                                    .hover(|s| s.bg(c(BG_HOVER)))
                                                    .tooltip(tip("跳转到主目录"))
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .on_click(cx.listener(|this, _, window, cx| {
                                                        this.browse_home_dir(window, cx);
                                                    }))
                                                    .child(
                                                        icon(IconName::House, 13.0)
                                                            .text_color(c(TEXT_SECONDARY)),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .id("browse-toggle-hidden-btn")
                                                    .w(px(24.0))
                                                    .h(px(24.0))
                                                    .rounded_sm()
                                                    .bg(if self.show_hidden_dirs {
                                                        c(BG_ACTIVE)
                                                    } else {
                                                        c(BG_PANEL)
                                                    })
                                                    .cursor_pointer()
                                                    .hover(|s| s.bg(c(BG_HOVER)))
                                                    .tooltip(tip(if self.show_hidden_dirs {
                                                        "隐藏 . 开头目录"
                                                    } else {
                                                        "显示隐藏目录"
                                                    }))
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.show_hidden_dirs =
                                                            !this.show_hidden_dirs;
                                                        this.refresh_project_browse_entries(cx);
                                                        cx.notify();
                                                    }))
                                                    .child(
                                                        icon(
                                                            if self.show_hidden_dirs {
                                                                IconName::Eye
                                                            } else {
                                                                IconName::EyeOff
                                                            },
                                                            13.0,
                                                        )
                                                        .text_color(if self.show_hidden_dirs {
                                                            c(TEXT_PRIMARY)
                                                        } else {
                                                            c(TEXT_MUTED)
                                                        }),
                                                    ),
                                            ),
                                    ),
                            )
                            .child(form_input(&self.project_path_input, path_err.is_some())),
                    )
                    .child(
                        // Fixed-height directory picker
                        div()
                            .h(px(268.0))
                            .id("folder-browser-scroll")
                            .overflow_y_scroll()
                            .rounded_lg()
                            .bg(c(BG_CHROME))
                            .border_1()
                            .border_color(c(BORDER_SUBTLE))
                            .p_1p5()
                            .flex()
                            .flex_col()
                            .gap_0p5()
                            .when(subdirs.is_empty(), |d| {
                                d.child(
                                    div()
                                        .flex_1()
                                        .h(px(240.0))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                                        .text_color(c(TEXT_MUTED))
                                        .child(if self.project_browse_loading {
                                            "正在读取目录…"
                                        } else {
                                            "当前路径下无可进入的子目录"
                                        }),
                                )
                            })
                            .children(subdirs.into_iter().enumerate().map(
                                |(i, (name, full_path, repo_kind))| {
                                    let is_single = matches!(repo_kind, RepoKind::SingleGit);
                                    let multi_count = match &repo_kind {
                                        RepoKind::MultiRepo(list) => Some(list.len()),
                                        _ => None,
                                    };
                                    let is_git_like = is_single || multi_count.is_some();
                                    div()
                                        .id(SharedString::from(format!("dir-entry-{i}")))
                                        .h(px(30.0))
                                        .px_2p5()
                                        .rounded_md()
                                        .cursor_pointer()
                                        .hover(|s| s.bg(c(BG_CARD)))
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.set_browse_dir(full_path.clone(), window, cx);
                                        }))
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap_2()
                                                .child(
                                                    icon(
                                                        if is_git_like {
                                                            IconName::FolderGit2
                                                        } else {
                                                            IconName::Folder
                                                        },
                                                        13.0,
                                                    )
                                                    .text_color(if is_git_like {
                                                        c(TEXT_SECONDARY)
                                                    } else {
                                                        c(TEXT_MUTED)
                                                    }),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                                                        .text_color(c(TEXT_PRIMARY))
                                                        .child(name),
                                                ),
                                        )
                                        .when(is_single, |d| {
                                            d.child(
                                                div()
                                                    .px_1p5()
                                                    .py_0p5()
                                                    .rounded_sm()
                                                    .bg(c(ACCENT_BLUE_BG))
                                                    .text_size(crate::theme::text_micro())
                                                    .text_color(c(ACCENT_BLUE))
                                                    .child("Git"),
                                            )
                                        })
                                        .when_some(multi_count, |d, count| {
                                            d.child(
                                                div()
                                                    .px_1p5()
                                                    .py_0p5()
                                                    .rounded_sm()
                                                    .bg(c(ACCENT_AMBER_BG))
                                                    .text_size(crate::theme::text_caption())
                                                    .text_color(c(ACCENT_AMBER))
                                                    .child(format!("多仓 · {count}")),
                                            )
                                        })
                                },
                            )),
                    ),
            )
            .child(
                div()
                    .px_5()
                    .py_3p5()
                    .border_t_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(inline_error(general_err))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                action_button("modal-cancel-add-proj")
                                    .label("取消")
                                    .on_click(cx.listener(|this, _, _, cx| this.close_modal(cx))),
                            )
                            .child(
                                action_button("modal-confirm-add-proj")
                                    .primary()
                                    .label("添加项目")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.confirm_add_project(window, cx);
                                    })),
                            ),
                    ),
            )
    }

    fn env_pill(
        &self,
        env: ExecutionEnv,
        label: &str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let active = self.new_project_env == env;
        div()
            .id(SharedString::from(format!("env-pill-{label}")))
            .h(px(30.0))
            .px_3()
            .rounded_md()
            .cursor_pointer()
            .bg(if active { c(BG_ACTIVE) } else { c(BG_CHROME) })
            .border_1()
            .border_color(if active {
                c(TEXT_MUTED)
            } else {
                c(BORDER_SUBTLE)
            })
            .hover(|s| s.bg(c(BG_CARD)))
            .flex()
            .items_center()
            .gap_1p5()
            .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
            .text_color(if active {
                c(TEXT_PRIMARY)
            } else {
                c(TEXT_SECONDARY)
            })
            .on_click(cx.listener(move |this, _, window, cx| {
                this.select_new_project_env(env.clone(), window, cx);
            }))
            .child(label.to_string())
            .when(active, |d| {
                d.child(icon(IconName::Check, 11.0).text_color(c(TEXT_SECONDARY)))
            })
    }


    pub(super) fn render_rename_modal(
        &self,
        title: &'static str,
        field: &'static str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let err = self.field_error(ModalErrorField::RenameValue);

        div()
            .w(px(ModalSize::Sm.width_px()))
            .max_w_full()
            .rounded_xl()
            .bg(c(BG_PANEL))
            .border_1()
            .border_color(c(BORDER_STRONG))
            .shadow(modal_shadow())
            .flex()
            .flex_col()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(self.render_modal_header(title, None, "modal-close-rename", cx))
            .child(
                div()
                    .p_5()
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .child(field_label_with_error(field, None, true, err.clone()))
                    .child(form_input(&self.rename_input, err.is_some())),
            )
            .child(
                div()
                    .px_5()
                    .py_3p5()
                    .border_t_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap_2()
                    .child(
                        action_button("modal-cancel-rename")
                            .label("取消")
                            .on_click(cx.listener(|this, _, _, cx| this.close_modal(cx))),
                    )
                    .child(
                        action_button("modal-confirm-rename")
                            .primary()
                            .label("保存")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.confirm_active_rename(window, cx);
                            })),
                    ),
            )
    }

    pub(super) fn render_confirm_delete_project_modal(
        &self,
        project_id: &str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let proj = self.service.get_project(project_id);
        let name = proj
            .as_ref()
            .map(|p| p.name.clone())
            .unwrap_or_else(|| "该项目".to_string());
        let sess_count = self.service.list_sessions(Some(project_id)).len();
        let pid = project_id.to_string();

        div()
            .w(px(ModalSize::Sm.width_px()))
            .max_w_full()
            .rounded_xl()
            .bg(c(BG_PANEL))
            .border_1()
            .border_color(c(BORDER_STRONG))
            .shadow(modal_shadow())
            .flex()
            .flex_col()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(self.render_modal_header("移除项目", None, "modal-close-del-proj", cx))
            .child(
                div()
                    .p_5()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                            .text_color(c(TEXT_PRIMARY))
                            .child(format!("确认从工作台移除「{name}」吗？")),
                    )
                    .child(
                        div()
                            .text_size(crate::theme::text_caption())
                            .text_color(c(TEXT_MUTED))
                            .child(format!(
                                "不会删除磁盘上的源码目录，仅移除本工作台中的项目记录及关联的 {sess_count} 条会话记录。"
                            )),
                    ),
            )
            .child(
                div()
                    .px_5()
                    .py_3p5()
                    .border_t_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap_2()
                    .child(
                        action_button("modal-cancel-del-proj")
                            .label("取消")
                            .on_click(cx.listener(|this, _, _, cx| this.close_modal(cx))),
                    )
                    .child(
                        action_button("modal-confirm-del-proj").danger()
                            .label("确认移除")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.active_modal = None;
                                this.delete_project(pid.clone(), cx);
                            })),
                    ),
            )
    }

    pub(super) fn render_confirm_delete_session_modal(
        &self,
        session_id: &str,
        has_worktree: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let snap = self.service.session_snapshot(session_id);
        let title = snap
            .as_ref()
            .map(|s| s.record.title.clone())
            .unwrap_or_else(|| "该会话".to_string());
        let branch = snap.as_ref().and_then(|s| s.record.worktree_branch.clone());
        let shared_wt_count = self.service.worktree_shared_count(session_id);
        let sid = session_id.to_string();
        let cleanup_wt = self.delete_worktree_on_remove && shared_wt_count <= 1;

        div()
            .w(px(ModalSize::Sm.width_px()))
            .max_w_full()
            .rounded_xl()
            .bg(c(BG_PANEL))
            .border_1()
            .border_color(c(BORDER_STRONG))
            .shadow(modal_shadow())
            .flex()
            .flex_col()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(self.render_modal_header("删除会话", None, "modal-close-del-sess", cx))
            .child(
                div()
                    .p_5()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        div()
                            .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                            .text_color(c(TEXT_PRIMARY))
                            .child(format!("确认删除会话「{title}」吗？")),
                    )
                    .when(has_worktree && shared_wt_count > 1, |d| {
                        d.child(
                            div()
                                .p_3()
                                .rounded_lg()
                                .bg(c(BG_CHROME))
                                .border_1()
                                .border_color(c(BORDER_SUBTLE))
                                .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                                .text_color(c(TEXT_SECONDARY))
                                .child(format!(
                                    "当前还有其他 {} 个会话共用此 Worktree，删除本会话将自动保留工作目录与分支。",
                                    shared_wt_count - 1
                                )),
                        )
                    })
                    .when(has_worktree && shared_wt_count <= 1, |d| {
                        d.child(
                            div()
                                .id("toggle-cleanup-worktree")
                                .p_3()
                                .rounded_lg()
                                .bg(c(BG_CHROME))
                                .border_1()
                                .border_color(if cleanup_wt {
                                    c(ACCENT_AMBER)
                                } else {
                                    c(BORDER_SUBTLE)
                                })
                                .cursor_pointer()
                                .flex()
                                .items_start()
                                .gap_2p5()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.delete_worktree_on_remove =
                                        !this.delete_worktree_on_remove;
                                    cx.notify();
                                }))
                                .child(
                                    div()
                                        .mt_0p5()
                                        .w(px(15.0))
                                        .h(px(15.0))
                                        .rounded_sm()
                                        .bg(if cleanup_wt {
                                            c(ACCENT_AMBER)
                                        } else {
                                            c(BG_PANEL)
                                        })
                                        .border_1()
                                        .border_color(if cleanup_wt {
                                            c(ACCENT_AMBER)
                                        } else {
                                            c(BORDER_STRONG)
                                        })
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .when(cleanup_wt, |cbox| {
                                            cbox.child(
                                                icon(IconName::Check, 11.0)
                                                    .text_color(c(BG_CANVAS)),
                                            )
                                        }),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .flex()
                                        .flex_col()
                                        .gap_0p5()
                                        .child(
                                            div()
                                                .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                                                .font_weight(gpui::FontWeight::MEDIUM)
                                                .text_color(c(TEXT_PRIMARY))
                                                .child(format!(
                                                    "同时删除 Git Worktree 目录与分支{}",
                                                    branch
                                                        .as_deref()
                                                        .map(|b| format!(" ({b})"))
                                                        .unwrap_or_default()
                                                )),
                                        )
                                        .child(
                                            div()
                                                .text_size(crate::theme::text_caption())
                                                .text_color(c(TEXT_MUTED))
                                                .child("默认不勾选以防丢失未提交改动；勾选后将强制清理工作目录"),
                                        ),
                                ),
                        )
                    }),
            )
            .child(
                div()
                    .px_5()
                    .py_3p5()
                    .border_t_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap_2()
                    .child(
                        action_button("modal-cancel-del-sess")
                            .label("取消")
                            .on_click(cx.listener(|this, _, _, cx| this.close_modal(cx))),
                    )
                    .child(
                        action_button("modal-confirm-del-sess").danger()
                            .label("确认删除")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let del_wt = has_worktree
                                    && shared_wt_count <= 1
                                    && this.delete_worktree_on_remove;
                                this.active_modal = None;
                                this.delete_session(sid.clone(), del_wt, cx);
                            })),
                    ),
            )
    }
}
