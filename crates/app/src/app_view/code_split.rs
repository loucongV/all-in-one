use aio_platform::ExecutionEnv;
use aio_workbench::SessionStatus;
use gpui::prelude::FluentBuilder as _;
use gpui::{Context, InteractiveElement, IntoElement, MouseButton, Styled, Window, div, px};

use super::preview::{is_absolute_any_os_path, join_env_path, resolve_attachment_host_path_for_env};
use super::{AioApp, DomainTab, ResizeTarget};
use crate::theme::{ACCENT_BLUE, BORDER_SUBTLE, RightPaneSize, c};
use crate::views::agent_stage::{
    QuoteSessionItem, build_quote_session_items_for_path, matching_project_id_for_path,
};
use crate::views::code::{CodeSnippetRef, EditorPane};

impl AioApp {
    pub fn is_active_session_running(&self) -> bool {
        self.selected_session_id
            .as_deref()
            .and_then(|sid| self.service.session_status(sid))
            .is_some_and(|status| {
                matches!(
                    status,
                    SessionStatus::Running
                        | SessionStatus::Connecting
                        | SessionStatus::WaitingPermission
                )
            })
    }

    pub fn matching_project_id_for_code_workspace(&self, cx: &gpui::App) -> Option<String> {
        let ws_root = self.code.read(cx).active_workspace_root()?;
        matching_project_id_for_path(&self.service, &ws_root)
    }

    pub fn build_code_agent_session_options(&self, cx: &gpui::App) -> Vec<QuoteSessionItem> {
        let ws_root = self.code.read(cx).active_workspace_root();
        build_quote_session_items_for_path(
            &self.service,
            ws_root.as_deref(),
            self.selected_session_id.as_deref(),
        )
    }

    pub(super) fn push_pending_code_ref(&mut self, snippet: CodeSnippetRef) -> String {
        let label = snippet.chip_label();
        if let Some(existing) = self
            .pending_code_refs
            .iter_mut()
            .find(|r| r.same_range(&snippet))
        {
            *existing = snippet;
        } else {
            self.pending_code_refs.push(snippet);
        }
        label
    }

    fn open_code_agent_split_exclusive(&mut self, cx: &mut Context<Self>) {
        self.code_agent_split_open = true;
        // Single right auxiliary slot: opening Agent Split closes Build/Maven.
        self.code.update(cx, |view, cx| {
            view.close_build_panel(cx);
        });
    }

    pub fn toggle_code_agent_split(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.code_agent_split_open {
            self.open_code_agent_split_exclusive(cx);
            if self.current_snapshot().is_none() {
                self.code_split_awaiting_session = true;
            } else if !self.code_split_awaiting_session {
                self.scroll_timeline_to_bottom(cx);
                self.focus_composer(window, cx);
            }
        } else {
            self.code_agent_split_open = false;
            self.code.update(cx, |view, cx| {
                view.focus_active_editor(window, cx);
            });
        }
        cx.notify();
    }

    pub fn quote_code_to_session(
        &mut self,
        snippet: CodeSnippetRef,
        session_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let label = self.push_pending_code_ref(snippet);
        let session_title = self
            .service
            .session_snapshot(&session_id)
            .map(|s| s.record.title)
            .unwrap_or_else(|| "目标会话".to_string());
        self.select_session(session_id, cx);
        self.code_split_awaiting_session = false;
        self.open_code_agent_split_exclusive(cx);
        self.scroll_timeline_to_bottom(cx);
        self.focus_composer(window, cx);
        self.show_toast(format!("已引用 {label} 到「{session_title}」"), cx);
    }

    pub fn quote_code_to_new_session(
        &mut self,
        snippet: CodeSnippetRef,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let label = self.push_pending_code_ref(snippet);
        self.open_code_agent_split_exclusive(cx);
        self.code_split_awaiting_session = true;
        self.open_new_session_modal_for_code_split(window, cx);
        self.show_toast(format!("已暂存引用 {label}，新建会话后自动带入"), cx);
    }

    /// Shared setup for jumping from an Agent session into Code Workbench: opens/selects the
    /// session's exact workspace directory or Worktree and synchronizes active session state.
    fn open_session_workspace_in_code(
        &mut self,
        session_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<(ExecutionEnv, String, String, bool)> {
        let Some(snap) = self.service.session_snapshot(session_id) else {
            self.show_toast("未找到对应会话", cx);
            return None;
        };
        let project = self.service.get_project(&snap.record.project_id);
        let env = project
            .as_ref()
            .map(|p| p.env.clone())
            .unwrap_or(ExecutionEnv::Local);
        let project_name = project
            .as_ref()
            .map(|p| p.name.trim().to_owned())
            .filter(|n| !n.is_empty());
        let is_wt = snap.record.worktree_branch.is_some();
        let preferred_name = match (project_name, snap.record.worktree_branch.as_deref()) {
            (Some(pname), Some(branch)) => Some(format!("{pname} · {branch}")),
            (None, Some(branch)) => Some(branch.to_owned()),
            (Some(pname), None) => Some(pname),
            (None, None) => None,
        };
        let host_dir = env.to_host_path(&snap.record.cwd);
        let ws_name = match self.code.update(cx, |view, cx| {
            view.open_or_select_workspace_path(host_dir, preferred_name, window, cx)
        }) {
            Ok(name) => name,
            Err(err) => {
                self.show_toast(format!("无法打开工作区目录：{err}"), cx);
                return None;
            }
        };

        self.selected_project_id = Some(snap.record.project_id.clone());
        if self.selected_session_id.as_deref() != Some(session_id) {
            self.select_session(session_id.to_owned(), cx);
        }
        self.code_split_awaiting_session = false;
        Some((env, snap.record.cwd, ws_name, is_wt))
    }

    fn resolve_session_host_file(
        env: &ExecutionEnv,
        cwd: &str,
        raw_file: &str,
    ) -> std::path::PathBuf {
        let resolved_str = if is_absolute_any_os_path(raw_file) {
            raw_file.to_owned()
        } else {
            join_env_path(cwd, raw_file)
        };
        resolve_attachment_host_path_for_env(env, &resolved_str)
    }

    /// Jumps from an Agent session to the Code Workbench, opening or focusing the session's
    /// exact workspace directory or Worktree (and optionally opening a specific file & line).
    pub fn open_session_in_code(
        &mut self,
        session_id: &str,
        file_and_line: Option<(String, Option<u32>)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((env, cwd, ws_name, is_wt)) =
            self.open_session_workspace_in_code(session_id, window, cx)
        else {
            return;
        };

        if let Some((raw_file, start_line)) = file_and_line {
            let host_file = Self::resolve_session_host_file(&env, &cwd, &raw_file);
            let target_pos = start_line.map(|line| (line.saturating_sub(1), 0));
            self.code.update(cx, |view, cx| {
                view.open_file(host_file, EditorPane::Primary, target_pos, true, window, cx);
            });
        }

        if self.domain != DomainTab::Code {
            self.select_domain(DomainTab::Code, window, cx);
        }
        let kind_label = if is_wt { "Worktree" } else { "工作区" };
        self.show_toast(format!("已打开 {kind_label}：{ws_name}"), cx);
    }

    /// Jumps from an Agent session / Inspector directly into the Code Workbench's IDEA-style
    /// Side-by-Side Diff viewer for `raw_file`, positioned right on the hunk near `target_line`.
    pub fn open_session_diff_in_code(
        &mut self,
        session_id: &str,
        raw_file: String,
        target_line: Option<u32>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((env, cwd, _, _)) = self.open_session_workspace_in_code(session_id, window, cx)
        else {
            return;
        };

        let host_file = Self::resolve_session_host_file(&env, &cwd, &raw_file);
        let opened_diff = self.code.update(cx, |view, cx| {
            view.open_working_diff_by_host_path(host_file.clone(), target_line, cx)
        });
        if !opened_diff {
            let target_pos = target_line.map(|line| (line.saturating_sub(1), 0));
            self.code.update(cx, |view, cx| {
                view.open_file(host_file, EditorPane::Primary, target_pos, true, window, cx);
            });
            self.show_toast("该文件不在 Git 仓库中，已打开源文件", cx);
        }

        if self.domain != DomainTab::Code {
            self.select_domain(DomainTab::Code, window, cx);
        }
    }

    /// Jumps from an Agent session's top-right `Diff` action directly into the Code Workbench's
    /// Git Commit panel, opening the first changed file's IDEA side-by-side Diff when available.
    pub fn open_session_changes_in_code(
        &mut self,
        session_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sidebars.code_open = true;
        if let Some(first_file) = self.changed_files.first().map(|f| f.path.clone()) {
            self.open_session_diff_in_code(session_id, first_file, None, window, cx);
        } else {
            self.open_session_in_code(session_id, None, window, cx);
        }
        self.code.update(cx, |view, cx| {
            view.switch_side_tool(crate::views::code::git::CodeSideTool::Commit, cx);
        });
    }

    /// Jumps from a registered project workspace in the sidebar directly into the Code Workbench.
    pub fn open_project_in_code(
        &mut self,
        project_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(project) = self.service.get_project(project_id) else {
            self.show_toast("未找到对应工作区", cx);
            return;
        };
        let host_dir = project.env.to_host_path(&project.root_path);
        let preferred_name = (!project.name.trim().is_empty()).then(|| project.name.clone());
        let open_result = self.code.update(cx, |view, cx| {
            view.open_or_select_workspace_path(host_dir, preferred_name, window, cx)
        });
        match open_result {
            Ok(ws_name) => {
                self.selected_project_id = Some(project.id);
                if self.domain != DomainTab::Code {
                    self.select_domain(DomainTab::Code, window, cx);
                }
                self.show_toast(format!("已打开工作区：{ws_name}"), cx);
            }
            Err(err) => {
                self.show_toast(format!("无法打开工作区目录：{err}"), cx);
            }
        }
    }

    /// Invoked by `Ctrl+L` or editor context menu when no specific session was clicked:
    /// if a session is already visibly open in the right split pane, quotes into it;
    /// otherwise opens the explicit session picker in the split pane instead of auto-selecting.
    pub fn quote_code_prompt_session(
        &mut self,
        snippet: CodeSnippetRef,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let label = self.push_pending_code_ref(snippet);
        if self.code_agent_split_open
            && !self.code_split_awaiting_session
            && self.current_snapshot().is_some()
        {
            self.scroll_timeline_to_bottom(cx);
            self.focus_composer(window, cx);
            self.show_toast(format!("已引用 {label} 到当前分屏会话"), cx);
        } else {
            self.open_code_agent_split_exclusive(cx);
            self.code_split_awaiting_session = true;
            self.show_toast(format!("已暂存 {label}，请选择目标会话"), cx);
        }
    }

    pub fn open_new_session_modal_for_code_split(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(pid) = self
            .matching_project_id_for_code_workspace(cx)
            .or_else(|| self.selected_project_id.clone())
        {
            self.open_new_session_modal(pid, window, cx);
        } else {
            self.open_add_project_modal(window, cx);
        }
    }

    pub(super) fn render_code_agent_split_handle(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let active = self.resizing == Some(ResizeTarget::CodeAgentSplit);
        div()
            .id("code-agent-split-handle")
            .w(px(4.0))
            .h_full()
            .flex_shrink_0()
            .cursor_col_resize()
            .when(active, |d| d.bg(c(ACCENT_BLUE)))
            .border_l_1()
            .border_color(c(BORDER_SUBTLE))
            .hover(|s| s.bg(c(ACCENT_BLUE)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.resizing = Some(ResizeTarget::CodeAgentSplit);
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
    }
}

pub(super) fn code_agent_split_bounds(workspace_width: f32) -> (f32, f32) {
    RightPaneSize::Conversation.bounds_for_stage(workspace_width)
}
