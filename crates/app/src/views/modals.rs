use aio_agent_agy::{RepoKind, worktree::detect_repo_kind_local};
use aio_platform::ExecutionEnv;
use gpui::{
    BoxShadow, Context, Entity, InteractiveElement, IntoElement, MouseButton, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, div, hsla, point,
    prelude::FluentBuilder as _, px, relative,
};
use gpui_component::Sizable as _;
use gpui_component::input::{Input, InputState};

use crate::app_view::{ActiveModal, AioApp, DomainTab, ModalErrorField};
use crate::theme::{
    ACCENT_AMBER, ACCENT_AMBER_BG, ACCENT_BLUE, ACCENT_BLUE_BG, ACCENT_GREEN, ACCENT_RED,
    BG_ACTIVE, BG_CANVAS, BG_CARD, BG_CHROME, BG_HOVER, BG_INPUT, BG_PANEL, BORDER_STRONG,
    BORDER_SUBTLE, IconName, ModalSize, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, c, format_pct,
    format_pct_int, format_tokens, icon, tip,
};

impl AioApp {
    pub fn render_active_modal(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(modal) = self.active_modal.clone() else {
            return div().into_any_element();
        };

        let body = match modal {
            ActiveModal::AddProject => self.render_add_project_modal(cx).into_any_element(),
            ActiveModal::NewSession { project_id } => self
                .render_new_session_modal(&project_id, cx)
                .into_any_element(),
            ActiveModal::ImportNative { project_id } => self
                .render_import_native_modal(&project_id, cx)
                .into_any_element(),
            ActiveModal::CommandPalette => {
                self.render_command_palette_modal(cx).into_any_element()
            }
            ActiveModal::Usage => self.render_usage_modal(cx).into_any_element(),
        };

        div()
            .id("aio-modal-backdrop")
            .absolute()
            .inset_0()
            .bg(hsla(0.0, 0.0, 0.0, 0.56))
            .flex()
            .items_center()
            .justify_center()
            .p_6()
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| {
                this.close_modal(cx);
            }))
            .child(body)
            .into_any_element()
    }

    fn render_modal_header(
        &self,
        title: &'static str,
        subtitle: Option<String>,
        close_id: &'static str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        div()
            .px_5()
            .py_4()
            .border_b_1()
            .border_color(c(BORDER_SUBTLE))
            .flex()
            .items_start()
            .justify_between()
            .gap_3()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .min_w_0()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(c(TEXT_PRIMARY))
                            .child(title),
                    )
                    .when_some(subtitle, |d, sub| {
                        d.child(
                            div()
                                .text_size(px(11.0))
                                .text_color(c(TEXT_MUTED))
                                .truncate()
                                .child(sub),
                        )
                    }),
            )
            .child(
                div()
                    .id(close_id)
                    .w(px(26.0))
                    .h(px(26.0))
                    .rounded_md()
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(|s| s.bg(c(BG_HOVER)))
                    .on_click(cx.listener(|this, _, _, cx| this.close_modal(cx)))
                    .child(icon(IconName::X, 14.0).text_color(c(TEXT_MUTED))),
            )
    }

    fn field_error(&self, field: ModalErrorField) -> Option<String> {
        self.modal_error
            .as_ref()
            .filter(|e| e.field == field)
            .map(|e| e.message.clone())
    }

    fn render_add_project_modal(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let current_dir = self.project_path_input.read(cx).value().to_string();
        let subdirs = list_subdirectories(&current_dir, self.show_hidden_dirs);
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
                                                        .text_size(px(11.0))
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
                                        .text_xs()
                                        .text_color(c(TEXT_MUTED))
                                        .child("当前路径下无可进入的子目录"),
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
                                                        .text_xs()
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
                                                    .text_size(px(10.0))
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
                                                    .text_size(px(10.0))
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
                                div()
                                    .id("modal-cancel-add-proj")
                                    .h(px(32.0))
                                    .px_3()
                                    .rounded_md()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(c(BG_HOVER)).text_color(c(TEXT_PRIMARY)))
                                    .flex()
                                    .items_center()
                                    .text_xs()
                                    .text_color(c(TEXT_SECONDARY))
                                    .on_click(cx.listener(|this, _, _, cx| this.close_modal(cx)))
                                    .child("取消"),
                            )
                            .child(
                                div()
                                    .id("modal-confirm-add-proj")
                                    .h(px(32.0))
                                    .px_4()
                                    .rounded_md()
                                    .bg(c(ACCENT_BLUE))
                                    .hover(|s| s.opacity(0.92))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(c(TEXT_PRIMARY))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.confirm_add_project(window, cx);
                                    }))
                                    .child("添加项目"),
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
            .text_xs()
            .text_color(if active {
                c(TEXT_PRIMARY)
            } else {
                c(TEXT_SECONDARY)
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                this.new_project_env = env.clone();
                cx.notify();
            }))
            .child(label.to_string())
            .when(active, |d| {
                d.child(icon(IconName::Check, 11.0).text_color(c(TEXT_SECONDARY)))
            })
    }

    fn render_new_session_modal(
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

        let health = self.service.cli_health();
        let agy_ver = health
            .version
            .as_deref()
            .map(|v| format!("v{v}"))
            .unwrap_or_else(|| {
                if health.installed {
                    "已就绪".to_string()
                } else {
                    "未检测到".to_string()
                }
            });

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
                    .child(
                        // Monochrome Agent selector
                        div()
                            .flex()
                            .flex_col()
                            .gap_1p5()
                            .child(field_label("Agent", None, false))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .id("agent-provider-agy")
                                            .h(px(34.0))
                                            .px_3()
                                            .rounded_md()
                                            .bg(c(BG_ACTIVE))
                                            .border_1()
                                            .border_color(c(TEXT_MUTED))
                                            .flex()
                                            .items_center()
                                            .gap_2()
                                            .child(
                                                div()
                                                    .w(px(6.0))
                                                    .h(px(6.0))
                                                    .rounded_full()
                                                    .bg(if health.installed {
                                                        c(ACCENT_GREEN)
                                                    } else {
                                                        c(ACCENT_RED)
                                                    }),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .font_weight(gpui::FontWeight::MEDIUM)
                                                    .text_color(c(TEXT_PRIMARY))
                                                    .child("Agy"),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(11.0))
                                                    .text_color(c(TEXT_MUTED))
                                                    .child(agy_ver),
                                            )
                                            .child(
                                                icon(IconName::Check, 12.0)
                                                    .text_color(c(TEXT_SECONDARY)),
                                            ),
                                    ),
                            ),
                    )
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
                                                    .text_size(px(11.0))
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
                                                    .text_size(px(11.0))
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
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap_1p5()
                                        .child(field_label("分支名", Some("留空自动生成"), false))
                                        .child(form_input(&self.worktree_branch_input, false)),
                                )
                                .when(is_multi_repo, |inner| {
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
                                                                            .text_size(px(11.0))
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
                                                                    .text_size(px(11.0))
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
                                                                    .text_size(px(11.0))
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
                                                    .text_size(px(11.0))
                                                    .text_color(c(TEXT_MUTED))
                                                    .child("未勾选目录以只读软链挂载，保持项目结构完整"),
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
                                div()
                                    .id("modal-cancel-new-sess")
                                    .h(px(32.0))
                                    .px_3()
                                    .rounded_md()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(c(BG_HOVER)).text_color(c(TEXT_PRIMARY)))
                                    .flex()
                                    .items_center()
                                    .text_xs()
                                    .text_color(c(TEXT_SECONDARY))
                                    .on_click(cx.listener(|this, _, _, cx| this.close_modal(cx)))
                                    .child("取消"),
                            )
                            .child(
                                div()
                                    .id("modal-confirm-new-sess")
                                    .h(px(32.0))
                                    .px_4()
                                    .rounded_md()
                                    .bg(c(ACCENT_BLUE))
                                    .hover(|s| s.opacity(0.92))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(c(TEXT_PRIMARY))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.confirm_create_session(
                                            pid_confirm.clone(),
                                            window,
                                            cx,
                                        );
                                    }))
                                    .child("创建会话"),
                            ),
                    ),
            )
    }

    fn render_import_native_modal(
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
                // Fixed-height body so loading, empty, and loaded states have identical geometry (zero jump)
                div()
                    .h(px(400.0))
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
                                        .text_size(px(11.0))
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
                                                .text_size(px(11.0))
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
                                        .text_size(px(11.0))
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
                            .text_size(px(11.0))
                            .text_color(c(TEXT_MUTED))
                            .child(footer_status),
                    )
                    .child(
                        div()
                            .id("modal-close-import-footer")
                            .h(px(30.0))
                            .px_3()
                            .rounded_md()
                            .cursor_pointer()
                            .hover(|s| s.bg(c(BG_HOVER)).text_color(c(TEXT_PRIMARY)))
                            .flex()
                            .items_center()
                            .text_xs()
                            .text_color(c(TEXT_SECONDARY))
                            .on_click(cx.listener(|this, _, _, cx| this.close_modal(cx)))
                            .child("关闭"),
                    ),
            )
    }

    fn render_command_palette_modal(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let query = self.search_input.read(cx).value().to_lowercase();
        let sessions: Vec<_> = self
            .service
            .list_sessions(None)
            .into_iter()
            .filter(|s| query.is_empty() || s.title.to_lowercase().contains(&query))
            .take(8)
            .collect();

        div()
            .w(px(ModalSize::Md.width_px()))
            .max_w_full()
            .rounded_xl()
            .bg(c(BG_PANEL))
            .border_1()
            .border_color(c(BORDER_STRONG))
            .shadow(modal_shadow())
            .flex()
            .flex_col()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .px_4()
                    .h(px(46.0))
                    .border_b_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .items_center()
                    .gap_2p5()
                    .child(icon(IconName::Search, 14.0).text_color(c(TEXT_MUTED)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Input::new(&self.search_input).small().appearance(false)),
                    )
                    .child(
                        div()
                            .px_1p5()
                            .py_0p5()
                            .rounded_sm()
                            .bg(c(BG_CHROME))
                            .border_1()
                            .border_color(c(BORDER_SUBTLE))
                            .text_size(px(10.0))
                            .text_color(c(TEXT_MUTED))
                            .child("Esc"),
                    ),
            )
            .child(
                // Fixed-height palette list so typing never bounces modal height
                div()
                    .h(px(340.0))
                    .id("modal-palette-scroll")
                    .overflow_y_scroll()
                    .p_3()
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
                                    .px_2()
                                    .text_size(px(11.0))
                                    .text_color(c(TEXT_MUTED))
                                    .child("快速操作"),
                            )
                            .child(
                                div()
                                    .id("pal-add-project")
                                    .h(px(32.0))
                                    .px_2p5()
                                    .rounded_md()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(c(BG_CARD)))
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .text_xs()
                                    .text_color(c(TEXT_PRIMARY))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.open_add_project_modal(window, cx);
                                    }))
                                    .child(
                                        icon(IconName::FolderPlus, 13.0)
                                            .text_color(c(TEXT_SECONDARY)),
                                    )
                                    .child("添加项目"),
                            )
                            .child(
                                div()
                                    .id("pal-new-session")
                                    .h(px(32.0))
                                    .px_2p5()
                                    .rounded_md()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(c(BG_CARD)))
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .text_xs()
                                    .text_color(c(TEXT_PRIMARY))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.open_new_session_modal_for_current(window, cx);
                                    }))
                                    .child(icon(IconName::Plus, 13.0).text_color(c(TEXT_SECONDARY)))
                                    .child("新建会话"),
                            )
                            .child(
                                div()
                                    .id("pal-usage")
                                    .h(px(32.0))
                                    .px_2p5()
                                    .rounded_md()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(c(BG_CARD)))
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .text_xs()
                                    .text_color(c(TEXT_PRIMARY))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.open_usage_modal(cx);
                                    }))
                                    .child(
                                        icon(IconName::Activity, 13.0)
                                            .text_color(c(TEXT_SECONDARY)),
                                    )
                                    .child("查看用量与配额 (/usage)"),
                            )
                            .child(
                                div()
                                    .id("pal-settings")
                                    .h(px(32.0))
                                    .px_2p5()
                                    .rounded_md()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(c(BG_CARD)))
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .text_xs()
                                    .text_color(c(TEXT_PRIMARY))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.close_modal(cx);
                                        this.domain = DomainTab::Settings;
                                        cx.notify();
                                    }))
                                    .child(
                                        icon(IconName::Settings, 13.0)
                                            .text_color(c(TEXT_SECONDARY)),
                                    )
                                    .child("打开环境健康与配额设置"),
                            ),
                    )
                    .when(!sessions.is_empty(), |d| {
                        d.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(
                                    div()
                                        .px_2()
                                        .text_size(px(11.0))
                                        .text_color(c(TEXT_MUTED))
                                        .child("切换会话"),
                                )
                                .children(sessions.into_iter().map(|s| {
                                    let sid = s.id.clone();
                                    let pid = s.project_id.clone();
                                    div()
                                        .id(SharedString::from(format!("pal-sess-{}", s.id)))
                                        .h(px(32.0))
                                        .px_2p5()
                                        .rounded_md()
                                        .cursor_pointer()
                                        .hover(|st| st.bg(c(BG_CARD)))
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .text_xs()
                                        .text_color(c(TEXT_PRIMARY))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.close_modal(cx);
                                            this.domain = DomainTab::Agent;
                                            this.selected_project_id = Some(pid.clone());
                                            this.expanded_projects.insert(pid.clone());
                                            this.select_session(sid.clone(), cx);
                                        }))
                                        .child(s.title)
                                        .child(
                                            div()
                                                .text_size(px(11.0))
                                                .text_color(c(TEXT_MUTED))
                                                .child(s.status.display_zh()),
                                        )
                                })),
                        )
                    }),
            )
    }

    fn render_usage_modal(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let snap = self.current_snapshot();
        let health = self.service.cli_health();
        let quota = self.service.quota();

        let (ctx_used, ctx_size, in_tok, out_tok, thought_tok, cached_tok, sess_title) = match &snap
        {
            Some(s) => (
                s.record.context_used,
                s.record.context_size,
                s.record.total_input_tokens,
                s.record.total_output_tokens,
                s.record.total_thought_tokens,
                s.record.total_cached_tokens,
                Some(s.record.title.clone()),
            ),
            None => (0, 0, 0, 0, 0, 0, None),
        };
        let ctx_ratio = if ctx_size > 0 {
            (ctx_used as f64 / ctx_size as f64).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let ctx_bar_color = if ctx_ratio > 0.85 {
            c(ACCENT_RED)
        } else if ctx_ratio > 0.65 {
            c(ACCENT_AMBER)
        } else {
            c(ACCENT_BLUE)
        };

        let tier_label = health
            .tier_name
            .clone()
            .unwrap_or_else(|| "本机账户".to_string());
        let subtitle = match sess_title {
            Some(title) => Some(format!("{title}  ·  {tier_label}")),
            None => Some(tier_label),
        };
        let fetched_hint = quota
            .as_ref()
            .map(|q| format!("更新于 {}", q.fetched_at))
            .unwrap_or_else(|| "正在获取最新配额...".to_string());

        let stat_cell = |label: &'static str, value: String| {
            div()
                .flex_1()
                .px_3()
                .py_2()
                .rounded_md()
                .bg(c(BG_PANEL))
                .border_1()
                .border_color(c(BORDER_SUBTLE))
                .flex()
                .flex_col()
                .gap_0p5()
                .child(
                    div()
                        .text_size(px(10.0))
                        .text_color(c(TEXT_MUTED))
                        .child(label),
                )
                .child(
                    div()
                        .text_xs()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(c(TEXT_PRIMARY))
                        .child(value),
                )
        };

        div()
            .w(px(ModalSize::Md.width_px()))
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
                "用量与配额",
                subtitle,
                "modal-close-usage",
                cx,
            ))
            .child(
                div()
                    .p_5()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .child(
                        // Session Context & Token Summary Card
                        div()
                            .p_4()
                            .rounded_lg()
                            .bg(c(BG_CHROME))
                            .border_1()
                            .border_color(c(BORDER_SUBTLE))
                            .flex()
                            .flex_col()
                            .gap_3()
                            .child(
                                div()
                                    .flex()
                                    .items_baseline()
                                    .justify_between()
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(gpui::FontWeight::MEDIUM)
                                            .text_color(c(TEXT_SECONDARY))
                                            .child("当前会话上下文"),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_baseline()
                                            .gap_2()
                                            .child(
                                                div()
                                                    .text_size(px(11.0))
                                                    .text_color(c(TEXT_MUTED))
                                                    .child(format!(
                                                        "{} / {}",
                                                        format_tokens(ctx_used),
                                                        if ctx_size > 0 {
                                                            format_tokens(ctx_size)
                                                        } else {
                                                            "1.00M".to_string()
                                                        }
                                                    )),
                                            )
                                            .child(
                                                div()
                                                    .text_sm()
                                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                                    .text_color(c(TEXT_PRIMARY))
                                                    .child(format_pct(ctx_ratio)),
                                            ),
                                    ),
                            )
                            .child(usage_bar(ctx_ratio as f32, ctx_bar_color))
                            .child(
                                div()
                                    .flex()
                                    .gap_2()
                                    .child(stat_cell("输入 Token", format_tokens(in_tok)))
                                    .child(stat_cell("输出 Token", format_tokens(out_tok)))
                                    .child(stat_cell("思考 Token", format_tokens(thought_tok)))
                                    .child(stat_cell("缓存命中", format_tokens(cached_tok))),
                            ),
                    )
                    .child(
                        // Account Quota Card (fixed min height so loading -> loaded doesn't jump)
                        div()
                            .min_h(px(184.0))
                            .p_4()
                            .rounded_lg()
                            .bg(c(BG_CHROME))
                            .border_1()
                            .border_color(c(BORDER_SUBTLE))
                            .flex()
                            .flex_col()
                            .gap_3()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(gpui::FontWeight::MEDIUM)
                                            .text_color(c(TEXT_SECONDARY))
                                            .child("账户配额（剩余可用）"),
                                    )
                                    .child(
                                        div()
                                            .id("usage-modal-refresh-btn")
                                            .h(px(24.0))
                                            .px_2()
                                            .rounded_sm()
                                            .cursor_pointer()
                                            .hover(|s| {
                                                s.bg(c(BG_HOVER)).text_color(c(TEXT_PRIMARY))
                                            })
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .text_size(px(11.0))
                                            .text_color(c(TEXT_SECONDARY))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                let env = this.current_project_env();
                                                this.service.spawn_refresh_quota(env);
                                                cx.notify();
                                            }))
                                            .child(
                                                icon(IconName::RefreshCw, 11.0)
                                                    .text_color(c(TEXT_SECONDARY)),
                                            )
                                            .child("刷新"),
                                    ),
                            )
                            .when(quota.is_none(), |d| {
                                d.children((0..2).map(|_| {
                                    div()
                                        .p_3()
                                        .rounded_md()
                                        .bg(c(BG_PANEL))
                                        .border_1()
                                        .border_color(c(BORDER_SUBTLE))
                                        .flex()
                                        .flex_col()
                                        .gap_2()
                                        .child(
                                            div()
                                                .w(px(120.0))
                                                .h(px(10.0))
                                                .rounded_sm()
                                                .bg(c(BG_CARD)),
                                        )
                                        .child(
                                            div()
                                                .w_full()
                                                .h(px(6.0))
                                                .rounded_full()
                                                .bg(c(BG_CARD)),
                                        )
                                }))
                            })
                            .when_some(quota, |d, q| {
                                d.children(q.groups.into_iter().map(|g| {
                                    div()
                                        .p_3()
                                        .rounded_md()
                                        .bg(c(BG_PANEL))
                                        .border_1()
                                        .border_color(c(BORDER_SUBTLE))
                                        .flex()
                                        .flex_col()
                                        .gap_2p5()
                                        .child(
                                            div()
                                                .text_xs()
                                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                                .text_color(c(TEXT_PRIMARY))
                                                .child(g.name),
                                        )
                                        .children(g.buckets.into_iter().map(|b| {
                                            let bar_color = if b.remaining_fraction < 0.15 {
                                                c(ACCENT_RED)
                                            } else if b.remaining_fraction < 0.35 {
                                                c(ACCENT_AMBER)
                                            } else {
                                                c(ACCENT_GREEN)
                                            };
                                            let reset_label = b
                                                .reset_time
                                                .filter(|s| !s.is_empty())
                                                .map(|r| format!("重置: {r}"));
                                            div()
                                                .flex()
                                                .flex_col()
                                                .gap_1()
                                                .child(
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .justify_between()
                                                        .gap_2()
                                                        .text_size(px(11.0))
                                                        .child(
                                                            div()
                                                                .flex()
                                                                .items_center()
                                                                .gap_2()
                                                                .child(
                                                                    div()
                                                                        .text_color(c(
                                                                            TEXT_SECONDARY,
                                                                        ))
                                                                        .child(b.window),
                                                                )
                                                                .when_some(
                                                                    reset_label,
                                                                    |row, reset| {
                                                                        row.child(
                                                                            div()
                                                                                .text_size(px(
                                                                                    10.0,
                                                                                ))
                                                                                .text_color(c(
                                                                                    TEXT_MUTED,
                                                                                ))
                                                                                .child(reset),
                                                                        )
                                                                    },
                                                                ),
                                                        )
                                                        .child(
                                                            div()
                                                                .font_weight(
                                                                    gpui::FontWeight::SEMIBOLD,
                                                                )
                                                                .text_color(c(TEXT_PRIMARY))
                                                                .child(format_pct_int(
                                                                    b.remaining_fraction,
                                                                )),
                                                        ),
                                                )
                                                .child(usage_bar(
                                                    b.remaining_fraction as f32,
                                                    bar_color,
                                                ))
                                        }))
                                }))
                            }),
                    ),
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
                            .text_size(px(11.0))
                            .text_color(c(TEXT_MUTED))
                            .child(fetched_hint),
                    )
                    .child(
                        div()
                            .id("modal-close-usage-footer")
                            .h(px(30.0))
                            .px_3()
                            .rounded_md()
                            .cursor_pointer()
                            .hover(|s| s.bg(c(BG_HOVER)).text_color(c(TEXT_PRIMARY)))
                            .flex()
                            .items_center()
                            .text_xs()
                            .text_color(c(TEXT_SECONDARY))
                            .on_click(cx.listener(|this, _, _, cx| this.close_modal(cx)))
                            .child("关闭"),
                    ),
            )
    }
}

fn usage_bar(fraction: f32, fill: gpui::Hsla) -> impl IntoElement {
    let clamped = fraction.clamp(0.0, 1.0);
    div()
        .w_full()
        .h(px(5.0))
        .rounded_full()
        .bg(c(BG_CARD))
        .overflow_hidden()
        .child(div().h_full().w(relative(clamped)).rounded_full().bg(fill))
}

fn form_input(state: &Entity<InputState>, has_error: bool) -> impl IntoElement {
    div()
        .h(px(34.0))
        .w_full()
        .px_2p5()
        .rounded_md()
        .bg(c(BG_INPUT))
        .border_1()
        .border_color(if has_error {
            c(ACCENT_RED)
        } else {
            c(BORDER_SUBTLE)
        })
        .hover(|s| {
            s.border_color(if has_error {
                c(ACCENT_RED)
            } else {
                c(BORDER_STRONG)
            })
        })
        .flex()
        .items_center()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(Input::new(state).small().appearance(false)),
        )
}

fn field_label(label: &'static str, hint: Option<&'static str>, required: bool) -> impl IntoElement {
    field_label_with_error(label, hint, required, None)
}

fn field_label_with_error(
    label: &'static str,
    hint: Option<&'static str>,
    required: bool,
    error: Option<String>,
) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap_2()
        .child(
            div()
                .flex()
                .items_center()
                .gap_1()
                .text_xs()
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(c(TEXT_SECONDARY))
                .child(label)
                .when(required, |d| {
                    d.child(div().text_color(c(ACCENT_RED)).child("*"))
                }),
        )
        .when_some(error, |d, err| {
            d.child(
                div()
                    .text_size(px(11.0))
                    .text_color(c(ACCENT_RED))
                    .child(err),
            )
        })
        .when_some(hint, |d, h| {
            d.child(div().text_size(px(11.0)).text_color(c(TEXT_MUTED)).child(h))
        })
}

fn inline_error(err: Option<String>) -> impl IntoElement {
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .items_center()
        .gap_1p5()
        .when_some(err, |d, msg| {
            d.child(
                div()
                    .w(px(5.0))
                    .h(px(5.0))
                    .rounded_full()
                    .bg(c(ACCENT_RED)),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(c(ACCENT_RED))
                    .truncate()
                    .child(msg),
            )
        })
}

fn modal_shadow() -> Vec<BoxShadow> {
    vec![BoxShadow {
        color: hsla(0.0, 0.0, 0.0, 0.56),
        offset: point(px(0.0), px(14.0)),
        blur_radius: px(32.0),
        spread_radius: px(0.0),
        inset: false,
    }]
}

/// Lists child directories of `dir_path` classified as SingleGit, MultiRepo, or Plain.
fn list_subdirectories(dir_path: &str, include_hidden: bool) -> Vec<(String, String, RepoKind)> {
    let trimmed = dir_path.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let Ok(entries) = std::fs::read_dir(trimmed) else {
        return Vec::new();
    };
    let mut dirs = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        if name == ".git" || (!include_hidden && name.starts_with('.')) {
            continue;
        }
        let kind = detect_repo_kind_local(&path);
        dirs.push((name.to_string(), path.to_string_lossy().into_owned(), kind));
    }
    dirs.sort_by_key(|a| a.0.to_lowercase());
    dirs.truncate(200);
    dirs
}
