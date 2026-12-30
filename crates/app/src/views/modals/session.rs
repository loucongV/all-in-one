use aio_platform::worktree::RepoKind;
use gpui::{
    Anchor, AnyElement, Context, InteractiveElement, IntoElement, MouseButton, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, WeakEntity, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::Disableable as _;
use gpui_component::button::ButtonVariants as _;
use gpui_component::popover::{Popover, PopoverState};

use super::{field_label, form_input, inline_error, modal_shadow};
use crate::app_view::{ActiveModal, AioApp, ModalErrorField};
use crate::theme::{
    ACCENT_BLUE, ACCENT_BLUE_BG, ACCENT_BLUE_BORDER, ACCENT_RED, BG_ACTIVE, BG_CANVAS, BG_CARD,
    BG_CHROME, BG_HOVER, BG_INPUT, BG_PANEL, BORDER_STRONG, BORDER_SUBTLE, IconName, ModalSize,
    RADIUS_MD, TEXT_MUTED, TEXT_ON_PRIMARY, TEXT_PRIMARY, TEXT_SECONDARY, action_button, c, icon,
    text_caption, width_probe,
};
use crate::ui::{menu_divider, menu_panel, menu_section_header, select_trigger_button};

impl AioApp {
    fn session_role_and_iter_picker(
        &self,
        project_id: &str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let roles = self.service.list_roles_for_project(Some(project_id));
        let cur_role = self.new_session_role_id.clone();
        let cur_tpl = self.new_session_iter_template.clone();

        let chip = |id: SharedString, active: bool, dot: Option<u32>, label: String| {
            div()
                .id(id)
                .h(px(26.0))
                .px_2p5()
                .rounded(px(RADIUS_MD))
                .cursor_pointer()
                .border_1()
                .bg(c(if active { ACCENT_BLUE_BG } else { BG_INPUT }))
                .border_color(c(if active {
                    ACCENT_BLUE_BORDER
                } else {
                    BORDER_SUBTLE
                }))
                .hover(|s| s.border_color(c(BORDER_STRONG)))
                .flex()
                .items_center()
                .gap_1p5()
                .text_size(text_caption())
                .text_color(c(if active { ACCENT_BLUE } else { TEXT_SECONDARY }))
                .when_some(dot, |d, col| {
                    d.child(div().size(px(6.5)).rounded_full().bg(c(col)))
                })
                .child(label)
        };

        let mut role_row = div().flex().flex_wrap().items_center().gap_1p5().child(
            chip(
                SharedString::from("new-sess-role-none"),
                cur_role.is_none(),
                None,
                "无角色".to_owned(),
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.new_session_role_id = None;
                cx.notify();
            })),
        );
        for role in roles {
            let rid = role.meta.id.clone();
            let active = cur_role.as_deref() == Some(rid.as_str());
            let dot = Some(crate::views::settings::roles::role_color_token(role.meta.color));
            let pref_agent = role.meta.agent;
            role_row = role_row.child(
                chip(
                    SharedString::from(format!("new-sess-role-{rid}")),
                    active,
                    dot,
                    role.meta.name.clone(),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.new_session_role_id = Some(rid.clone());
                    if let Some(a) = pref_agent
                        && this.service.is_agent_enabled(a)
                    {
                        this.session_agent = a;
                    }
                    cx.notify();
                })),
            );
        }

        let workflows = self.service.list_workflows_for_project(Some(project_id));
        let proj_default_wf = self
            .service
            .get_project(project_id)
            .and_then(|p| p.default_workflow_id);
        let mut iter_row = div().flex().flex_wrap().items_center().gap_1p5().child(
            chip(
                SharedString::from("new-sess-iter-none"),
                cur_tpl.is_none(),
                None,
                "轻量会话".to_owned(),
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.new_session_iter_template = None;
                cx.notify();
            })),
        );
        for wf in workflows {
            let tid = wf.meta.id.clone();
            let orch_role_id = wf.meta.orchestrator_role_id.clone();
            let active = cur_tpl.as_deref() == Some(tid.as_str());
            let is_default = proj_default_wf.as_deref() == Some(tid.as_str());
            let label = if is_default {
                format!("{} (默认)", wf.meta.name)
            } else {
                wf.meta.name.clone()
            };
            let pid_for_role = project_id.to_owned();
            iter_row = iter_row.child(
                chip(
                    SharedString::from(format!("new-sess-iter-{tid}")),
                    active,
                    None,
                    label,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.new_session_iter_template = Some(tid.clone());
                    this.new_session_role_id = Some(orch_role_id.clone());
                    if let Some(role) = this
                        .service
                        .resolve_role_for_project(Some(&pid_for_role), &orch_role_id)
                        && let Some(a) = role.meta.agent
                        && this.service.is_agent_enabled(a)
                    {
                        this.session_agent = a;
                    }
                    cx.notify();
                })),
            );
        }

        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .child(field_label("协作流程", Some("自动带出对应编排者角色"), false))
                    .child(iter_row),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .child(field_label("角色", Some("可选 · 自动联动智能体与权限"), false))
                    .child(role_row),
            )
    }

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

        let multi_repos: Vec<String> = match self
            .new_session_repo_kind
            .as_ref()
            .filter(|(pid, _)| pid == project_id)
            .map(|(_, kind)| kind)
        {
            Some(RepoKind::MultiRepo(list)) => list.clone(),
            _ => Vec::new(),
        };
        let is_multi_repo = !multi_repos.is_empty();
        let repos_err = self.field_error(ModalErrorField::WorktreeRepos);
        let general_err = self.field_error(ModalErrorField::General);
        let use_worktree = self.new_session_workdir.is_worktree();
        let modal_size = if is_multi_repo && use_worktree {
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
                    .child(self.session_agent_picker(project_id, cx))
                    .child(self.session_role_and_iter_picker(project_id, cx))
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
                                            .bg(if !use_worktree {
                                                c(BG_ACTIVE)
                                            } else {
                                                c(BG_CHROME)
                                            })
                                            .border_1()
                                            .border_color(if !use_worktree {
                                                c(TEXT_MUTED)
                                            } else {
                                                c(BORDER_SUBTLE)
                                            })
                                            .hover(|s| {
                                                s.bg(if !use_worktree {
                                                    c(BG_ACTIVE)
                                                } else {
                                                    c(BG_CARD)
                                                })
                                            })
                                            .flex()
                                            .flex_col()
                                            .gap_1()
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.new_session_workdir =
                                                    crate::app_view::NewSessionWorkdir::ProjectRoot;
                                                this.modal_error = None;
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
                                                                        if !use_worktree {
                                                                            c(TEXT_PRIMARY)
                                                                        } else {
                                                                            c(TEXT_MUTED)
                                                                        },
                                                                    ),
                                                            )
                                                            .child(
                                                                div()
                                                                    .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                                                                    .font_weight(
                                                                        gpui::FontWeight::MEDIUM,
                                                                    )
                                                                    .text_color(
                                                                        if !use_worktree {
                                                                            c(TEXT_PRIMARY)
                                                                        } else {
                                                                            c(TEXT_SECONDARY)
                                                                        },
                                                                    )
                                                                    .child("项目主目录"),
                                                            ),
                                                    )
                                                    .when(!use_worktree, |d| {
                                                        d.child(
                                                            icon(IconName::Check, 13.0)
                                                                .text_color(c(TEXT_PRIMARY)),
                                                        )
                                                    }),
                                            )
                                            .child(
                                                div()
                                                    .text_size(crate::theme::text_caption())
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
                                            .bg(if use_worktree {
                                                c(BG_ACTIVE)
                                            } else {
                                                c(BG_CHROME)
                                            })
                                            .border_1()
                                            .border_color(if use_worktree {
                                                c(TEXT_MUTED)
                                            } else {
                                                c(BORDER_SUBTLE)
                                            })
                                            .hover(|s| {
                                                s.bg(if use_worktree {
                                                    c(BG_ACTIVE)
                                                } else {
                                                    c(BG_CARD)
                                                })
                                            })
                                            .flex()
                                            .flex_col()
                                            .gap_1()
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                if !this.new_session_workdir.is_worktree() {
                                                    this.new_session_workdir =
                                                        crate::app_view::NewSessionWorkdir::CreateWorktree;
                                                }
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
                                                                        if use_worktree {
                                                                            c(TEXT_PRIMARY)
                                                                        } else {
                                                                            c(TEXT_MUTED)
                                                                        },
                                                                    ),
                                                            )
                                                            .child(
                                                                div()
                                                                    .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                                                                    .font_weight(
                                                                        gpui::FontWeight::MEDIUM,
                                                                    )
                                                                    .text_color(
                                                                        if use_worktree {
                                                                            c(TEXT_PRIMARY)
                                                                        } else {
                                                                            c(TEXT_SECONDARY)
                                                                        },
                                                                    )
                                                                    .child("Git Worktree"),
                                                            ),
                                                    )
                                                    .when(use_worktree, |d| {
                                                        d.child(
                                                            icon(IconName::Check, 13.0)
                                                                .text_color(c(TEXT_PRIMARY)),
                                                        )
                                                    }),
                                            )
                                            .child(
                                                div()
                                                    .text_size(crate::theme::text_caption())
                                                    .text_color(c(TEXT_MUTED))
                                                    .child("独立分支与目录，多任务并行隔离"),
                                            ),
                                    ),
                            ),
                    )
                    .when(use_worktree, |d| {
                        let all_repos_for_select = multi_repos.clone();
                        let selected_count = self.selected_worktree_repos.len();
                        let total_count = multi_repos.len();
                        let existing_wts = self.service.list_project_worktrees(project_id);
                        let reusing_wt: Option<(String, String)> = self
                            .new_session_workdir
                            .reused()
                            .map(|(cwd, br)| (cwd.to_owned(), br.to_owned()));
                        let cur_base = self
                            .worktree_base_ref_input
                            .read(cx)
                            .value()
                            .trim()
                            .to_string();
                        let all_base_refs = self.worktree_base_refs.clone();
                        let base_ref_input = self.worktree_base_ref_input.clone();
                        let base_ref_width = self.worktree_base_ref_width.clone();
                        let fallback_pop_w = if is_multi_repo { 348.0 } else { 278.0 };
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
                                                                c(crate::theme::ACCENT_BLUE_BORDER)
                                                            } else {
                                                                c(BORDER_SUBTLE)
                                                            })
                                                            .text_size(crate::theme::text_caption())
                                                            .text_color(if reusing_wt.is_none() {
                                                                c(crate::theme::ACCENT_BLUE_TEXT)
                                                            } else {
                                                                c(TEXT_SECONDARY)
                                                            })
                                                            .on_click(cx.listener(
                                                                |this, _, _, cx| {
                                                                    this.new_session_workdir =
                                                                        crate::app_view::NewSessionWorkdir::CreateWorktree;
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
                                                                        c(crate::theme::ACCENT_BLUE_BORDER)
                                                                    } else {
                                                                        c(BORDER_SUBTLE)
                                                                    })
                                                                    .hover(|s| s.bg(c(BG_HOVER)))
                                                                    .text_size(
                                                                        crate::theme::text_caption(),
                                                                    )
                                                                    .text_color(if active {
                                                                        c(crate::theme::ACCENT_BLUE_TEXT)
                                                                    } else {
                                                                        c(TEXT_SECONDARY)
                                                                    })
                                                                    .on_click(cx.listener(
                                                                        move |this, _, _, cx| {
                                                                            this.new_session_workdir =
                                                                                crate::app_view::NewSessionWorkdir::ReuseWorktree {
                                                                                    cwd: cwd_c.clone(),
                                                                                    branch: br_c.clone(),
                                                                                };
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
                                            .text_size(crate::theme::text_caption())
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
                                                            let probe_slot = base_ref_width.clone();
                                                            div()
                                                                .relative()
                                                                .w_full()
                                                                .child(width_probe(probe_slot))
                                                                .child(
                                                                    Popover::new("wt-base-ref-popover")
                                                                        .anchor(Anchor::TopLeft)
                                                                        .appearance(false)
                                                                        .trigger_style(
                                                                            gpui::StyleRefinement::default()
                                                                                .w_full(),
                                                                        )
                                                                        .trigger(
                                                                            select_trigger_button(
                                                                                "wt-base-ref-trigger",
                                                                            )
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
                                                                                                        crate::theme::text_ui(),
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
                                                                            let searching =
                                                                                !q.is_empty()
                                                                                    && !exact_hit;
                                                                            let filtered: Vec<String> =
                                                                                if !searching {
                                                                                    all_base_refs
                                                                                        .clone()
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
                                                                            let sections =
                                                                                cluster_base_refs(
                                                                                    &filtered,
                                                                                );
                                                                            let collapsed = weak
                                                                                .upgrade()
                                                                                .map(|e| {
                                                                                    e.read(cx)
                                                                                        .worktree_base_collapsed_groups
                                                                                        .clone()
                                                                                })
                                                                                .unwrap_or_default();
                                                                            let measured =
                                                                                base_ref_width.get();
                                                                            let pop_w = if measured
                                                                                > 1.0
                                                                            {
                                                                                measured
                                                                            } else {
                                                                                fallback_pop_w
                                                                            };
                                                                            let pop_head =
                                                                                pop.clone();
                                                                            let weak_head =
                                                                                weak.clone();
                                                                            let pop_custom =
                                                                                pop.clone();
                                                                            let custom_val =
                                                                                cur.clone();
                                                                            let mut rows: Vec<
                                                                                AnyElement,
                                                                            > = Vec::new();
                                                                            let mut row_seq: usize =
                                                                                0;
                                                                            for (sec_idx, section) in
                                                                                sections
                                                                                    .into_iter()
                                                                                    .enumerate()
                                                                            {
                                                                                if sec_idx > 0 {
                                                                                    rows.push(
                                                                                        menu_divider()
                                                                                            .into_any_element(),
                                                                                    );
                                                                                }
                                                                                rows.push(
                                                                                    menu_section_header(
                                                                                        section.title,
                                                                                        Some(section.count),
                                                                                    )
                                                                                    .into_any_element(),
                                                                                );
                                                                                for entry in
                                                                                    section.entries
                                                                                {
                                                                                    match entry {
                                                                                        RefClusterEntry::Leaf(
                                                                                            item,
                                                                                        ) => {
                                                                                            let id = row_seq;
                                                                                            row_seq += 1;
                                                                                            rows.push(
                                                                                                render_base_ref_leaf_row(
                                                                                                    id,
                                                                                                    &item,
                                                                                                    &cur,
                                                                                                    false,
                                                                                                    &pop,
                                                                                                    &weak,
                                                                                                ),
                                                                                            );
                                                                                        }
                                                                                        RefClusterEntry::Folder {
                                                                                            key,
                                                                                            prefix,
                                                                                            items,
                                                                                        } => {
                                                                                            let is_expanded =
                                                                                                searching
                                                                                                    || !collapsed.contains(&key);
                                                                                            let has_selected =
                                                                                                items.iter().any(|it| it.full_ref == cur);
                                                                                            let folder_id = row_seq;
                                                                                            row_seq += 1;
                                                                                            let toggle_key = key.clone();
                                                                                            let weak_toggle = weak.clone();
                                                                                            rows.push(
                                                                                                div()
                                                                                                    .id(("wt-base-grp", folder_id))
                                                                                                    .px_2p5()
                                                                                                    .py_1()
                                                                                                    .rounded_lg()
                                                                                                    .cursor_pointer()
                                                                                                    .hover(|s| s.bg(c(BG_HOVER)))
                                                                                                    .flex()
                                                                                                    .items_center()
                                                                                                    .justify_between()
                                                                                                    .gap_2()
                                                                                                    .on_click(move |_, _, cx| {
                                                                                                        let key_c = toggle_key.clone();
                                                                                                        let _ = weak_toggle.update(cx, |app, cx| {
                                                                                                            if !app.worktree_base_collapsed_groups.remove(&key_c) {
                                                                                                                app.worktree_base_collapsed_groups.insert(key_c);
                                                                                                            }
                                                                                                            cx.notify();
                                                                                                        });
                                                                                                    })
                                                                                                    .child(
                                                                                                        div()
                                                                                                            .min_w_0()
                                                                                                            .flex()
                                                                                                            .items_center()
                                                                                                            .gap_1p5()
                                                                                                            .child(
                                                                                                                icon(
                                                                                                                    if is_expanded {
                                                                                                                        IconName::ChevronDown
                                                                                                                    } else {
                                                                                                                        IconName::ChevronRight
                                                                                                                    },
                                                                                                                    11.0,
                                                                                                                )
                                                                                                                .text_color(c(TEXT_MUTED)),
                                                                                                            )
                                                                                                            .child(
                                                                                                                icon(IconName::Folder, 12.0)
                                                                                                                    .text_color(if has_selected {
                                                                                                                        c(ACCENT_BLUE)
                                                                                                                    } else {
                                                                                                                        c(TEXT_SECONDARY)
                                                                                                                    }),
                                                                                                            )
                                                                                                            .child(
                                                                                                                div()
                                                                                                                    .truncate()
                                                                                                                    .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                                                                                                                    .font_weight(gpui::FontWeight::MEDIUM)
                                                                                                                    .text_color(c(TEXT_SECONDARY))
                                                                                                                    .child(prefix),
                                                                                                            ),
                                                                                                    )
                                                                                                    .child(
                                                                                                        div()
                                                                                                            .flex()
                                                                                                            .items_center()
                                                                                                            .gap_1p5()
                                                                                                            .when(has_selected && !is_expanded, |d| {
                                                                                                                d.child(
                                                                                                                    div()
                                                                                                                        .size(px(6.0))
                                                                                                                        .rounded_full()
                                                                                                                        .bg(c(ACCENT_BLUE)),
                                                                                                                )
                                                                                                            })
                                                                                                            .child(
                                                                                                                div()
                                                                                                                    .px_1p5()
                                                                                                                    .py(px(0.5))
                                                                                                                    .rounded_sm()
                                                                                                                    .bg(c(BG_PANEL))
                                                                                                                    .text_size(crate::theme::text_micro())
                                                                                                                    .text_color(c(TEXT_MUTED))
                                                                                                                    .child(format!("{}", items.len())),
                                                                                                            ),
                                                                                                    )
                                                                                                    .into_any_element(),
                                                                                            );
                                                                                            if is_expanded {
                                                                                                for item in items {
                                                                                                    let id = row_seq;
                                                                                                    row_seq += 1;
                                                                                                    rows.push(
                                                                                                        render_base_ref_leaf_row(
                                                                                                            id,
                                                                                                            &item,
                                                                                                            &cur,
                                                                                                            true,
                                                                                                            &pop,
                                                                                                            &weak,
                                                                                                        ),
                                                                                                    );
                                                                                                }
                                                                                            }
                                                                                        }
                                                                                    }
                                                                                }
                                                                            }
                                                                            menu_panel()
                                                                                .w(px(pop_w))
                                                                                .gap_1p5()
                                                                                .child(form_input(
                                                                                    &base_ref_input,
                                                                                    false,
                                                                                ))
                                                                                .child(
                                                                                    div()
                                                                                        .id("wt-base-ref-list")
                                                                                        .max_h(px(280.0))
                                                                                        .overflow_y_scroll()
                                                                                        .flex()
                                                                                        .flex_col()
                                                                                        .gap_0p5()
                                                                                        .when(searching, |list| {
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
                                                                                                            .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                                                                                                            .font_weight(gpui::FontWeight::MEDIUM)
                                                                                                            .text_color(c(crate::theme::ACCENT_BLUE_TEXT))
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
                                                                                                                .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                                                                                                                .font_weight(gpui::FontWeight::MEDIUM)
                                                                                                                .text_color(c(TEXT_PRIMARY))
                                                                                                                .child("当前 HEAD"),
                                                                                                        )
                                                                                                        .child(
                                                                                                            div()
                                                                                                                .text_size(crate::theme::text_caption())
                                                                                                                .text_color(c(TEXT_MUTED))
                                                                                                                .child("各仓库当前分支"),
                                                                                                        ),
                                                                                                )
                                                                                                .when(cur.is_empty(), |row| {
                                                                                                    row.child(icon(IconName::Check, 12.5).text_color(c(ACCENT_BLUE)))
                                                                                                }),
                                                                                        )
                                                                                        .children(rows),
                                                                                )
                                                                        }),
                                                                )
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
                                                                                TEXT_ON_PRIMARY,
                                                                            )),
                                                                    )
                                                                }),
                                                        )
                                                        .child(
                                                            div()
                                                                .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                                                                .text_color(c(TEXT_PRIMARY))
                                                                .child(
                                                                    "创建前先 git fetch 拉取最新远端代码",
                                                                ),
                                                        ),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(crate::theme::text_caption())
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
                                                                    .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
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
                                                                            .text_size(crate::theme::text_caption())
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
                                                                    .text_size(crate::theme::text_caption())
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
                                                                    .text_size(crate::theme::text_caption())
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
                                                            .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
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
                                                    .text_size(crate::theme::text_caption())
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
            .flex_col()
            .gap_1p5()
            .child(field_label("智能体", None, false))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .children(settings.enabled().map(|kind| {
                        let selected = self.session_agent == kind;
                        let project = project_id.to_owned();
                        let report = self.service.agent_report(kind, Some(project_id));
                        let tip_text = format!("{} · {}", kind.name(), report.state());
                        div()
                            .id(SharedString::from(format!("choose-{}", kind.id())))
                            .h(px(32.0))
                            .px_3()
                            .rounded(px(RADIUS_MD))
                            .cursor_pointer()
                            .bg(c(if selected {
                                ACCENT_BLUE_BG
                            } else {
                                BG_INPUT
                            }))
                            .border_1()
                            .border_color(c(if selected {
                                ACCENT_BLUE_BORDER
                            } else {
                                BORDER_SUBTLE
                            }))
                            .hover(move |s| {
                                if selected {
                                    s.border_color(c(ACCENT_BLUE))
                                } else {
                                    s.bg(c(BG_HOVER)).border_color(c(BORDER_STRONG))
                                }
                            })
                            .tooltip(move |window, cx| {
                                gpui_component::tooltip::Tooltip::new(tip_text.clone())
                                    .build(window, cx)
                            })
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .text_size(text_caption())
                            .font_weight(if selected {
                                gpui::FontWeight::MEDIUM
                            } else {
                                gpui::FontWeight::NORMAL
                            })
                            .text_color(c(if selected {
                                TEXT_PRIMARY
                            } else {
                                TEXT_SECONDARY
                            }))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if this.creating_session {
                                    return;
                                }
                                this.session_agent = kind;
                                if matches!(
                                    this.active_modal,
                                    Some(ActiveModal::ImportNative { .. })
                                ) {
                                    this.query_history(project.clone(), cx);
                                }
                                cx.notify();
                            }))
                            .child(crate::theme::agent_icon(kind, 15.0))
                            .child(kind.name())
                            .when(selected, |d| {
                                d.child(icon(IconName::Check, 12.0).text_color(c(ACCENT_BLUE)))
                            })
                    })),
            )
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
                                        .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                                        .font_weight(gpui::FontWeight::MEDIUM)
                                        .text_color(c(TEXT_SECONDARY))
                                        .child("暂无可导入的历史对话"),
                                )
                                .child(
                                    div()
                                        .text_size(crate::theme::text_caption())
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
                                                .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                                                .font_weight(gpui::FontWeight::MEDIUM)
                                                .text_color(c(TEXT_PRIMARY))
                                                .truncate()
                                                .child(title),
                                        )
                                        .child(
                                            div()
                                                .text_size(crate::theme::text_caption())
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
                                        .text_size(crate::theme::text_caption())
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
                            .text_size(crate::theme::text_caption())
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

#[derive(Debug, Clone, PartialEq, Eq)]
struct RefClusterItem {
    full_ref: String,
    display_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum RefClusterEntry {
    Leaf(RefClusterItem),
    Folder {
        key: String,
        prefix: String,
        items: Vec<RefClusterItem>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct RefSection {
    title: &'static str,
    count: usize,
    entries: Vec<RefClusterEntry>,
}

fn trunk_rank(name: &str) -> usize {
    match name {
        "main" => 0,
        "master" => 1,
        "develop" => 2,
        "dev" => 3,
        _ => 10,
    }
}

fn build_ref_section(
    scope: &'static str,
    title: &'static str,
    raw_items: Vec<(String, String)>,
) -> Option<RefSection> {
    if raw_items.is_empty() {
        return None;
    }
    let count = raw_items.len();
    let mut root_leaves: Vec<RefClusterItem> = Vec::new();
    // Preserve first-seen recency order of slash prefixes (`change/`, `feat/`, ...).
    let mut prefix_order: Vec<String> = Vec::new();
    let mut prefix_groups: std::collections::HashMap<String, Vec<(String, String)>> =
        std::collections::HashMap::new();

    for (full_ref, local_name) in raw_items {
        if let Some((prefix, rest)) = local_name.split_once('/')
            && !prefix.is_empty()
            && !rest.is_empty()
        {
            if !prefix_groups.contains_key(prefix) {
                prefix_order.push(prefix.to_owned());
            }
            prefix_groups
                .entry(prefix.to_owned())
                .or_default()
                .push((full_ref, rest.to_owned()));
        } else {
            root_leaves.push(RefClusterItem {
                full_ref,
                display_name: local_name,
            });
        }
    }

    root_leaves.sort_by_key(|item| trunk_rank(&item.display_name));

    let mut entries: Vec<RefClusterEntry> =
        root_leaves.into_iter().map(RefClusterEntry::Leaf).collect();
    let mut single_prefixed: Vec<RefClusterEntry> = Vec::new();

    for prefix in prefix_order {
        let Some(group) = prefix_groups.remove(&prefix) else {
            continue;
        };
        if group.len() >= 2 {
            let items = group
                .into_iter()
                .map(|(full_ref, rest)| RefClusterItem {
                    full_ref,
                    display_name: rest,
                })
                .collect();
            entries.push(RefClusterEntry::Folder {
                key: format!("{scope}:{prefix}"),
                prefix: format!("{prefix}/"),
                items,
            });
        } else if let Some((full_ref, rest)) = group.into_iter().next() {
            single_prefixed.push(RefClusterEntry::Leaf(RefClusterItem {
                full_ref,
                display_name: format!("{prefix}/{rest}"),
            }));
        }
    }
    entries.extend(single_prefixed);

    Some(RefSection {
        title,
        count,
        entries,
    })
}

/// Clusters flat Git refs into `本地分支` and `远端分支 · origin` sections,
/// putting trunk branches first and folding `>= 2` slash-prefixed siblings into folders.
fn cluster_base_refs(refs: &[String]) -> Vec<RefSection> {
    let mut local_items = Vec::new();
    let mut remote_items = Vec::new();
    for r in refs {
        if let Some(stripped) = r.strip_prefix("origin/") {
            remote_items.push((r.clone(), stripped.to_owned()));
        } else {
            local_items.push((r.clone(), r.clone()));
        }
    }
    let mut sections = Vec::new();
    if let Some(local) = build_ref_section("local", "本地分支", local_items) {
        sections.push(local);
    }
    if let Some(remote) = build_ref_section("origin", "远端分支 · origin", remote_items) {
        sections.push(remote);
    }
    sections
}

fn render_base_ref_leaf_row(
    id: usize,
    item: &RefClusterItem,
    cur: &str,
    indented: bool,
    pop: &gpui::Entity<PopoverState>,
    weak: &WeakEntity<AioApp>,
) -> AnyElement {
    let is_sel = cur == item.full_ref;
    let val = item.full_ref.clone();
    let pop_c = pop.clone();
    let weak_c = weak.clone();
    let label_el = if !indented
        && let Some((prefix, rest)) = item.display_name.split_once('/')
    {
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .overflow_hidden()
            .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
            .child(
                div()
                    .flex_shrink_0()
                    .text_color(c(TEXT_MUTED))
                    .child(format!("{prefix}/")),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(c(TEXT_PRIMARY))
                    .child(rest.to_owned()),
            )
            .into_any_element()
    } else {
        div()
            .flex_1()
            .min_w_0()
            .truncate()
            .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
            .text_color(c(TEXT_PRIMARY))
            .child(item.display_name.clone())
            .into_any_element()
    };

    div()
        .id(("wt-base-opt", id))
        .pl(if indented { px(24.0) } else { px(10.0) })
        .pr_2p5()
        .py_1p5()
        .rounded_lg()
        .cursor_pointer()
        .bg(if is_sel { c(BG_ACTIVE) } else { c(BG_CARD) })
        .hover(|s| s.bg(c(BG_HOVER)))
        .flex()
        .items_center()
        .justify_between()
        .gap_2()
        .on_click(move |_, window: &mut Window, cx| {
            let chosen = val.clone();
            pop_c.update(cx, |st, cx| {
                st.dismiss(window, cx);
            });
            let _ = weak_c.update(cx, |app, cx| {
                if chosen.starts_with("origin/") {
                    app.worktree_fetch_remote = true;
                }
                app.worktree_base_ref_input.update(cx, |st, cx| {
                    st.set_value(chosen, window, cx);
                });
                cx.notify();
            });
        })
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap_1p5()
                .child(icon(IconName::GitBranch, 11.5).text_color(if is_sel {
                    c(ACCENT_BLUE)
                } else {
                    c(TEXT_MUTED)
                }))
                .child(label_el),
        )
        .when(is_sel, |d| {
            d.child(icon(IconName::Check, 12.5).text_color(c(ACCENT_BLUE)))
        })
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clusters_base_refs_into_local_and_origin_sections_with_prefix_folders() {
        let refs: Vec<String> = vec![
            "change/CHG-20261221-69K42B",
            "origin/change/CHG-20261221-69K42B",
            "master",
            "origin/master",
            "change/CHG-20261214-VB9HKV",
            "origin/change/CHG-20261214-VB9HKV",
            "feat/plugin-platform-scaffold",
            "origin/feat/plugin-platform-scaffold",
        ]
        .into_iter()
        .map(String::from)
        .collect();

        let sections = cluster_base_refs(&refs);
        assert_eq!(sections.len(), 2);
        assert_eq!(sections[0].title, "本地分支");
        assert_eq!(sections[0].count, 4);
        assert_eq!(
            sections[0].entries,
            vec![
                RefClusterEntry::Leaf(RefClusterItem {
                    full_ref: "master".into(),
                    display_name: "master".into(),
                }),
                RefClusterEntry::Folder {
                    key: "local:change".into(),
                    prefix: "change/".into(),
                    items: vec![
                        RefClusterItem {
                            full_ref: "change/CHG-20261221-69K42B".into(),
                            display_name: "CHG-20261221-69K42B".into(),
                        },
                        RefClusterItem {
                            full_ref: "change/CHG-20261214-VB9HKV".into(),
                            display_name: "CHG-20261214-VB9HKV".into(),
                        },
                    ],
                },
                RefClusterEntry::Leaf(RefClusterItem {
                    full_ref: "feat/plugin-platform-scaffold".into(),
                    display_name: "feat/plugin-platform-scaffold".into(),
                }),
            ]
        );

        assert_eq!(sections[1].title, "远端分支 · origin");
        assert_eq!(sections[1].count, 4);
        assert_eq!(
            sections[1].entries[0],
            RefClusterEntry::Leaf(RefClusterItem {
                full_ref: "origin/master".into(),
                display_name: "master".into(),
            })
        );
        assert!(matches!(
            &sections[1].entries[1],
            RefClusterEntry::Folder { key, prefix, items }
            if key == "origin:change" && prefix == "change/" && items.len() == 2
        ));
    }
}
