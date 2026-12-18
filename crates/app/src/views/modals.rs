use aio_agent_agy::{RepoKind, worktree::detect_repo_kind_local};
use aio_platform::ExecutionEnv;
use gpui::{
    BoxShadow, Context, InteractiveElement, IntoElement, MouseButton, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, hsla, point, prelude::FluentBuilder as _, px,
};
use gpui_component::input::Input;

use crate::app_view::{ActiveModal, AioApp, DomainTab};
use crate::theme::{
    ACCENT_AMBER, ACCENT_AMBER_BG, ACCENT_BLUE, ACCENT_BLUE_BG, ACCENT_GREEN, ACCENT_RED,
    ACCENT_RED_BG, BG_ACTIVE, BG_CANVAS, BG_CARD, BG_HOVER, BG_PANEL, BORDER_STRONG, BORDER_SUBTLE,
    IconName, ModalSize, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, c, icon,
};

impl AioApp {
    pub fn render_active_modal(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(modal) = self.active_modal.clone() else {
            return div().into_any_element();
        };

        let body = match modal {
            ActiveModal::AddProject => self.render_add_project_modal(cx).into_any_element(),
            ActiveModal::NewSession { project_id } => {
                self.render_new_session_modal(&project_id, cx).into_any_element()
            }
            ActiveModal::ImportNative { project_id } => {
                self.render_import_native_modal(&project_id, cx).into_any_element()
            }
            ActiveModal::CommandPalette => self.render_command_palette_modal(cx).into_any_element(),
        };

        div()
            .id("aio-modal-backdrop")
            .absolute()
            .inset_0()
            .bg(gpui::hsla(0.0, 0.0, 0.0, 0.58))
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

    fn render_add_project_modal(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let current_dir = self.project_path_input.read(cx).value().to_string();
        let subdirs = list_subdirectories(&current_dir);

        div()
            .w(px(ModalSize::Lg.width_px()))
            .rounded_xl()
            .bg(c(BG_PANEL))
            .border_1()
            .border_color(c(BORDER_STRONG))
            .shadow(modal_shadow())
            .flex()
            .flex_col()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                // Header
                div()
                    .px_5()
                    .py_3p5()
                    .border_b_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(icon(IconName::FolderPlus, 15.0).text_color(c(ACCENT_BLUE)))
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(c(TEXT_PRIMARY))
                                    .child("添加项目"),
                            )
                            .when(self.wsl_distros.is_empty(), |d| {
                                d.child(
                                    div()
                                        .px_2()
                                        .py_0p5()
                                        .rounded_sm()
                                        .bg(c(BG_CARD))
                                        .text_size(px(11.0))
                                        .text_color(c(TEXT_MUTED))
                                        .child(ExecutionEnv::current_local_label()),
                                )
                            }),
                    )
                    .child(
                        div()
                            .id("modal-close-add-proj")
                            .w(px(24.0))
                            .h(px(24.0))
                            .rounded_sm()
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(|s| s.bg(c(BG_HOVER)))
                            .on_click(cx.listener(|this, _, _, cx| this.close_modal(cx)))
                            .child(icon(IconName::X, 14.0).text_color(c(TEXT_MUTED))),
                    ),
            )
            .child(
                // Body
                div()
                    .p_5()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .when_some(self.modal_error.clone(), |d, err| {
                        d.child(
                            div()
                                .px_3()
                                .py_1p5()
                                .rounded_md()
                                .bg(c(ACCENT_RED_BG))
                                .border_1()
                                .border_color(c(ACCENT_RED))
                                .text_xs()
                                .text_color(c(TEXT_PRIMARY))
                                .child(err),
                        )
                    })
                    .child(
                        // Project name first (required)
                        div()
                            .flex()
                            .flex_col()
                            .gap_1p5()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .text_xs()
                                    .text_color(c(TEXT_SECONDARY))
                                    .child("项目名称")
                                    .child(div().text_color(c(ACCENT_RED)).child("*")),
                            )
                            .child(Input::new(&self.project_name_input)),
                    )
                    .when(!self.wsl_distros.is_empty(), |d| {
                        let local_label = ExecutionEnv::current_local_label();
                        d.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_1p5()
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(c(TEXT_SECONDARY))
                                        .child("执行环境"),
                                )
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
                        // Path input + quick navigation buttons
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
                                            .gap_1()
                                            .text_xs()
                                            .text_color(c(TEXT_SECONDARY))
                                            .child("工作空间目录")
                                            .child(div().text_color(c(ACCENT_RED)).child("*")),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .child(
                                                div()
                                                    .id("browse-home-btn")
                                                    .px_2()
                                                    .py_0p5()
                                                    .rounded_sm()
                                                    .bg(c(BG_CARD))
                                                    .border_1()
                                                    .border_color(c(BORDER_SUBTLE))
                                                    .cursor_pointer()
                                                    .hover(|s| s.bg(c(BG_HOVER)))
                                                    .flex()
                                                    .items_center()
                                                    .gap_1()
                                                    .text_size(px(11.0))
                                                    .text_color(c(TEXT_SECONDARY))
                                                    .on_click(cx.listener(|this, _, window, cx| {
                                                        this.browse_home_dir(window, cx);
                                                    }))
                                                    .child(icon(IconName::House, 11.0).text_color(c(TEXT_MUTED)))
                                                    .child("主目录"),
                                            )
                                            .child(
                                                div()
                                                    .id("browse-parent-btn")
                                                    .px_2()
                                                    .py_0p5()
                                                    .rounded_sm()
                                                    .bg(c(BG_CARD))
                                                    .border_1()
                                                    .border_color(c(BORDER_SUBTLE))
                                                    .cursor_pointer()
                                                    .hover(|s| s.bg(c(BG_HOVER)))
                                                    .flex()
                                                    .items_center()
                                                    .gap_1()
                                                    .text_size(px(11.0))
                                                    .text_color(c(TEXT_SECONDARY))
                                                    .on_click(cx.listener(|this, _, window, cx| {
                                                        this.browse_parent_dir(window, cx);
                                                    }))
                                                    .child(icon(IconName::ArrowUp, 11.0).text_color(c(TEXT_MUTED)))
                                                    .child("上级"),
                                            ),
                                    ),
                            )
                            .child(Input::new(&self.project_path_input)),
                    )
                    .child(
                        // Built-in Directory Picker list (works cleanly on WSLg/Linux/macOS/Windows)
                        div()
                            .h(px(280.0))
                            .id("folder-browser-scroll")
                            .overflow_y_scroll()
                            .rounded_md()
                            .bg(c(BG_CANVAS))
                            .border_1()
                            .border_color(c(BORDER_SUBTLE))
                            .p_1p5()
                            .flex()
                            .flex_col()
                            .gap_0p5()
                            .when(subdirs.is_empty(), |d| {
                                d.child(
                                    div()
                                        .p_3()
                                        .text_xs()
                                        .text_color(c(TEXT_MUTED))
                                        .child("当前路径下无可进入的子目录，或路径不存在。"),
                                )
                            })
                            .children(subdirs.into_iter().enumerate().map(|(i, (name, full_path, repo_kind))| {
                                let is_single = matches!(repo_kind, RepoKind::SingleGit);
                                let multi_count = match &repo_kind {
                                    RepoKind::MultiRepo(list) => Some(list.len()),
                                    _ => None,
                                };
                                let is_git_like = is_single || multi_count.is_some();
                                div()
                                    .id(SharedString::from(format!("dir-entry-{i}")))
                                    .px_2()
                                    .py_1()
                                    .rounded_sm()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(c(BG_HOVER)))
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
                                                .text_color(if is_single {
                                                    c(ACCENT_BLUE)
                                                } else if multi_count.is_some() {
                                                    c(ACCENT_AMBER)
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
                                                .rounded_sm()
                                                .bg(c(ACCENT_AMBER_BG))
                                                .text_size(px(10.0))
                                                .text_color(c(ACCENT_AMBER))
                                                .child(format!("多仓 · {count}")),
                                        )
                                    })
                            })),
                    ),
            )
            .child(
                // Footer buttons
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
                        div()
                            .id("modal-cancel-add-proj")
                            .px_3()
                            .py_1p5()
                            .rounded_md()
                            .bg(c(BG_CARD))
                            .border_1()
                            .border_color(c(BORDER_SUBTLE))
                            .cursor_pointer()
                            .hover(|s| s.bg(c(BG_HOVER)))
                            .text_xs()
                            .text_color(c(TEXT_SECONDARY))
                            .on_click(cx.listener(|this, _, _, cx| this.close_modal(cx)))
                            .child("取消"),
                    )
                    .child(
                        div()
                            .id("modal-confirm-add-proj")
                            .px_3p5()
                            .py_1p5()
                            .rounded_md()
                            .bg(c(ACCENT_BLUE))
                            .cursor_pointer()
                            .text_xs()
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(c(TEXT_PRIMARY))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.confirm_add_project(window, cx);
                            }))
                            .child("添加项目"),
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
            .px_2p5()
            .py_1()
            .rounded_md()
            .cursor_pointer()
            .bg(if active { c(ACCENT_BLUE_BG) } else { c(BG_CARD) })
            .border_1()
            .border_color(if active {
                c(ACCENT_BLUE)
            } else {
                c(BORDER_SUBTLE)
            })
            .hover(|s| s.bg(c(BG_HOVER)))
            .text_xs()
            .text_color(if active {
                c(ACCENT_BLUE)
            } else {
                c(TEXT_SECONDARY)
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                this.new_project_env = env.clone();
                cx.notify();
            }))
            .child(label.to_string())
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
        let health = self.service.cli_health();
        let agy_ver = health
            .version
            .as_deref()
            .map(|v| format!("v{v}"))
            .unwrap_or_else(|| if health.installed { "已就绪".to_string() } else { "未检测到".to_string() });
        let repo_kind = self.service.project_repo_kind(project_id);
        let multi_repos: Vec<String> = match &repo_kind {
            RepoKind::MultiRepo(list) => list.clone(),
            _ => Vec::new(),
        };
        let is_multi_repo = !multi_repos.is_empty();
        let modal_size = if is_multi_repo && self.use_worktree_for_new {
            ModalSize::Lg
        } else {
            ModalSize::Md
        };
        let pid_confirm = project_id.to_string();

        div()
            .w(px(modal_size.width_px()))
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
                    .px_5()
                    .py_3p5()
                    .border_b_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(icon(IconName::Bot, 15.0).text_color(c(ACCENT_BLUE)))
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(c(TEXT_PRIMARY))
                                    .child(format!("新建会话 · {proj_name}")),
                            ),
                    )
                    .child(
                        div()
                            .id("modal-close-new-sess")
                            .w(px(24.0))
                            .h(px(24.0))
                            .rounded_sm()
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(|s| s.bg(c(BG_HOVER)))
                            .on_click(cx.listener(|this, _, _, cx| this.close_modal(cx)))
                            .child(icon(IconName::X, 14.0).text_color(c(TEXT_MUTED))),
                    ),
            )
            .child(
                div()
                    .p_5()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .when_some(self.modal_error.clone(), |d, err| {
                        d.child(
                            div()
                                .px_3()
                                .py_1p5()
                                .rounded_md()
                                .bg(c(ACCENT_RED_BG))
                                .border_1()
                                .border_color(c(ACCENT_RED))
                                .text_xs()
                                .text_color(c(TEXT_PRIMARY))
                                .child(err),
                        )
                    })
                    .child(
                        div()
                            .text_xs()
                            .text_color(c(TEXT_MUTED))
                            .child(format!("项目目录: {proj_path}")),
                    )
                    .child(
                        // Agent provider selector (extensible for multi-Agent support)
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
                                            .text_xs()
                                            .text_color(c(TEXT_SECONDARY))
                                            .child("选择 Agent"),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.0))
                                            .text_color(c(TEXT_MUTED))
                                            .child("后续将支持 Codex / Claude Code 等多 Agent"),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .id("agent-provider-agy")
                                            .px_3()
                                            .py_1p5()
                                            .rounded_md()
                                            .bg(c(ACCENT_BLUE_BG))
                                            .border_1()
                                            .border_color(c(ACCENT_BLUE))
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
                                                    .text_size(px(10.0))
                                                    .text_color(c(TEXT_SECONDARY))
                                                    .child(agy_ver),
                                            ),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1p5()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(c(TEXT_SECONDARY))
                                    .child("会话标题（可选，留空自动生成）"),
                            )
                            .child(Input::new(&self.session_title_input)),
                    )
                    .child(
                        // Workspace isolation mode selector (Main dir vs Git Worktree)
                        div()
                            .flex()
                            .flex_col()
                            .gap_1p5()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(c(TEXT_SECONDARY))
                                    .child("工作目录模式"),
                            )
                            .child(
                                div()
                                    .flex()
                                    .gap_2()
                                    .child(
                                        div()
                                            .id("mode-main-dir")
                                            .flex_1()
                                            .p_2p5()
                                            .rounded_md()
                                            .cursor_pointer()
                                            .bg(if !self.use_worktree_for_new {
                                                c(ACCENT_BLUE_BG)
                                            } else {
                                                c(BG_CARD)
                                            })
                                            .border_1()
                                            .border_color(if !self.use_worktree_for_new {
                                                c(ACCENT_BLUE)
                                            } else {
                                                c(BORDER_SUBTLE)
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
                                                    .gap_1p5()
                                                    .child(icon(IconName::Folder, 13.0).text_color(
                                                        if !self.use_worktree_for_new {
                                                            c(ACCENT_BLUE)
                                                        } else {
                                                            c(TEXT_SECONDARY)
                                                        },
                                                    ))
                                                    .child(
                                                        div()
                                                            .text_xs()
                                                            .font_weight(gpui::FontWeight::MEDIUM)
                                                            .text_color(c(TEXT_PRIMARY))
                                                            .child("项目主目录"),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(11.0))
                                                    .text_color(c(TEXT_MUTED))
                                                    .child("直接在项目目录中执行"),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .id("mode-git-worktree")
                                            .flex_1()
                                            .p_2p5()
                                            .rounded_md()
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
                                                    .gap_1p5()
                                                    .child(
                                                        icon(IconName::GitBranch, 13.0).text_color(
                                                            if self.use_worktree_for_new {
                                                                c(ACCENT_AMBER)
                                                            } else {
                                                                c(TEXT_SECONDARY)
                                                            },
                                                        ),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_xs()
                                                            .font_weight(gpui::FontWeight::MEDIUM)
                                                            .text_color(c(TEXT_PRIMARY))
                                                            .child("Git Worktree 隔离"),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(11.0))
                                                    .text_color(c(TEXT_MUTED))
                                                    .child("独立分支与目录，多任务并行互不干扰"),
                                            ),
                                    ),
                            ),
                    )
                    .when(self.use_worktree_for_new, |d| {
                        let all_repos_for_select = multi_repos.clone();
                        let selected_count = self.selected_worktree_repos.len();
                        let total_count = multi_repos.len();
                        d.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_3()
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap_1p5()
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(c(TEXT_SECONDARY))
                                                .child("Worktree 分支名（可选，留空自动生成 aio/session-xxx）"),
                                        )
                                        .child(Input::new(&self.worktree_branch_input)),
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
                                                            .text_xs()
                                                            .text_color(c(TEXT_SECONDARY))
                                                            .child(format!(
                                                                "选择本次要建 Worktree 的子仓库（已选 {selected_count} / {total_count}）"
                                                            )),
                                                    )
                                                    .child(
                                                        div()
                                                            .flex()
                                                            .items_center()
                                                            .gap_2()
                                                            .child(
                                                                div()
                                                                    .id("wt-select-all")
                                                                    .cursor_pointer()
                                                                    .text_size(px(11.0))
                                                                    .text_color(c(ACCENT_BLUE))
                                                                    .on_click(cx.listener(
                                                                        move |this, _, _, cx| {
                                                                            for r in &all_repos_for_select {
                                                                                this.selected_worktree_repos
                                                                                    .insert(r.clone());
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
                                                    .max_h(px(160.0))
                                                    .id("wt-subrepo-scroll")
                                                    .overflow_y_scroll()
                                                    .p_2()
                                                    .rounded_md()
                                                    .bg(c(BG_CANVAS))
                                                    .border_1()
                                                    .border_color(c(BORDER_SUBTLE))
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
                                                            .px_2p5()
                                                            .py_1()
                                                            .rounded_md()
                                                            .cursor_pointer()
                                                            .bg(if checked {
                                                                c(ACCENT_AMBER_BG)
                                                            } else {
                                                                c(BG_CARD)
                                                            })
                                                            .border_1()
                                                            .border_color(if checked {
                                                                c(ACCENT_AMBER)
                                                            } else {
                                                                c(BORDER_SUBTLE)
                                                            })
                                                            .hover(|s| s.bg(c(BG_HOVER)))
                                                            .flex()
                                                            .items_center()
                                                            .gap_1p5()
                                                            .text_xs()
                                                            .text_color(if checked {
                                                                c(ACCENT_AMBER)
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
                                                                            .insert(r_click.clone());
                                                                    }
                                                                    this.modal_error = None;
                                                                    cx.notify();
                                                                },
                                                            ))
                                                            .child(
                                                                icon(IconName::GitBranch, 11.0)
                                                                    .text_color(if checked {
                                                                        c(ACCENT_AMBER)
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
                                                    .child("未勾选的目录将以只读软链挂载到聚合工作区，秒级就绪且不拷贝原仓库。"),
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
                    .justify_end()
                    .gap_2()
                    .child(
                        div()
                            .id("modal-cancel-new-sess")
                            .px_3()
                            .py_1p5()
                            .rounded_md()
                            .bg(c(BG_CARD))
                            .border_1()
                            .border_color(c(BORDER_SUBTLE))
                            .cursor_pointer()
                            .hover(|s| s.bg(c(BG_HOVER)))
                            .text_xs()
                            .text_color(c(TEXT_SECONDARY))
                            .on_click(cx.listener(|this, _, _, cx| this.close_modal(cx)))
                            .child("取消"),
                    )
                    .child(
                        div()
                            .id("modal-confirm-new-sess")
                            .px_3p5()
                            .py_1p5()
                            .rounded_md()
                            .bg(c(ACCENT_BLUE))
                            .cursor_pointer()
                            .text_xs()
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(c(TEXT_PRIMARY))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.confirm_create_session(pid_confirm.clone(), window, cx);
                            }))
                            .child("创建并连接"),
                    ),
            )
    }

    fn render_import_native_modal(
        &self,
        project_id: &str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let proj_name = self
            .service
            .get_project(project_id)
            .map(|p| p.name)
            .unwrap_or_else(|| "工作空间".to_string());
        let pid = project_id.to_string();

        div()
            .w(px(ModalSize::Lg.width_px()))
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
                    .px_5()
                    .py_3p5()
                    .border_b_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(icon(IconName::Download, 15.0).text_color(c(ACCENT_BLUE)))
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(c(TEXT_PRIMARY))
                                    .child(format!("导入历史对话 · {proj_name}")),
                            ),
                    )
                    .child(
                        div()
                            .id("modal-close-import")
                            .w(px(24.0))
                            .h(px(24.0))
                            .rounded_sm()
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(|s| s.bg(c(BG_HOVER)))
                            .on_click(cx.listener(|this, _, _, cx| this.close_modal(cx)))
                            .child(icon(IconName::X, 14.0).text_color(c(TEXT_MUTED))),
                    ),
            )
            .child(
                div()
                    .max_h(px(460.0))
                    .id("modal-import-scroll")
                    .overflow_y_scroll()
                    .p_4()
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .when(self.native_loading, |d| {
                        d.child(
                            div()
                                .p_4()
                                .text_xs()
                                .text_color(c(TEXT_MUTED))
                                .child("正在查询该项目的本机历史对话..."),
                        )
                    })
                    .when(!self.native_loading && self.native_sessions.is_empty(), |d| {
                        d.child(
                            div()
                                .p_4()
                                .text_xs()
                                .text_color(c(TEXT_MUTED))
                                .child("当前项目目录下暂无可导入的历史对话。"),
                        )
                    })
                    .children(self.native_sessions.iter().cloned().map(|item| {
                        let sid_key = item.session_id.clone();
                        let title = item.title.clone();
                        let short_id: String = item.session_id.chars().take(8).collect();
                        let updated = item.updated_at.clone().unwrap_or_default();
                        let pid_item = pid.clone();
                        div()
                            .id(SharedString::from(format!("imp-{sid_key}")))
                            .px_3()
                            .py_2()
                            .rounded_md()
                            .bg(c(BG_CARD))
                            .border_1()
                            .border_color(c(BORDER_SUBTLE))
                            .cursor_pointer()
                            .hover(|s| s.bg(c(BG_HOVER)).border_color(c(BORDER_STRONG)))
                            .flex()
                            .items_center()
                            .justify_between()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.import_native_session(&pid_item, item.clone(), cx);
                            }))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_0p5()
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(gpui::FontWeight::MEDIUM)
                                            .text_color(c(TEXT_PRIMARY))
                                            .child(title),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(10.0))
                                            .text_color(c(TEXT_MUTED))
                                            .child(format!("ID: {short_id}  ·  {updated}")),
                                    ),
                            )
                            .child(
                                div()
                                    .px_2()
                                    .py_0p5()
                                    .rounded_sm()
                                    .bg(c(BG_ACTIVE))
                                    .text_size(px(11.0))
                                    .text_color(c(ACCENT_BLUE))
                                    .child("导入续接"),
                            )
                    })),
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
            .rounded_xl()
            .bg(c(BG_PANEL))
            .border_1()
            .border_color(c(BORDER_STRONG))
            .shadow(modal_shadow())
            .p_4()
            .flex()
            .flex_col()
            .gap_3()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(Input::new(&self.search_input))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(c(TEXT_MUTED))
                            .child("快速操作"),
                    )
                    .child(
                        div()
                            .id("pal-add-project")
                            .px_2p5()
                            .py_1p5()
                            .rounded_md()
                            .bg(c(BG_CARD))
                            .cursor_pointer()
                            .hover(|s| s.bg(c(BG_HOVER)))
                            .flex()
                            .items_center()
                            .gap_2()
                            .text_xs()
                            .text_color(c(TEXT_PRIMARY))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_add_project_modal(window, cx);
                            }))
                            .child(icon(IconName::FolderPlus, 13.0).text_color(c(ACCENT_BLUE)))
                            .child("添加项目"),
                    )
                    .child(
                        div()
                            .id("pal-new-session")
                            .px_2p5()
                            .py_1p5()
                            .rounded_md()
                            .bg(c(BG_CARD))
                            .cursor_pointer()
                            .hover(|s| s.bg(c(BG_HOVER)))
                            .flex()
                            .items_center()
                            .gap_2()
                            .text_xs()
                            .text_color(c(TEXT_PRIMARY))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_new_session_modal_for_current(window, cx);
                            }))
                            .child(icon(IconName::Plus, 13.0).text_color(c(ACCENT_BLUE)))
                            .child("新建会话"),
                    )
                    .child(
                        div()
                            .id("pal-settings")
                            .px_2p5()
                            .py_1p5()
                            .rounded_md()
                            .bg(c(BG_CARD))
                            .cursor_pointer()
                            .hover(|s| s.bg(c(BG_HOVER)))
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
                            .child(icon(IconName::Settings, 13.0).text_color(c(TEXT_SECONDARY)))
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
                                .text_size(px(11.0))
                                .text_color(c(TEXT_MUTED))
                                .child("切换会话"),
                        )
                        .children(sessions.into_iter().map(|s| {
                            let sid = s.id.clone();
                            let pid = s.project_id.clone();
                            div()
                                .id(SharedString::from(format!("pal-sess-{}", s.id)))
                                .px_2p5()
                                .py_1p5()
                                .rounded_md()
                                .bg(c(BG_CARD))
                                .cursor_pointer()
                                .hover(|st| st.bg(c(BG_HOVER)))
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
                                        .text_color(c(TEXT_MUTED))
                                        .child(s.status.display_zh()),
                                )
                        })),
                )
            })
    }
}

fn modal_shadow() -> Vec<BoxShadow> {
    vec![BoxShadow {
        color: hsla(0.0, 0.0, 0.0, 0.52),
        offset: point(px(0.0), px(12.0)),
        blur_radius: px(28.0),
        spread_radius: px(0.0),
        inset: false,
    }]
}

/// Lists non-hidden child directories of `dir_path` classified as SingleGit, MultiRepo, or Plain.
fn list_subdirectories(dir_path: &str) -> Vec<(String, String, RepoKind)> {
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
        if name.starts_with('.') {
            continue;
        }
        let kind = detect_repo_kind_local(&path);
        dirs.push((name.to_string(), path.to_string_lossy().into_owned(), kind));
    }
    let rank = |k: &RepoKind| match k {
        RepoKind::SingleGit => 0u8,
        RepoKind::MultiRepo(_) => 1u8,
        RepoKind::Plain => 2u8,
    };
    dirs.sort_by(|a, b| {
        rank(&a.2)
            .cmp(&rank(&b.2))
            .then_with(|| a.0.to_lowercase().cmp(&b.0.to_lowercase()))
    });
    dirs.truncate(60);
    dirs
}
