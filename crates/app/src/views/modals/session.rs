use aio_platform::worktree::RepoKind;
use gpui::{
    Anchor, Context, InteractiveElement, IntoElement, MouseButton, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder as _, px,
};
use gpui_component::Disableable as _;
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::popover::Popover;

use super::{field_label, form_input, inline_error, modal_shadow};
use crate::app_view::{ActiveModal, AioApp, ModalErrorField};
use crate::theme::{
    ACCENT_BLUE, ACCENT_BLUE_BG, ACCENT_RED, BG_ACTIVE, BG_CANVAS, BG_CARD, BG_CHROME, BG_HOVER,
    BG_INPUT, BG_PANEL, BORDER_STRONG, BORDER_SUBTLE, IconName, ModalSize, TEXT_MUTED,
    TEXT_PRIMARY, TEXT_SECONDARY, action_button, c, icon,
};

impl AioApp {
    pub(super) fn render_new_session_modal(
        &self,
        project_id: &str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let proj = self.service.get_project(project_id);
        let proj_name = proj
            .as_ref()
            .map(|p| p.name.clone())
            .unwrap_or_else(|| "未知项目".to_string());
        let proj_path = proj
            .as_ref()
            .map(|p| p.root_path.clone())
            .unwrap_or_default();
        let subtitle = if proj_path.is_empty() {
            Some(proj_name)
        } else {
            Some(format!("{proj_name}  ·  {proj_path}"))
        };

        let repo_kind = self.service.project_repo_kind(project_id);
        let multi_repos: Vec<String> = match &repo_kind {
            RepoKind::MultiRepo(list) => list.clone(),
            _ => Vec::new(),
        };
        let is_multi_repo = !multi_repos.is_empty();
        let repos_err = self.field_error(ModalErrorField::WorktreeRepos);
        let general_err = self.field_error(ModalErrorField::General);
        let modal_size = if is_multi_repo && self.use_worktree_for_new {
            ModalSize::Lg
        } else {
            ModalSize::Md
        };
        let pid_confirm = project_id.to_string();

        div()
            .w(px(modal_size.width_px()))
            .max_w_full()
            .rounded_xl()
            .bg(c(BG_PANEL))
            .border_1()
            .border_color(c(BORDER_STRONG))
            .shadow(modal_shadow())
            .flex()
            .flex_col()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(self.render_modal_header(
                "新建会话",
                subtitle,
                "modal-close-new-sess",
                cx,
            ))
            .child(
                div()
                    .p_5()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .child(self.session_agent_picker(project_id,cx))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1p5()
                            .child(field_label("标题", Some("可选"), false))
                            .child(form_input(&self.session_title_input, false)),
                    )
                    .child(
                        // Monochrome 2-option workdir cards
                        div()
                            .flex()
                            .flex_col()
                            .gap_1p5()
                            .child(field_label("工作目录", None, false))
                            .child(
                                div()
                                    .flex()
                                    .gap_2p5()
                                    .child(
                                        div()
                                            .id("mode-main-dir")
                                            .flex_1()
                                            .px_3p5()
                                            .py_3()
                                            .rounded_lg()
                                            .cursor_pointer()
                                            .bg(if !self.use_worktree_for_new {
                                                c(BG_ACTIVE)
                                            } else {
                                                c(BG_CHROME)
                                            })
                                            .border_1()
                                            .border_color(if !self.use_worktree_for_new {
                                                c(TEXT_MUTED)
                                            } else {
                                                c(BORDER_SUBTLE)
                                            })
                                            .hover(|s| {
                                                s.bg(if !self.use_worktree_for_new {
                                                    c(BG_ACTIVE)
                                                } else {
                                                    c(BG_CARD)
                                                })
                                            })
                                            .flex()
                                            .flex_col()
                                            .gap_1()
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.use_worktree_for_new = false;
                                                cx.notify();
                                            }))
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .justify_between()
                                                    .child(
                                                        div()
                                                            .flex()
                                                            .items_center()
                                                            .gap_1p5()
                                                            .child(
                                                                icon(IconName::Folder, 13.0)
                                                                    .text_color(
                                                                        if !self.use_worktree_for_new
                                                                        {
                                                                            c(TEXT_PRIMARY)
                                                                        } else {
                                                                            c(TEXT_MUTED)
                                                                        },
                                                                    ),
                                                            )
                                                            .child(
                                                                div()
                                                                    .text_xs()
                                                                    .font_weight(
                                                                        gpui::FontWeight::MEDIUM,
                                                                    )
                                                                    .text_color(
                                                                        if !self.use_worktree_for_new
                                                                        {
                                                                            c(TEXT_PRIMARY)
                                                                        } else {
                                                                            c(TEXT_SECONDARY)
                                                                        },
                                                                    )
                                                                    .child("项目主目录"),
                                                            ),
                                                    )
                                                    .when(!self.use_worktree_for_new, |d| {
                                                        d.child(
                                                            icon(IconName::Check, 13.0)
                                                                .text_color(c(TEXT_PRIMARY)),
                                                        )
                                                    }),
                                            )
                                            .child(
                                                div()
                                                    .text_size(crate::theme::fs(11.0))
                                                    .text_color(c(TEXT_MUTED))
                                                    .child("直接在当前目录执行"),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .id("mode-git-worktree")
                                            .flex_1()
                                            .px_3p5()
                                            .py_3()
                                            .rounded_lg()
                                            .cursor_pointer()
                                            .bg(if self.use_worktree_for_new {
                                                c(BG_ACTIVE)
                                            } else {
                                                c(BG_CHROME)
                                            })
                                            .border_1()
                                            .border_color(if self.use_worktree_for_new {
                                                c(TEXT_MUTED)
                                            } else {
                                                c(BORDER_SUBTLE)
                                            })
                                            .hover(|s| {
                                                s.bg(if self.use_worktree_for_new {
                                                    c(BG_ACTIVE)
                                                } else {
                                                    c(BG_CARD)
                                                })
                                            })
                                            .flex()
                                            .flex_col()
                                            .gap_1()
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.use_worktree_for_new = true;
                                                cx.notify();
                                            }))
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .justify_between()
                                                    .child(
                                                        div()
                                                            .flex()
                                                            .items_center()
                                                            .gap_1p5()
                                                            .child(
                                                                icon(IconName::GitBranch, 13.0)
                                                                    .text_color(
                                                                        if self.use_worktree_for_new
                                                                        {
                                                                            c(TEXT_PRIMARY)
                                                                        } else {
                                                                            c(TEXT_MUTED)
                                                                        },
                                                                    ),
                                                            )
                                                            .child(
                                                                div()
                                                                    .text_xs()
                                                                    .font_weight(
                                                                        gpui::FontWeight::MEDIUM,
                                                                    )
                                                                    .text_color(
                                                                        if self.use_worktree_for_new
                                                                        {
                                                                            c(TEXT_PRIMARY)
                                                                        } else {
                                                                            c(TEXT_SECONDARY)
                                                                        },
                                                                    )
                                                                    .child("Git Worktree"),
                                                            ),
                                                    )
                                                    .when(self.use_worktree_for_new, |d| {
                                                        d.child(
                                                            icon(IconName::Check, 13.0)
                                                                .text_color(c(TEXT_PRIMARY)),
                                                        )
                                                    }),
                                            )
                                            .child(
                                                div()
                                                    .text_size(crate::theme::fs(11.0))
                                                    .text_color(c(TEXT_MUTED))
                                                    .child("独立分支与目录，多任务并行隔离"),
                                            ),
                                    ),
                            ),
                    )
                    .when(self.use_worktree_for_new, |d| {
                        let all_repos_for_select = multi_repos.clone();
                        let selected_count = self.selected_worktree_repos.len();
                        let total_count = multi_repos.len();
                        let existing_wts = self.service.list_project_worktrees(project_id);
                        let reusing_wt = self.reuse_worktree_for_new.clone();
                        let cur_base = self
                            .worktree_base_ref_input
                            .read(cx)
                            .value()
                            .trim()
                            .to_string();
                        let all_base_refs = self.worktree_base_refs.clone();
                        let base_ref_input = self.worktree_base_ref_input.clone();
                        let weak_base = cx.entity().downgrade();
                        let is_wsl_proj = proj.as_ref().is_some_and(|p| p.env.is_wsl());
                        let fetch_on = self.worktree_fetch_remote;
                        d.child(
                            // Recessed nested container for Worktree-specific options
                            div()
                                .p_3p5()
                                .rounded_lg()
                                .bg(c(BG_CHROME))
                                .border_1()
                                .border_color(c(BORDER_SUBTLE))
                                .flex()
                                .flex_col()
                                .gap_3()
                                .when(!existing_wts.is_empty(), |inner| {
                                    inner.child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap_1p5()
                                            .child(field_label(
                                                "Worktree 来源",
                                                Some("可新建或复用已有 Worktree"),
                                                false,
                                            ))
                                            .child(
                                                div()
                                                    .flex()
                                                    .flex_wrap()
                                                    .items_center()
                                                    .gap_1p5()
                                                    .child(
                                                        div()
                                                            .id("wt-source-new")
                                                            .px_2p5()
                                                            .py_1()
                                                            .rounded_md()
                                                            .cursor_pointer()
                                                            .bg(if reusing_wt.is_none() {
                                                                c(ACCENT_BLUE_BG)
                                                            } else {
                                                                c(BG_PANEL)
                                                            })
                                                            .border_1()
                                                            .border_color(if reusing_wt.is_none() {
                                                                c(0x264470)
                                                            } else {
                                                                c(BORDER_SUBTLE)
                                                            })
                                                            .text_size(crate::theme::fs(11.0))
                                                            .text_color(if reusing_wt.is_none() {
                                                                c(0x97C4FF)
                                                            } else {
                                                                c(TEXT_SECONDARY)
                                                            })
                                                            .on_click(cx.listener(
                                                                |this, _, _, cx| {
                                                                    this.reuse_worktree_for_new =
                                                                        None;
                                                                    cx.notify();
                                                                },
                                                            ))
                                                            .child("+ 新建 Worktree"),
                                                    )
                                                    .children(
                                                        existing_wts.into_iter().enumerate().map(
                                                            |(i, wt)| {
                                                                let active = reusing_wt
                                                                    .as_ref()
                                                                    .is_some_and(|(cwd, _)| {
                                                                        cwd == &wt.cwd
                                                                    });
                                                                let cwd_c = wt.cwd.clone();
                                                                let br_c = wt.branch.clone();
                                                                div()
                                                                    .id(("wt-source-reuse", i))
                                                                    .px_2p5()
                                                                    .py_1()
                                                                    .rounded_md()
                                                                    .cursor_pointer()
                                                                    .bg(if active {
                                                                        c(ACCENT_BLUE_BG)
                                                                    } else {
                                                                        c(BG_PANEL)
                                                                    })
                                                                    .border_1()
                                                                    .border_color(if active {
                                                                        c(0x264470)
                                                                    } else {
                                                                        c(BORDER_SUBTLE)
                                                                    })
                                                                    .hover(|s| s.bg(c(BG_HOVER)))
                                                                    .text_size(crate::theme::fs(
                                                                        11.0,
                                                                    ))
                                                                    .text_color(if active {
                                                                        c(0x97C4FF)
                                                                    } else {
                                                                        c(TEXT_SECONDARY)
                                                                    })
                                                                    .on_click(cx.listener(
                                                                        move |this, _, _, cx| {
                                                                            this.reuse_worktree_for_new = Some((
                                                                                cwd_c.clone(),
                                                                                br_c.clone(),
                                                                            ));
                                                                            this.modal_error = None;
                                                                            cx.notify();
                                                                        },
                                                                    ))
                                                                    .child(format!(
                                                                        "复用 {} ({} 会话)",
                                                                        wt.branch, wt.session_count
                                                                    ))
                                                            },
                                                        ),
                                                    ),
                                            ),
                                    )
                                })
                                .when_some(reusing_wt.clone(), |inner, (cwd, br)| {
                                    inner.child(
                                        div()
                                            .px_3()
                                            .py_2()
                                            .rounded_md()
                                            .bg(c(BG_PANEL))
                                            .border_1()
                                            .border_color(c(BORDER_SUBTLE))
                                            .text_size(crate::theme::fs(11.0))
                                            .text_color(c(TEXT_SECONDARY))
                                            .child(format!(
                                                "将直接复用已有 Worktree（分支 {br} · {cwd}），删除单个会话时自动受引用计数保护。"
                                            )),
                                    )
                                })
                                .when(reusing_wt.is_none(), |inner| {
                                    inner
                                        .child(
                                            div()
                                                .flex()
                                                .gap_3()
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .min_w_0()
                                                        .flex()
                                                        .flex_col()
                                                        .gap_1p5()
                                                        .child(field_label(
                                                            "新分支名",
                                                            Some("留空自动生成"),
                                                            false,
                                                        ))
                                                        .child(form_input(
                                                            &self.worktree_branch_input,
                                                            false,
                                                        )),
                                                )
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .min_w_0()
                                                        .flex()
                                                        .flex_col()
                                                        .gap_1p5()
                                                        .child(field_label(
                                                            "基准分支",
                                                            Some("默认当前 HEAD"),
                                                            false,
                                                        ))
                                                        .child({
                                                            let trigger_text = if cur_base.is_empty()
                                                            {
                                                                "当前 HEAD（默认）".to_owned()
                                                            } else {
                                                                cur_base.clone()
                                                            };
                                                            let trigger_is_default =
                                                                cur_base.is_empty();
                                                            Popover::new("wt-base-ref-popover")
                                                                .anchor(Anchor::TopRight)
                                                                .appearance(false)
                                                                .trigger_style(
                                                                    gpui::StyleRefinement::default()
                                                                        .w_full(),
                                                                )
                                                                .trigger(
                                                                    Button::new(
                                                                        "wt-base-ref-trigger",
                                                                    )
                                                                    .ghost()
                                                                    .compact()
                                                                    .w_full()
                                                                    .h(px(34.0))
                                                                    .px_3()
                                                                    .rounded(px(6.0))
                                                                    .bg(c(BG_INPUT))
                                                                    .border_1()
                                                                    .border_color(c(BORDER_SUBTLE))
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
                                                                                    .flex()
                                                                                    .items_center()
                                                                                    .gap_1p5()
                                                                                    .child(
                                                                                        icon(
                                                                                            IconName::GitBranch,
                                                                                            12.5,
                                                                                        )
                                                                                        .text_color(
                                                                                            if trigger_is_default {
                                                                                                c(TEXT_MUTED)
                                                                                            } else {
                                                                                                c(ACCENT_BLUE)
                                                                                            },
                                                                                        ),
                                                                                    )
                                                                                    .child(
                                                                                        div()
                                                                                            .flex_1()
                                                                                            .min_w_0()
                                                                                            .truncate()
                                                                                            .text_size(
                                                                                                crate::theme::fs(
                                                                                                    12.5,
                                                                                                ),
                                                                                            )
                                                                                            .text_color(
                                                                                                if trigger_is_default {
                                                                                                    c(TEXT_MUTED)
                                                                                                } else {
                                                                                                    c(TEXT_PRIMARY)
                                                                                                },
                                                                                            )
                                                                                            .child(
                                                                                                trigger_text,
                                                                                            ),
                                                                                    ),
                                                                            )
                                                                            .child(
                                                                                icon(
                                                                                    IconName::ChevronDown,
                                                                                    12.5,
                                                                                )
                                                                                .text_color(c(
                                                                                    TEXT_MUTED,
                                                                                )),
                                                                            ),
                                                                    ),
                                                                )
                                                                .content(move |_, _, cx| {
                                                                    let pop = cx.entity();
                                                                    let weak = weak_base.clone();
                                                                    let cur = base_ref_input
                                                                        .read(cx)
                                                                        .value()
                                                                        .trim()
                                                                        .to_string();
                                                                    let q = cur.to_lowercase();
                                                                    let exact_hit = all_base_refs
                                                                        .iter()
                                                                        .any(|r| r == &cur);
                                                                    let filtered: Vec<String> = if q
                                                                        .is_empty()
                                                                        || exact_hit
                                                                    {
                                                                        all_base_refs.clone()
                                                                    } else {
                                                                        all_base_refs
                                                                            .iter()
                                                                            .filter(|r| {
                                                                                r.to_lowercase()
                                                                                    .contains(&q)
                                                                            })
                                                                            .cloned()
                                                                            .collect()
                                                                    };
                                                                    let pop_head = pop.clone();
                                                                    let weak_head = weak.clone();
                                                                    let pop_custom = pop.clone();
                                                                    let show_custom = !cur
                                                                        .is_empty()
                                                                        && !exact_hit;
                                                                    let custom_val = cur.clone();
                                                                    div()
                                                                        .w(px(336.0))
                                                                        .p_2()
                                                                        .rounded_xl()
                                                                        .bg(c(BG_CARD))
                                                                        .border_1()
                                                                        .border_color(c(
                                                                            BORDER_STRONG,
                                                                        ))
                                                                        .shadow(modal_shadow())
                                                                        .flex()
                                                                        .flex_col()
                                                                        .gap_1p5()
                                                                        .child(form_input(
                                                                            &base_ref_input,
                                                                            false,
                                                                        ))
                                                                        .child(
                                                                            div()
                                                                                .id("wt-base-ref-list")
                                                                                .max_h(px(232.0))
                                                                                .overflow_y_scroll()
                                                                                .flex()
                                                                                .flex_col()
                                                                                .gap_0p5()
                                                                                .when(show_custom, |list| {
                                                                                    list.child(
                                                                                        div()
                                                                                            .id("wt-base-opt-custom")
                                                                                            .px_2p5()
                                                                                            .py_1p5()
                                                                                            .rounded_lg()
                                                                                            .cursor_pointer()
                                                                                            .bg(c(ACCENT_BLUE_BG))
                                                                                            .hover(|s| s.bg(c(BG_HOVER)))
                                                                                            .flex()
                                                                                            .items_center()
                                                                                            .justify_between()
                                                                                            .gap_2()
                                                                                            .on_click(move |_, window, cx| {
                                                                                                pop_custom.update(cx, |st, cx| {
                                                                                                    st.dismiss(window, cx);
                                                                                                });
                                                                                            })
                                                                                            .child(
                                                                                                div()
                                                                                                    .min_w_0()
                                                                                                    .truncate()
                                                                                                    .text_xs()
                                                                                                    .font_weight(gpui::FontWeight::MEDIUM)
                                                                                                    .text_color(c(0x97C4FF))
                                                                                                    .child(format!("使用自定义基准：{custom_val}")),
                                                                                            )
                                                                                            .child(icon(IconName::Check, 12.5).text_color(c(ACCENT_BLUE))),
                                                                                    )
                                                                                })
                                                                                .child(
                                                                                    div()
                                                                                        .id("wt-base-opt-head")
                                                                                        .px_2p5()
                                                                                        .py_1p5()
                                                                                        .rounded_lg()
                                                                                        .cursor_pointer()
                                                                                        .bg(if cur.is_empty() {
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
                                                                                            pop_head.update(cx, |st, cx| {
                                                                                                st.dismiss(window, cx);
                                                                                            });
                                                                                            let _ = weak_head.update(cx, |app, cx| {
                                                                                                app.worktree_base_ref_input.update(cx, |st, cx| {
                                                                                                    st.set_value("", window, cx);
                                                                                                });
                                                                                                cx.notify();
                                                                                            });
                                                                                        })
                                                                                        .child(
                                                                                            div()
                                                                                                .flex()
                                                                                                .items_center()
                                                                                                .gap_2()
                                                                                                .child(
                                                                                                    div()
                                                                                                        .text_xs()
                                                                                                        .font_weight(gpui::FontWeight::MEDIUM)
                                                                                                        .text_color(c(TEXT_PRIMARY))
                                                                                                        .child("当前 HEAD"),
                                                                                                )
                                                                                                .child(
                                                                                                    div()
                                                                                                        .text_size(crate::theme::fs(10.5))
                                                                                                        .text_color(c(TEXT_MUTED))
                                                                                                        .child("各仓库当前分支"),
                                                                                                ),
                                                                                        )
                                                                                        .when(cur.is_empty(), |row| {
                                                                                            row.child(icon(IconName::Check, 12.5).text_color(c(ACCENT_BLUE)))
                                                                                        }),
                                                                                )
                                                                                .children(filtered.into_iter().enumerate().map(|(i, r)| {
                                                                                    let is_sel = cur == r;
                                                                                    let is_remote = r.starts_with("origin/");
                                                                                    let r_val = r.clone();
                                                                                    let pop_i = pop.clone();
                                                                                    let weak_i = weak.clone();
                                                                                    div()
                                                                                        .id(("wt-base-opt", i))
                                                                                        .px_2p5()
                                                                                        .py_1p5()
                                                                                        .rounded_lg()
                                                                                        .cursor_pointer()
                                                                                        .bg(if is_sel {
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
                                                                                            let val = r_val.clone();
                                                                                            pop_i.update(cx, |st, cx| {
                                                                                                st.dismiss(window, cx);
                                                                                            });
                                                                                            let _ = weak_i.update(cx, |app, cx| {
                                                                                                if val.starts_with("origin/") {
                                                                                                    app.worktree_fetch_remote = true;
                                                                                                }
                                                                                                app.worktree_base_ref_input.update(cx, |st, cx| {
                                                                                                    st.set_value(val, window, cx);
                                                                                                });
                                                                                                cx.notify();
                                                                                            });
                                                                                        })
                                                                                        .child(
                                                                                            div()
                                                                                                .flex_1()
                                                                                                .min_w_0()
                                                                                                .truncate()
                                                                                                .text_xs()
                                                                                                .text_color(c(TEXT_PRIMARY))
                                                                                                .child(r),
                                                                                        )
                                                                                        .child(
                                                                                            div()
                                                                                                .flex_shrink_0()
                                                                                                .flex()
                                                                                                .items_center()
                                                                                                .gap_1p5()
                                                                                                .child(
                                                                                                    div()
                                                                                                        .px_1p5()
                                                                                                        .py(px(1.0))
                                                                                                        .rounded_sm()
                                                                                                        .bg(c(BG_PANEL))
                                                                                                        .text_size(crate::theme::fs(9.5))
                                                                                                        .text_color(c(TEXT_MUTED))
                                                                                                        .child(if is_remote { "远端" } else { "本地" }),
                                                                                                )
                                                                                                .when(is_sel, |d| {
                                                                                                    d.child(icon(IconName::Check, 12.5).text_color(c(ACCENT_BLUE)))
                                                                                                }),
                                                                                        )
                                                                                })),
                                                                        )
                                                                })
                                                        }),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .id("wt-fetch-remote-toggle")
                                                .cursor_pointer()
                                                .flex()
                                                .items_center()
                                                .justify_between()
                                                .gap_2()
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.worktree_fetch_remote =
                                                        !this.worktree_fetch_remote;
                                                    cx.notify();
                                                }))
                                                .child(
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .gap_2()
                                                        .child(
                                                            div()
                                                                .size(px(15.0))
                                                                .rounded_sm()
                                                                .bg(if fetch_on {
                                                                    c(ACCENT_BLUE)
                                                                } else {
                                                                    c(BG_CANVAS)
                                                                })
                                                                .border_1()
                                                                .border_color(if fetch_on {
                                                                    c(ACCENT_BLUE)
                                                                } else {
                                                                    c(BORDER_STRONG)
                                                                })
                                                                .flex()
                                                                .items_center()
                                                                .justify_center()
                                                                .when(fetch_on, |box_d| {
                                                                    box_d.child(
                                                                        icon(IconName::Check, 10.5)
                                                                            .text_color(c(
                                                                                0xFFFFFF,
                                                                            )),
                                                                    )
                                                                }),
                                                        )
                                                        .child(
                                                            div()
                                                                .text_xs()
                                                                .text_color(c(TEXT_PRIMARY))
                                                                .child(
                                                                    "创建前先 git fetch 拉取最新远端代码",
                                                                ),
                                                        ),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(crate::theme::fs(10.5))
                                                        .text_color(c(TEXT_MUTED))
                                                        .child(if is_wsl_proj {
                                                            "落盘于 WSL ~/.aio/worktrees/"
                                                        } else {
                                                            "落盘于本地 worktrees 目录"
                                                        }),
                                                ),
                                        )
                                })
                                .when(is_multi_repo && reusing_wt.is_none(), |inner| {
                                    inner.child(
                                        div()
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
                                                            .flex()
                                                            .items_center()
                                                            .gap_2()
                                                            .child(
                                                                div()
                                                                    .text_xs()
                                                                    .font_weight(
                                                                        gpui::FontWeight::MEDIUM,
                                                                    )
                                                                    .text_color(c(TEXT_SECONDARY))
                                                                    .child(format!(
                                                                        "子仓库（已选 {selected_count} / {total_count}）"
                                                                    )),
                                                            )
                                                            .when_some(
                                                                repos_err.clone(),
                                                                |d, err| {
                                                                    d.child(
                                                                        div()
                                                                            .text_size(crate::theme::fs(11.0))
                                                                            .text_color(c(
                                                                                ACCENT_RED,
                                                                            ))
                                                                            .child(err),
                                                                    )
                                                                },
                                                            ),
                                                    )
                                                    .child(
                                                        div()
                                                            .flex()
                                                            .items_center()
                                                            .gap_2p5()
                                                            .child(
                                                                div()
                                                                    .id("wt-select-all")
                                                                    .cursor_pointer()
                                                                    .text_size(crate::theme::fs(11.0))
                                                                    .text_color(c(TEXT_SECONDARY))
                                                                    .hover(|s| {
                                                                        s.text_color(c(
                                                                            TEXT_PRIMARY,
                                                                        ))
                                                                    })
                                                                    .on_click(cx.listener(
                                                                        move |this, _, _, cx| {
                                                                            for r in
                                                                                &all_repos_for_select
                                                                            {
                                                                                this.selected_worktree_repos
                                                                                    .insert(
                                                                                        r.clone(),
                                                                                    );
                                                                            }
                                                                            this.modal_error = None;
                                                                            cx.notify();
                                                                        },
                                                                    ))
                                                                    .child("全选"),
                                                            )
                                                            .child(
                                                                div()
                                                                    .id("wt-clear-all")
                                                                    .cursor_pointer()
                                                                    .text_size(crate::theme::fs(11.0))
                                                                    .text_color(c(TEXT_MUTED))
                                                                    .hover(|s| {
                                                                        s.text_color(c(
                                                                            TEXT_SECONDARY,
                                                                        ))
                                                                    })
                                                                    .on_click(cx.listener(
                                                                        |this, _, _, cx| {
                                                                            this.selected_worktree_repos
                                                                                .clear();
                                                                            cx.notify();
                                                                        },
                                                                    ))
                                                                    .child("清空"),
                                                            ),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .max_h(px(152.0))
                                                    .id("wt-subrepo-scroll")
                                                    .overflow_y_scroll()
                                                    .p_2()
                                                    .rounded_md()
                                                    .bg(c(BG_CANVAS))
                                                    .border_1()
                                                    .border_color(if repos_err.is_some() {
                                                        c(ACCENT_RED)
                                                    } else {
                                                        c(BORDER_SUBTLE)
                                                    })
                                                    .flex()
                                                    .flex_wrap()
                                                    .gap_1p5()
                                                    .children(multi_repos.into_iter().map(|repo| {
                                                        let checked = self
                                                            .selected_worktree_repos
                                                            .contains(&repo);
                                                        let r_click = repo.clone();
                                                        div()
                                                            .id(SharedString::from(format!(
                                                                "wt-repo-{repo}"
                                                            )))
                                                            .h(px(28.0))
                                                            .px_2p5()
                                                            .rounded_md()
                                                            .cursor_pointer()
                                                            .bg(if checked {
                                                                c(BG_ACTIVE)
                                                            } else {
                                                                c(BG_PANEL)
                                                            })
                                                            .border_1()
                                                            .border_color(if checked {
                                                                c(TEXT_MUTED)
                                                            } else {
                                                                c(BORDER_SUBTLE)
                                                            })
                                                            .hover(|s| s.bg(c(BG_HOVER)))
                                                            .flex()
                                                            .items_center()
                                                            .gap_1p5()
                                                            .text_xs()
                                                            .text_color(if checked {
                                                                c(TEXT_PRIMARY)
                                                            } else {
                                                                c(TEXT_SECONDARY)
                                                            })
                                                            .on_click(cx.listener(
                                                                move |this, _, _, cx| {
                                                                    if !this
                                                                        .selected_worktree_repos
                                                                        .remove(&r_click)
                                                                    {
                                                                        this.selected_worktree_repos
                                                                            .insert(
                                                                                r_click.clone(),
                                                                            );
                                                                    }
                                                                    this.modal_error = None;
                                                                    cx.notify();
                                                                },
                                                            ))
                                                            .child(
                                                                icon(
                                                                    if checked {
                                                                        IconName::Check
                                                                    } else {
                                                                        IconName::GitBranch
                                                                    },
                                                                    11.0,
                                                                )
                                                                .text_color(if checked {
                                                                    c(TEXT_PRIMARY)
                                                                } else {
                                                                    c(TEXT_MUTED)
                                                                }),
                                                            )
                                                            .child(repo)
                                                    })),
                                            )
                                            .child(
                                                div()
                                                    .text_size(crate::theme::fs(11.0))
                                                    .text_color(c(TEXT_MUTED))
                                                    .child("未勾选目录以原生软链/联接挂载；会话创建后仍可点击顶栏 Worktree 随时动态纳入"),
                                            ),
                                    )
                                }),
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
                    .justify_between()
                    .gap_3()
                    .child(inline_error(general_err))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                action_button("modal-cancel-new-sess")
                                    .label("取消")
                                    .on_click(cx.listener(|this, _, _, cx| this.close_modal(cx))),
                            )
                            .child(
                                action_button("modal-confirm-new-sess")
                                    .primary()
                                    .disabled(self.creating_session)
                                    .label(if self.creating_session { "创建中…" } else { "创建会话" })
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.confirm_create_session(
                                            pid_confirm.clone(),
                                            window,
                                            cx,
                                        );
                                    })),
                            ),
                    ),
            )
    }

    fn session_agent_picker(&self, project_id: &str, cx: &mut Context<Self>) -> impl IntoElement {
        let settings = self.service.agent_settings();
        div()
            .flex()
            .items_center()
            .gap_2()
            .child(field_label("Agent", None, false))
            .children(settings.enabled().map(|kind| {
                let selected = self.session_agent == kind;
                let project = project_id.to_owned();
                let report = self.service.agent_report(kind, Some(project_id));
                let label = if selected {
                    format!("✓ {}", kind.name())
                } else {
                    kind.name().to_owned()
                };
                action_button(SharedString::from(format!("choose-{}", kind.id())))
                    .w(px(100.0))
                    .child(crate::theme::agent_icon(kind, 17.))
                    .child(label)
                    .when(selected, |button| {
                        button
                            .secondary()
                            .bg(c(BG_ACTIVE))
                            .text_color(c(TEXT_PRIMARY))
                    })
                    .tooltip(format!("{} · {}", kind.name(), report.state()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.creating_session {
                            return;
                        }
                        this.session_agent = kind;
                        if matches!(this.active_modal, Some(ActiveModal::ImportNative { .. })) {
                            this.query_history(project.clone(), cx);
                        }
                        cx.notify();
                    }))
            }))
    }

    pub(super) fn render_import_native_modal(
        &self,
        project_id: &str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let proj = self.service.get_project(project_id);
        let proj_name = proj
            .as_ref()
            .map(|p| p.name.clone())
            .unwrap_or_else(|| "未知项目".to_string());
        let proj_path = proj
            .as_ref()
            .map(|p| p.root_path.clone())
            .unwrap_or_default();
        let subtitle = if proj_path.is_empty() {
            Some(proj_name)
        } else {
            Some(format!("{proj_name}  ·  {proj_path}"))
        };
        let pid = project_id.to_string();
        let footer_status = if self.native_loading {
            "正在查询本机历史对话...".to_string()
        } else {
            format!("共 {} 条可导入对话", self.native_sessions.len())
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
            .child(self.render_modal_header(
                "导入历史对话",
                subtitle,
                "modal-close-import",
                cx,
            ))
            .child(
                div()
                    .px_4()
                    .pt_3()
                    .child(self.session_agent_picker(project_id, cx)),
            )
            .child(
                div()
                    .h(px(310.0))
                    .id("modal-import-scroll")
                    .overflow_y_scroll()
                    .p_4()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .when(self.native_loading, |d| {
                        d.children((0..5).map(|i| {
                            let title_w = match i {
                                0 => 240.0,
                                1 => 310.0,
                                2 => 190.0,
                                3 => 270.0,
                                _ => 220.0,
                            };
                            div()
                                .h(px(56.0))
                                .px_3p5()
                                .rounded_lg()
                                .bg(c(BG_CHROME))
                                .border_1()
                                .border_color(c(BORDER_SUBTLE))
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap_2()
                                        .child(
                                            div()
                                                .w(px(title_w))
                                                .h(px(10.0))
                                                .rounded_sm()
                                                .bg(c(BG_CARD)),
                                        )
                                        .child(
                                            div()
                                                .w(px(140.0))
                                                .h(px(8.0))
                                                .rounded_sm()
                                                .bg(c(BG_PANEL)),
                                        ),
                                )
                                .child(
                                    div()
                                        .w(px(52.0))
                                        .h(px(22.0))
                                        .rounded_sm()
                                        .bg(c(BG_PANEL)),
                                )
                        }))
                    })
                    .when(!self.native_loading && self.native_sessions.is_empty(), |d| {
                        d.child(
                            div()
                                .h(px(360.0))
                                .flex()
                                .flex_col()
                                .items_center()
                                .justify_center()
                                .gap_2()
                                .child(
                                    div()
                                        .w(px(36.0))
                                        .h(px(36.0))
                                        .rounded_lg()
                                        .bg(c(BG_CHROME))
                                        .border_1()
                                        .border_color(c(BORDER_SUBTLE))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .child(
                                            icon(IconName::Download, 16.0)
                                                .text_color(c(TEXT_MUTED)),
                                        ),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(gpui::FontWeight::MEDIUM)
                                        .text_color(c(TEXT_SECONDARY))
                                        .child("暂无可导入的历史对话"),
                                )
                                .child(
                                    div()
                                        .text_size(crate::theme::fs(11.0))
                                        .text_color(c(TEXT_MUTED))
                                        .child("当前项目目录下还没有已记录的原生对话"),
                                ),
                        )
                    })
                    .when(!self.native_loading, |d| {
                        d.children(self.native_sessions.iter().cloned().map(|item| {
                            let sid_key = item.session_id.clone();
                            let title = item.title.clone();
                            let short_id: String = item.session_id.chars().take(8).collect();
                            let updated = item.updated_at.clone().unwrap_or_default();
                            let pid_item = pid.clone();
                            div()
                                .id(SharedString::from(format!("imp-{sid_key}")))
                                .px_3p5()
                                .py_2p5()
                                .rounded_lg()
                                .bg(c(BG_CHROME))
                                .border_1()
                                .border_color(c(BORDER_SUBTLE))
                                .cursor_pointer()
                                .hover(|s| s.bg(c(BG_CARD)).border_color(c(BORDER_STRONG)))
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_3()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.import_native_session(&pid_item, item.clone(), cx);
                                }))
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
                                                .font_weight(gpui::FontWeight::MEDIUM)
                                                .text_color(c(TEXT_PRIMARY))
                                                .truncate()
                                                .child(title),
                                        )
                                        .child(
                                            div()
                                                .text_size(crate::theme::fs(11.0))
                                                .text_color(c(TEXT_MUTED))
                                                .child(format!("{short_id}  ·  {updated}")),
                                        ),
                                )
                                .child(
                                    div()
                                        .px_2p5()
                                        .py_1()
                                        .rounded_md()
                                        .bg(c(BG_CARD))
                                        .border_1()
                                        .border_color(c(BORDER_SUBTLE))
                                        .text_size(crate::theme::fs(11.0))
                                        .text_color(c(TEXT_SECONDARY))
                                        .child("导入"),
                                )
                        }))
                    }),
            )
            .child(
                div()
                    .px_5()
                    .py_3()
                    .border_t_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(crate::theme::fs(11.0))
                            .text_color(c(TEXT_MUTED))
                            .child(footer_status),
                    )
                    .child(
                        action_button("modal-close-import-footer")
                            .label("关闭")
                            .on_click(cx.listener(|this, _, _, cx| this.close_modal(cx))),
                    ),
            )
    }

}
