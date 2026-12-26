use aio_platform::ExecutionEnv;
use aio_platform::worktree::RepoKind;
use gpui::{
    Context, InteractiveElement, IntoElement, MouseButton, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::ButtonVariants as _;

use super::{
    field_label, field_label_with_error, form_input, inline_error, modal_footer, modal_shell,
};
use crate::app_view::{AioApp, ModalErrorField};
use crate::theme::{
    ACCENT_AMBER, ACCENT_BLUE, ACCENT_RED, BG_CANVAS, BG_CHROME, BG_HOVER, BG_PANEL, BORDER_STRONG,
    BORDER_SUBTLE, IconName, ModalSize, RADIUS_LG, RADIUS_MD, TEXT_MUTED, TEXT_PRIMARY,
    TEXT_SECONDARY, action_button, c, compact_button, icon, primary_button, text_caption,
    text_micro, text_ui, tip,
};
use crate::ui::{
    BadgeTone, badge, icon_action_trigger, icon_badge_box, path_picker_nav_capsule,
    segmented_item, segmented_track, surface_card,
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

        modal_shell(ModalSize::Lg.width_px())
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                // Unified Vibrancy modal header
                div()
                    .h(px(52.0))
                    .px_5()
                    .rounded_t(px(RADIUS_LG - 1.0))
                    .bg(c(BG_PANEL))
                    .border_b_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(
                        div()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap_2p5()
                            .child(icon_badge_box(
                                28.0,
                                IconName::FolderOpen,
                                14.0,
                                ACCENT_BLUE,
                            ))
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(text_ui())
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(c(TEXT_PRIMARY))
                                    .child("添加项目"),
                            )
                            .when_some(subtitle, |row, sub| {
                                row.child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(text_caption())
                                        .text_color(c(TEXT_MUTED))
                                        .child(sub),
                                )
                            }),
                    )
                    .child(
                        icon_action_trigger("modal-close-add-proj", false)
                            .tooltip(tip("关闭 (Esc)"))
                            .on_click(cx.listener(|this, _, _, cx| this.close_modal(cx)))
                            .child(icon(IconName::X, 14.0)),
                    ),
            )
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
                                    div().flex().child(
                                        segmented_track()
                                            .child(self.env_pill(
                                                ExecutionEnv::Local,
                                                &local_label,
                                                cx,
                                            ))
                                            .children(self.wsl_distros.iter().cloned().map(
                                                |distro| {
                                                    let label = format!("WSL: {distro}");
                                                    self.env_pill(
                                                        ExecutionEnv::Wsl { distro },
                                                        &label,
                                                        cx,
                                                    )
                                                },
                                            )),
                                    ),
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
                                                        .text_size(text_caption())
                                                        .text_color(c(ACCENT_RED))
                                                        .child(err),
                                                )
                                            }),
                                    )
                                    .child(path_picker_nav_capsule(
                                        "browse",
                                        cx.listener(|this, _, window, cx| {
                                            this.browse_parent_dir(window, cx);
                                        }),
                                        cx.listener(|this, _, window, cx| {
                                            this.browse_home_dir(window, cx);
                                        }),
                                        Some(crate::ui::PathPickerHiddenToggle {
                                            show_hidden: self.show_hidden_dirs,
                                            hide_tip: "隐藏 . 开头目录",
                                            show_tip: "显示隐藏目录",
                                            on_toggle: Box::new(cx.listener(|this, _, _, cx| {
                                                this.show_hidden_dirs = !this.show_hidden_dirs;
                                                this.refresh_project_browse_entries(cx);
                                                cx.notify();
                                            })),
                                        }),
                                    )),
                            )
                            .child(form_input(&self.project_path_input, path_err.is_some())),
                    )
                    .child(
                        // Lifted surface_card directory picker with concentric scrollable rows
                        surface_card().h(px(268.0)).child(
                            div()
                                .id("folder-browser-scroll")
                                .flex_1()
                                .min_h_0()
                                .overflow_y_scroll()
                                .p_1p5()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .when(subdirs.is_empty(), |d| {
                                    d.child(
                                        div()
                                            .flex_1()
                                            .h(px(240.0))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .text_size(text_caption())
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
                                        let icon_col = if is_single {
                                            ACCENT_BLUE
                                        } else if multi_count.is_some() {
                                            ACCENT_AMBER
                                        } else {
                                            TEXT_MUTED
                                        };
                                        div()
                                            .id(SharedString::from(format!("dir-entry-{i}")))
                                            .h(px(30.0))
                                            .px_2p5()
                                            .rounded(px(RADIUS_MD))
                                            .cursor_pointer()
                                            .hover(|s| s.bg(c(BG_HOVER)))
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .gap_2()
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.set_browse_dir(full_path.clone(), window, cx);
                                            }))
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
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
                                                            13.5,
                                                        )
                                                        .flex_shrink_0()
                                                        .text_color(c(icon_col)),
                                                    )
                                                    .child(
                                                        div()
                                                            .min_w_0()
                                                            .truncate()
                                                            .text_size(text_caption())
                                                            .text_color(c(TEXT_PRIMARY))
                                                            .child(name),
                                                    ),
                                            )
                                            .when(is_single, |d| {
                                                d.child(
                                                    badge("Git", BadgeTone::Blue)
                                                        .h(px(20.0))
                                                        .px_2()
                                                        .text_size(text_micro()),
                                                )
                                            })
                                            .when_some(multi_count, |d, count| {
                                                d.child(
                                                    badge(
                                                        format!("多仓 · {count}"),
                                                        BadgeTone::Amber,
                                                    )
                                                    .h(px(20.0))
                                                    .px_2()
                                                    .text_size(text_micro()),
                                                )
                                            })
                                    },
                                )),
                        ),
                    ),
            )
            .child(
                // Unified Vibrancy modal footer
                modal_footer()
                    .h(px(52.0))
                    .justify_between()
                    .gap_3()
                    .child(inline_error(general_err))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                compact_button("modal-cancel-add-proj")
                                    .h(px(30.0))
                                    .px_4()
                                    .label("取消")
                                    .on_click(cx.listener(|this, _, _, cx| this.close_modal(cx))),
                            )
                            .child(
                                primary_button("modal-confirm-add-proj")
                                    .h(px(30.0))
                                    .px_4()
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
        segmented_item(SharedString::from(format!("env-pill-{label}")), active)
            .h(px(26.0))
            .px_3()
            .on_click(cx.listener(move |this, _, window, cx| {
                this.select_new_project_env(env.clone(), window, cx);
            }))
            .child(label.to_string())
    }


    pub(super) fn render_rename_modal(
        &self,
        title: &'static str,
        field: &'static str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let err = self.field_error(ModalErrorField::RenameValue);

        modal_shell(ModalSize::Sm.width_px())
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
                modal_footer()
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

        modal_shell(ModalSize::Sm.width_px())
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
                modal_footer()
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

        modal_shell(ModalSize::Sm.width_px())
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
                modal_footer()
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
