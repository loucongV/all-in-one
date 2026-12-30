//! Global right-side docked To-Do / backlog pool drawer (`需求池`).
//!
//! Shares the right-side floating island slot with the Bot drawer so users can capture,
//! inspect, edit, or kick off implementation sessions from any domain without cluttering
//! the top navigation bar. Automatically reflects items created by Agents via the scoped
//! `aio_todo_*` MCP tools.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use aio_workbench::{
    NewTodoInput, SessionWorkdirSpec, TodoItem, TodoPatch, TodoPriority, TodoStatus,
    is_internal_project_id,
};
use gpui::{
    Anchor, AnyElement, AppContext, Context, Entity, FontWeight, InteractiveElement, IntoElement,
    MouseButton, ParentElement, SharedString, StatefulInteractiveElement, Styled, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::{
    Sizable,
    button::{Button, ButtonVariants},
    input::{InputEvent, InputState, TextareaState},
    popover::Popover,
};

use crate::app_view::{ActiveModal, AioApp, DomainTab, ModalError, ModalErrorField, ResizeTarget};
use crate::theme::*;
use crate::ui::{
    control_inset_shadow, icon_action_trigger, menu_divider, menu_item_row, menu_panel,
    menu_section_header, subtle_chip, surface_shadow, truncate_chars_ellipsis,
};
use crate::views::agent_stage::{PendingContextRef, TimelineSlot};
use crate::views::markdown_editor::MarkdownEditorMode;

#[derive(Clone, PartialEq, Eq, Default, Debug)]
pub enum TodoDrawerScope {
    #[default]
    All,
    GlobalOnly,
    Project(String),
}

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum TodoStatusFilter {
    #[default]
    Open,
    All,
    Done,
    Archived,
}

impl TodoStatusFilter {
    const ALL: [Self; 4] = [Self::Open, Self::All, Self::Done, Self::Archived];

    fn label(self) -> &'static str {
        match self {
            Self::Open => "未完成",
            Self::All => "全部",
            Self::Done => "已完成",
            Self::Archived => "已搁置",
        }
    }

    fn matches(self, status: TodoStatus) -> bool {
        match self {
            Self::Open => status.is_open(),
            Self::All => true,
            Self::Done => status == TodoStatus::Done,
            Self::Archived => status == TodoStatus::Archived,
        }
    }
}

pub struct TodoDrawerState {
    pub open: bool,
    pub scope: TodoDrawerScope,
    pub filter: TodoStatusFilter,
    pub priority_filter: Option<TodoPriority>,
    pub batch_mode: bool,
    pub selected_ids: HashSet<String>,
    pub editor_project_id: Option<String>,
    pub editor_status: TodoStatus,
    pub editor_priority: TodoPriority,
    pub editor_mode: MarkdownEditorMode,
    pub editor_source_session_id: Option<String>,
    pub editor_title_input: Entity<InputState>,
    pub editor_detail_input: Entity<TextareaState>,
    pub editor_tags_input: Entity<InputState>,
    pub detail_md_cache: crate::views::markdown::MarkdownTextViewCache,
    _editor_subs: Vec<gpui::Subscription>,
}

impl TodoDrawerState {
    pub fn new(window: &mut Window, cx: &mut Context<AioApp>) -> Self {
        let editor_title_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("输入需求标题，例如：支持跨项目搜索与导出")
        });
        let editor_detail_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .submit_on_enter(false)
                .soft_wrap(true)
                .placeholder("输入需求背景、预期效果、关键约束或验收标准（支持 Markdown）...")
        });
        let editor_tags_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("添加标签，用逗号或空格分隔，如 ui, refactor（可选）")
        });
        let detail_sub = cx.subscribe(&editor_detail_input, |this, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change)
                && matches!(this.active_modal, Some(ActiveModal::TodoEditor { .. }))
                && this.todo_drawer.editor_mode != MarkdownEditorMode::Edit
            {
                cx.notify();
            }
        });
        let title_sub = cx.subscribe_in(
            &editor_title_input,
            window,
            |this, _, ev: &InputEvent, window, cx| match ev {
                InputEvent::Change => {
                    if this
                        .modal_error
                        .as_ref()
                        .is_some_and(|e| e.field == ModalErrorField::TodoTitle)
                    {
                        this.modal_error = None;
                        cx.notify();
                    }
                }
                InputEvent::PressEnter { .. } => {
                    this.confirm_todo_editor(window, cx);
                }
                _ => {}
            },
        );
        Self {
            open: false,
            scope: TodoDrawerScope::All,
            filter: TodoStatusFilter::Open,
            priority_filter: None,
            batch_mode: false,
            selected_ids: HashSet::new(),
            editor_project_id: None,
            editor_status: TodoStatus::Backlog,
            editor_priority: TodoPriority::Medium,
            editor_mode: MarkdownEditorMode::Edit,
            editor_source_session_id: None,
            editor_title_input,
            editor_detail_input,
            editor_tags_input,
            detail_md_cache: crate::views::markdown::MarkdownTextViewCache::default(),
            _editor_subs: vec![detail_sub, title_sub],
        }
    }

    pub fn clear_batch_selection(&mut self) {
        self.batch_mode = false;
        self.selected_ids.clear();
    }
}

impl AioApp {
    fn active_non_internal_project_id(&self) -> Option<String> {
        self.selected_project_id
            .as_deref()
            .filter(|pid| !is_internal_project_id(pid))
            .map(ToOwned::to_owned)
    }

    pub fn toggle_todo_drawer(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.todo_drawer.open = !self.todo_drawer.open;
        if self.todo_drawer.open {
            self.close_other_right_splits(crate::app_view::RightSplitSlot::TodoDrawer, cx);
            if let TodoDrawerScope::Project(pid) = &self.todo_drawer.scope
                && self.service.get_project(pid).is_none()
            {
                self.todo_drawer.scope = TodoDrawerScope::All;
            }
        }
        cx.notify();
    }

    pub fn close_todo_drawer(&mut self, cx: &mut Context<Self>) {
        if self.todo_drawer.open {
            self.todo_drawer.open = false;
            self.todo_drawer.clear_batch_selection();
            cx.notify();
        }
    }

    pub fn open_todo_detail_modal(&mut self, todo_id: String, cx: &mut Context<Self>) {
        self.modal_error = None;
        self.active_modal = Some(ActiveModal::TodoDetail { todo_id });
        cx.notify();
    }

    pub fn open_new_todo_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let default_project_id = match &self.todo_drawer.scope {
            TodoDrawerScope::Project(pid) if self.service.get_project(pid).is_some() => {
                Some(pid.clone())
            }
            TodoDrawerScope::GlobalOnly => None,
            _ => self.active_non_internal_project_id(),
        };
        self.open_todo_editor_with_draft(
            None,
            default_project_id,
            self.selected_session_id.clone(),
            TodoStatus::Backlog,
            TodoPriority::Medium,
            String::new(),
            String::new(),
            Vec::new(),
            window,
            cx,
        );
    }

    pub fn open_edit_todo_modal(
        &mut self,
        item: &TodoItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let project_id = item
            .project_id
            .clone()
            .filter(|pid| self.service.get_project(pid).is_some());
        self.open_todo_editor_with_draft(
            Some(item.id.clone()),
            project_id,
            item.source_session_id.clone(),
            item.status,
            item.priority,
            item.title.clone(),
            item.detail.clone(),
            item.tags.clone(),
            window,
            cx,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn open_todo_editor_with_draft(
        &mut self,
        editing_id: Option<String>,
        project_id: Option<String>,
        source_session_id: Option<String>,
        status: TodoStatus,
        priority: TodoPriority,
        title: String,
        detail: String,
        tags: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.todo_drawer.editor_project_id = project_id;
        self.todo_drawer.editor_status = status;
        self.todo_drawer.editor_priority = priority;
        self.todo_drawer.editor_mode = MarkdownEditorMode::Edit;
        self.todo_drawer.editor_source_session_id = source_session_id;
        self.modal_error = None;
        self.todo_drawer.editor_title_input.update(cx, |st, cx| {
            st.set_value(title, window, cx);
            st.focus(window, cx);
        });
        self.todo_drawer.editor_detail_input.update(cx, |st, cx| {
            st.set_value(detail, window, cx);
        });
        let tags_text = tags.join(", ");
        self.todo_drawer.editor_tags_input.update(cx, |st, cx| {
            st.set_value(tags_text, window, cx);
        });
        self.active_modal = Some(ActiveModal::TodoEditor { editing_id });
        cx.notify();
    }

    pub fn confirm_todo_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ActiveModal::TodoEditor { editing_id }) = self.active_modal.clone() else {
            return;
        };
        let title = self
            .todo_drawer
            .editor_title_input
            .read(cx)
            .value()
            .trim()
            .to_owned();
        if title.is_empty() {
            self.modal_error = Some(ModalError {
                field: ModalErrorField::TodoTitle,
                message: "请输入需求标题".to_owned(),
            });
            self.todo_drawer.editor_title_input.update(cx, |st, cx| {
                st.focus(window, cx);
            });
            cx.notify();
            return;
        }
        let detail = self
            .todo_drawer
            .editor_detail_input
            .read(cx)
            .value()
            .trim()
            .to_owned();
        let tags = parse_todo_tags_input(&self.todo_drawer.editor_tags_input.read(cx).value());
        let project_id = self.todo_drawer.editor_project_id.clone();
        let status = self.todo_drawer.editor_status;
        let priority = self.todo_drawer.editor_priority;

        match editing_id {
            None => {
                let source_session_id = self
                    .todo_drawer
                    .editor_source_session_id
                    .clone()
                    .or_else(|| self.selected_session_id.clone());
                match self.service.create_todo(NewTodoInput {
                    project_id: project_id.clone(),
                    title,
                    detail: detail.clone(),
                    priority,
                    tags,
                    source_session_id,
                    related_files: Vec::new(),
                }) {
                    Ok(created) => {
                        if status != TodoStatus::Backlog {
                            let _ = self.service.update_todo(
                                &created.id,
                                TodoPatch {
                                    status: Some(status),
                                    ..Default::default()
                                },
                            );
                        }
                        if !self.todo_drawer.filter.matches(status) {
                            self.todo_drawer.filter = if status.is_open() {
                                TodoStatusFilter::Open
                            } else {
                                TodoStatusFilter::All
                            };
                        }
                        if self.todo_drawer.priority_filter.is_some_and(|p| p != priority) {
                            self.todo_drawer.priority_filter = None;
                        }
                        match (&self.todo_drawer.scope, &project_id) {
                            (TodoDrawerScope::GlobalOnly, Some(_)) => {
                                self.todo_drawer.scope = TodoDrawerScope::All;
                            }
                            (TodoDrawerScope::Project(cur), other)
                                if other.as_deref() != Some(cur.as_str()) =>
                            {
                                self.todo_drawer.scope = TodoDrawerScope::All;
                            }
                            _ => {}
                        }
                        self.close_modal(cx);
                        self.show_toast("已添加到需求池", cx);
                    }
                    Err(err) => {
                        self.modal_error = Some(ModalError {
                            field: ModalErrorField::General,
                            message: format!("创建需求失败：{err}"),
                        });
                        cx.notify();
                    }
                }
            }
            Some(id) => match self.service.update_todo(
                &id,
                TodoPatch {
                    title: Some(title),
                    detail: Some(detail),
                    status: Some(status),
                    priority: Some(priority),
                    tags: Some(tags),
                    project_id: Some(project_id),
                    ..Default::default()
                },
            ) {
                Ok(_) => {
                    self.close_modal(cx);
                    self.show_toast("已更新需求", cx);
                }
                Err(err) => {
                    self.modal_error = Some(ModalError {
                        field: ModalErrorField::General,
                        message: format!("保存需求失败：{err}"),
                    });
                    cx.notify();
                }
            },
        }
    }

    pub(crate) fn jump_to_todo_session(
        &mut self,
        session_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(rec) = self.service.session_record(&session_id) else {
            self.show_toast("关联会话已不存在", cx);
            return;
        };
        self.select_domain(DomainTab::Agent, window, cx);
        if !is_internal_project_id(&rec.project_id) {
            self.selected_project_id = Some(rec.project_id.clone());
            self.expanded_projects.insert(rec.project_id);
        }
        self.select_session(rec.id, cx);
        self.flush_pending_main_composer_text(window, cx);
        cx.notify();
    }

    /// Shared post-dispatch handoff: links `linked_session_id`, advances `Backlog -> InProgress`,
    /// focuses the target Agent session, attaches deduplicated `@需求` chips, and shows feedback.
    fn attach_dispatched_todos_to_session(
        &mut self,
        items: Vec<TodoItem>,
        project_id: &str,
        session_id: String,
        toast_msg: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for item in &items {
            let next_status = (item.status == TodoStatus::Backlog).then_some(TodoStatus::InProgress);
            let _ = self.service.update_todo(
                &item.id,
                TodoPatch {
                    status: next_status,
                    linked_session_id: Some(Some(session_id.clone())),
                    ..Default::default()
                },
            );
        }

        self.transition_domain_to(DomainTab::Agent, cx);
        if !is_internal_project_id(project_id) {
            self.selected_project_id = Some(project_id.to_owned());
            self.expanded_projects.insert(project_id.to_owned());
        }
        self.close_terminal_dock(cx);
        self.set_selected_session_id(Some(session_id), cx);
        self.flush_pending_main_composer_text(window, cx);

        let fresh_items: Vec<TodoItem> = items
            .into_iter()
            .map(|item| self.service.get_todo(&item.id).unwrap_or(item))
            .collect();
        let refs = self.pending_context_refs_for_mut(TimelineSlot::Main);
        for item in fresh_items {
            let target = PendingContextRef::Todo(item);
            if !refs.iter().any(|existing| existing.same_target(&target)) {
                refs.push(target);
            }
        }
        self.main_slot.input.update(cx, |st, cx| {
            st.focus(window, cx);
        });
        self.refresh_current_agent(false);
        self.save_ui_prefs();
        self.refresh_changed_files(cx);
        self.show_toast(toast_msg, cx);
    }

    /// Dispatches one or multiple To-Do items into an existing Agent session's composer,
    /// preserving any unsent draft, linking `linked_session_id`, and advancing `Backlog` items
    /// to `InProgress`.
    pub(crate) fn dispatch_todos_to_existing_session(
        &mut self,
        todo_ids: Vec<String>,
        target_session_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(rec) = self.service.session_record(&target_session_id) else {
            self.show_toast("目标会话已不存在", cx);
            return;
        };
        let items: Vec<TodoItem> = todo_ids
            .iter()
            .filter_map(|id| self.service.get_todo(id))
            .collect();
        if items.is_empty() {
            self.show_toast("未找到可派发的需求", cx);
            return;
        }
        let count = items.len();
        self.close_modal(cx);
        self.todo_drawer.clear_batch_selection();
        let msg = if count == 1 {
            format!("已将需求挂载至会话「{}」输入框，可补充说明或按 Enter 发送", rec.title)
        } else {
            format!(
                "已将 {count} 项需求挂载至会话「{}」输入框，可补充说明或按 Enter 发送",
                rec.title
            )
        };
        self.attach_dispatched_todos_to_session(
            items,
            &rec.project_id,
            rec.id,
            msg,
            window,
            cx,
        );
        cx.notify();
    }

    /// Creates a new Agent session with one or multiple To-Do items attached as `@需求`
    /// context chips, links `linked_session_id` on every dispatched item, and advances
    /// `Backlog` items to `InProgress`.
    pub(crate) fn start_todos_in_new_session(
        &mut self,
        todo_ids: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let items: Vec<TodoItem> = todo_ids
            .iter()
            .filter_map(|id| self.service.get_todo(id))
            .collect();
        if items.is_empty() {
            self.show_toast("未找到可派发的需求", cx);
            return;
        }
        let project_id = items
            .iter()
            .find_map(|item| {
                item.project_id
                    .clone()
                    .filter(|pid| self.service.get_project(pid).is_some())
            })
            .or_else(|| match &self.todo_drawer.scope {
                TodoDrawerScope::Project(pid) if self.service.get_project(pid).is_some() => {
                    Some(pid.clone())
                }
                _ => None,
            })
            .or_else(|| self.active_non_internal_project_id())
            .or_else(|| self.service.list_projects().into_iter().next().map(|p| p.id));
        let Some(project_id) = project_id else {
            self.show_toast("请先添加一个项目目录再开始实现", cx);
            self.open_add_project_modal(window, cx);
            return;
        };
        if self.creating_session {
            return;
        }
        self.creating_session = true;
        self.close_modal(cx);
        self.todo_drawer.clear_batch_selection();
        cx.notify();

        let svc = Arc::clone(&self.service);
        let kind = self.session_agent;
        let count = items.len();
        let title = if count == 1 {
            Some(items[0].title.clone())
        } else {
            Some(format!(
                "{} 等 {count} 项需求",
                truncate_chars_ellipsis(&items[0].title, 18)
            ))
        };
        let dispatch_items = items;

        cx.spawn_in(window, async move |this, cx| {
            let rt = svc.runtime().clone();
            let pid_inner = project_id.clone();
            let handle = rt.spawn(async move {
                let rec = svc
                    .create_session_in_workdir(
                        &pid_inner,
                        kind,
                        title,
                        SessionWorkdirSpec::ProjectRoot,
                    )
                    .await?;
                let sid = rec.id.clone();
                let svc_conn = Arc::clone(&svc);
                svc.runtime().spawn(async move {
                    let _ = svc_conn.ensure_connected(&sid).await;
                });
                Ok::<_, anyhow::Error>(rec)
            });
            let outcome = handle.await;
            let _ = this.update_in(cx, |app, window, cx| {
                app.creating_session = false;
                match outcome {
                    Ok(Ok(rec)) => {
                        let msg = if count == 1 {
                            "已新开实现会话并挂载需求，可补充说明或按 Enter 发送".to_owned()
                        } else {
                            format!("已新开实现会话并挂载 {count} 项需求，可补充说明或按 Enter 发送")
                        };
                        app.attach_dispatched_todos_to_session(
                            dispatch_items,
                            &project_id,
                            rec.id,
                            msg,
                            window,
                            cx,
                        );
                    }
                    Ok(Err(err)) => {
                        app.show_toast(format!("创建实现会话失败：{err}"), cx);
                    }
                    Err(err) => {
                        app.show_toast(format!("创建实现会话异常：{err}"), cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Shared session-picker Popover for dispatching 1 or N To-Do items to either an
    /// existing non-archived session or a newly created session.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn render_todo_dispatch_popover(
        &self,
        popover_id: &'static str,
        anchor: Anchor,
        trigger: Button,
        todo_ids: Vec<String>,
        preferred_project_id: Option<String>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let count = todo_ids.len();
        let app_weak = cx.entity().downgrade();
        let preferred_pid = preferred_project_id.or_else(|| self.active_non_internal_project_id());
        let active_sid = self.selected_session_id.clone();

        Popover::new(popover_id)
            .anchor(anchor)
            .appearance(false)
            .trigger(trigger)
            .content(move |_, _, cx| {
                let pop = cx.entity();
                let Some(app_ent) = app_weak.upgrade() else {
                    return menu_panel().w(px(300.0));
                };
                let (matching, others) = {
                    let app = app_ent.read(cx);
                    let projects = app.service.list_projects();
                    let proj_names: HashMap<String, String> =
                        projects.into_iter().map(|p| (p.id, p.name)).collect();
                    let all_sessions: Vec<_> = app
                        .service
                        .list_sessions(None)
                        .into_iter()
                        .filter(|s| !s.archived && !is_internal_project_id(&s.project_id))
                        .map(|s| {
                            let proj_name = proj_names
                                .get(&s.project_id)
                                .cloned()
                                .unwrap_or_default();
                            let matches = preferred_pid.as_deref() == Some(s.project_id.as_str());
                            let is_active = active_sid.as_deref() == Some(s.id.as_str());
                            (s, proj_name, matches, is_active)
                        })
                        .collect();
                    all_sessions
                        .into_iter()
                        .partition::<Vec<_>, _>(|(_, _, m, _)| *m)
                };

                let render_group =
                    |group_label: &'static str,
                     rows_data: &[(aio_workbench::SessionRecord, String, bool, bool)]| {
                        let rows: Vec<_> = rows_data
                            .iter()
                            .map(|(sess, proj_name, _, is_active)| {
                                let p = pop.clone();
                                let app = app_weak.clone();
                                let ids = todo_ids.clone();
                                let sid = sess.id.clone();
                                let subtitle = if proj_name.is_empty() {
                                    sess.agent_kind.name().to_owned()
                                } else {
                                    format!("{proj_name} · {}", sess.agent_kind.name())
                                };
                                div()
                                    .id(SharedString::from(format!(
                                        "{popover_id}-sess-{}",
                                        sess.id
                                    )))
                                    .w_full()
                                    .px_2p5()
                                    .py_1p5()
                                    .rounded(px(RADIUS_MD))
                                    .cursor_pointer()
                                    .bg(if *is_active {
                                        c(BG_ACTIVE)
                                    } else {
                                        gpui::transparent_black()
                                    })
                                    .hover(|s| s.bg(c(BG_HOVER)))
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_2()
                                    .on_click(move |_, window, cx| {
                                        p.update(cx, |st, cx| st.dismiss(window, cx));
                                        let ids_click = ids.clone();
                                        let sid_click = sid.clone();
                                        let _ = app.update(cx, |this, cx| {
                                            this.dispatch_todos_to_existing_session(
                                                ids_click, sid_click, window, cx,
                                            );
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
                                                    .size(px(6.5))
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
                                                            .text_size(text_caption())
                                                            .line_height(lh_caption())
                                                            .font_weight(if *is_active {
                                                                FontWeight::SEMIBOLD
                                                            } else {
                                                                FontWeight::NORMAL
                                                            })
                                                            .text_color(c(TEXT_PRIMARY))
                                                            .child(sess.title.clone()),
                                                    )
                                                    .child(
                                                        div()
                                                            .truncate()
                                                            .text_size(text_micro())
                                                            .text_color(c(TEXT_MUTED))
                                                            .child(subtitle),
                                                    ),
                                            ),
                                    )
                                    .when(*is_active, |row| {
                                        row.child(
                                            div()
                                                .flex_shrink_0()
                                                .px_1p5()
                                                .py(px(1.0))
                                                .rounded(px(4.0))
                                                .bg(c(ACCENT_BLUE_BG))
                                                .text_size(text_micro())
                                                .text_color(c(ACCENT_BLUE))
                                                .child("当前"),
                                        )
                                    })
                            })
                            .collect();

                        div()
                            .w_full()
                            .flex()
                            .flex_col()
                            .gap_0p5()
                            .child(menu_section_header(group_label, None))
                            .children(rows)
                    };

                let empty = matching.is_empty() && others.is_empty();
                let pop_new = pop.clone();
                let app_new = app_weak.clone();
                let ids_new = todo_ids.clone();

                menu_panel()
                    .w(px(308.0))
                    .child(
                        div()
                            .px_2()
                            .py_1()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .text_size(text_caption())
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(c(TEXT_PRIMARY))
                                    .child(icon(IconName::Inbox, 12.0).text_color(c(ACCENT_BLUE)))
                                    .child(if count == 1 {
                                        "派发该需求".to_owned()
                                    } else {
                                        format!("派发 {count} 项需求")
                                    }),
                            )
                            .child(
                                div()
                                    .text_size(text_micro())
                                    .text_color(c(TEXT_MUTED))
                                    .child("选择目标会话"),
                            ),
                    )
                    .child(menu_divider())
                    .child(
                        div()
                            .id(SharedString::from(format!("{popover_id}-list")))
                            .max_h(px(260.0))
                            .overflow_y_scroll()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .when(!matching.is_empty(), |d| {
                                d.child(render_group("当前项目会话", &matching))
                            })
                            .when(!others.is_empty(), |d| {
                                d.child(render_group(
                                    if matching.is_empty() {
                                        "现存会话"
                                    } else {
                                        "其他项目会话"
                                    },
                                    &others,
                                ))
                            })
                            .when(empty, |d| {
                                d.child(
                                    div()
                                        .px_2p5()
                                        .py_3()
                                        .text_size(text_caption())
                                        .text_color(c(TEXT_MUTED))
                                        .child("暂无现存会话，可直接点击下方新开"),
                                )
                            }),
                    )
                    .child(menu_divider())
                    .child(
                        div()
                            .id(SharedString::from(format!("{popover_id}-new-session")))
                            .w_full()
                            .px_2p5()
                            .py_1p5()
                            .rounded(px(RADIUS_MD))
                            .cursor_pointer()
                            .hover(|s| s.bg(c(BG_HOVER)))
                            .flex()
                            .items_center()
                            .gap_2()
                            .text_size(text_caption())
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(ACCENT_BLUE))
                            .on_click(move |_, window, cx| {
                                pop_new.update(cx, |st, cx| st.dismiss(window, cx));
                                let ids_click = ids_new.clone();
                                let _ = app_new.update(cx, |this, cx| {
                                    this.start_todos_in_new_session(ids_click, window, cx);
                                });
                            })
                            .child(icon(IconName::Plus, 12.5).text_color(c(ACCENT_BLUE)))
                            .child(if count == 1 {
                                "新开会话实现".to_owned()
                            } else {
                                format!("新开会话并导入 {count} 项需求")
                            }),
                    )
            })
            .into_any_element()
    }

    pub fn render_todo_drawer(&self, width: f32, cx: &mut Context<Self>) -> AnyElement {
        let projects = self.service.list_projects();
        let all_in_scope: Vec<TodoItem> = match &self.todo_drawer.scope {
            TodoDrawerScope::All => self.service.list_todos(None),
            TodoDrawerScope::GlobalOnly => self
                .service
                .list_todos(None)
                .into_iter()
                .filter(|item| item.project_id.is_none())
                .collect(),
            TodoDrawerScope::Project(pid) => self.service.list_todos(Some(pid)),
        };
        let open_in_scope = all_in_scope.iter().filter(|i| i.status.is_open()).count();
        let items: Vec<TodoItem> = all_in_scope
            .into_iter()
            .filter(|i| self.todo_drawer.filter.matches(i.status))
            .filter(|i| {
                self.todo_drawer
                    .priority_filter
                    .is_none_or(|p| i.priority == p)
            })
            .collect();

        let mcp_enabled = self.service.agent_settings().todo_mcp_enabled;
        let resizing_this = self.resizing == Some(ResizeTarget::BotDock);

        // Project scope dropdown in header (replaces ambiguous segmented tab).
        let scope_label = match &self.todo_drawer.scope {
            TodoDrawerScope::All => "全部项目".to_owned(),
            TodoDrawerScope::GlobalOnly => "全局待办".to_owned(),
            TodoDrawerScope::Project(pid) => projects
                .iter()
                .find(|p| &p.id == pid)
                .map(|p| p.name.clone())
                .unwrap_or_else(|| "全部项目".to_owned()),
        };
        let app_for_scope = cx.entity().downgrade();
        let current_scope = self.todo_drawer.scope.clone();
        let projects_for_menu = projects.clone();
        let scope_dropdown = Popover::new("todo-scope-popover")
            .anchor(Anchor::TopRight)
            .appearance(false)
            .trigger(
                todo_dropdown_trigger("todo-scope-trigger", 26.0, false)
                    .tooltip("按项目筛选需求池")
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .text_size(text_micro())
                            .text_color(c(TEXT_SECONDARY))
                            .child(icon(IconName::FolderOpen, 12.0).text_color(c(TEXT_MUTED)))
                            .child(div().max_w(px(108.0)).truncate().child(scope_label))
                            .child(icon(IconName::ChevronDown, 11.0).text_color(c(TEXT_MUTED))),
                    ),
            )
            .content(move |_, _, cx| {
                let pop = cx.entity();
                let make_scope_row =
                    |id: SharedString, label: String, target: TodoDrawerScope| {
                        let selected = current_scope == target;
                        let p = pop.clone();
                        let app = app_for_scope.clone();
                        menu_item_row(id, selected)
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .w(px(14.0))
                                            .flex_shrink_0()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .when(selected, |d| {
                                                d.child(
                                                    icon(IconName::Check, 12.5)
                                                        .text_color(c(ACCENT_BLUE)),
                                                )
                                            }),
                                    )
                                    .child(div().min_w_0().truncate().child(label)),
                            )
                            .on_click(move |_, window, cx| {
                                p.update(cx, |st, cx| st.dismiss(window, cx));
                                let _ = app.update(cx, |this, cx| {
                                    this.todo_drawer.scope = target.clone();
                                    cx.notify();
                                });
                            })
                    };

                menu_panel()
                    .w(px(188.0))
                    .child(make_scope_row(
                        "todo-scope-opt-all".into(),
                        "全部项目".to_owned(),
                        TodoDrawerScope::All,
                    ))
                    .child(make_scope_row(
                        "todo-scope-opt-global".into(),
                        "仅全局待办".to_owned(),
                        TodoDrawerScope::GlobalOnly,
                    ))
                    .when(!projects_for_menu.is_empty(), |panel| {
                        panel.child(menu_divider()).children(
                            projects_for_menu.iter().enumerate().map(|(i, proj)| {
                                make_scope_row(
                                    SharedString::from(format!("todo-scope-opt-proj-{i}")),
                                    proj.name.clone(),
                                    TodoDrawerScope::Project(proj.id.clone()),
                                )
                            }),
                        )
                    })
            });

        let header = div()
            .h(px(SUBBAR_HEIGHT))
            .px_3p5()
            .flex_shrink_0()
            .border_b_1()
            .border_color(c(BORDER_SUBTLE))
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .min_w_0()
                    .child(icon(IconName::Inbox, 14.0).text_color(c(ACCENT_BLUE)))
                    .child(
                        div()
                            .text_size(text_caption())
                            .line_height(lh_caption())
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(TEXT_PRIMARY))
                            .whitespace_nowrap()
                            .child("需求池"),
                    )
                    .child(
                        subtle_chip()
                            .id("todo-mcp-status-chip")
                            .h(px(20.0))
                            .px_1p5()
                            .gap_1()
                            .text_size(text_micro())
                            .tooltip(tip(if mcp_enabled {
                                "对话 MCP 已启用 · 对话中可直接让智能体记录或更新需求池"
                            } else {
                                "对话 MCP 已关闭 · 可在「设置 → 智能体」中开启"
                            }))
                            .child(
                                div()
                                    .size(px(5.0))
                                    .rounded_full()
                                    .bg(c(if mcp_enabled {
                                        ACCENT_GREEN
                                    } else {
                                        TEXT_MUTED
                                    })),
                            )
                            .child(format!("{open_in_scope} 待办")),
                    ),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .child(scope_dropdown)
                    .child(
                        div()
                            .id("todo-drawer-new-btn")
                            .h(px(26.0))
                            .px_2()
                            .rounded(px(RADIUS_MD))
                            .bg(c(BG_INPUT))
                            .border_1()
                            .border_color(c(BORDER_SUBTLE))
                            .shadow(control_inset_shadow())
                            .cursor_pointer()
                            .hover(|s| {
                                s.bg(c(BG_HOVER))
                                    .border_color(c(BORDER_STRONG))
                                    .text_color(c(TEXT_PRIMARY))
                            })
                            .flex()
                            .items_center()
                            .gap_1()
                            .text_size(text_micro())
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(c(TEXT_SECONDARY))
                            .tooltip(tip("新建待办需求"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_new_todo_modal(window, cx);
                            }))
                            .child(icon(IconName::Plus, 12.0))
                            .child("新建"),
                    )
                    .child(
                        icon_action_trigger("todo-drawer-close", false)
                            .tooltip(tip("收起需求池"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.close_todo_drawer(cx);
                            }))
                            .child(icon(IconName::X, 14.0)),
                    ),
            );

        // Priority filter dropdown on the filter bar (`全部优先级` / `高` / `中` / `低`).
        let prio_filter = self.todo_drawer.priority_filter;
        let app_for_prio_filter = cx.entity().downgrade();
        let prio_filter_dropdown = Popover::new("todo-priority-filter-popover")
            .anchor(Anchor::TopRight)
            .appearance(false)
            .trigger(
                todo_dropdown_trigger("todo-priority-filter-trigger", 24.0, prio_filter.is_some())
                    .rounded(px(RADIUS_SM))
                    .tooltip("按优先级筛选")
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .text_size(text_micro())
                            .text_color(c(if prio_filter.is_some() {
                                TEXT_PRIMARY
                            } else {
                                TEXT_SECONDARY
                            }))
                            .when_some(prio_filter, |d, p| {
                                let (dot, _) = priority_visual(p);
                                d.child(div().size(px(5.5)).rounded_full().bg(c(dot)))
                            })
                            .child(match prio_filter {
                                Some(p) => format!("{}优先级", p.label()),
                                None => "全部优先级".to_owned(),
                            })
                            .child(icon(IconName::ChevronDown, 10.5).text_color(c(TEXT_MUTED))),
                    ),
            )
            .content(move |_, _, cx| {
                let pop = cx.entity();
                let all_selected = prio_filter.is_none();
                let pop_all = pop.clone();
                let app_all = app_for_prio_filter.clone();
                menu_panel()
                    .w(px(148.0))
                    .child(
                        menu_item_row("todo-prio-filter-all", all_selected)
                            .child("全部优先级")
                            .when(all_selected, |row| {
                                row.child(icon(IconName::Check, 12.5).text_color(c(ACCENT_BLUE)))
                            })
                            .on_click(move |_, window, cx| {
                                pop_all.update(cx, |st, cx| st.dismiss(window, cx));
                                let _ = app_all.update(cx, |this, cx| {
                                    this.todo_drawer.priority_filter = None;
                                    cx.notify();
                                });
                            }),
                    )
                    .child(menu_divider())
                    .children(TodoPriority::ALL.into_iter().map(|prio| {
                        let selected = prio_filter == Some(prio);
                        let (dot, label) = priority_visual(prio);
                        let p = pop.clone();
                        let app = app_for_prio_filter.clone();
                        menu_item_row(
                            SharedString::from(format!("todo-prio-filter-{prio:?}")),
                            selected,
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(div().size(px(6.5)).rounded_full().bg(c(dot)))
                                .child(format!("{label}优先级")),
                        )
                        .when(selected, |row| {
                            row.child(icon(IconName::Check, 12.5).text_color(c(ACCENT_BLUE)))
                        })
                        .on_click(move |_, window, cx| {
                            p.update(cx, |st, cx| st.dismiss(window, cx));
                            let _ = app.update(cx, |this, cx| {
                                this.todo_drawer.priority_filter = Some(prio);
                                cx.notify();
                            });
                        })
                    }))
            });

        let batch_mode = self.todo_drawer.batch_mode;
        let visible_ids: Vec<String> = items.iter().map(|i| i.id.clone()).collect();
        let selected_ordered_ids: Vec<String> = visible_ids
            .iter()
            .filter(|id| self.todo_drawer.selected_ids.contains(*id))
            .cloned()
            .collect();
        let selected_count = selected_ordered_ids.len();
        let all_visible_selected = !visible_ids.is_empty() && selected_count == visible_ids.len();

        let filter_bar = div()
            .px_3p5()
            .py_2()
            .flex_shrink_0()
            .border_b_1()
            .border_color(c(BORDER_SUBTLE))
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .children(TodoStatusFilter::ALL.into_iter().map(|f| {
                        let active = self.todo_drawer.filter == f;
                        div()
                            .id(SharedString::from(format!("todo-filter-{f:?}")))
                            .h(px(24.0))
                            .px_2()
                            .rounded(px(RADIUS_SM))
                            .cursor_pointer()
                            .bg(if active {
                                c(BG_ACTIVE)
                            } else {
                                gpui::transparent_black()
                            })
                            .when(!active, |d| d.hover(|s| s.bg(c(BG_HOVER))))
                            .flex()
                            .items_center()
                            .text_size(text_micro())
                            .font_weight(if active {
                                FontWeight::MEDIUM
                            } else {
                                FontWeight::NORMAL
                            })
                            .text_color(c(if active {
                                TEXT_PRIMARY
                            } else {
                                TEXT_MUTED
                            }))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.todo_drawer.filter = f;
                                cx.notify();
                            }))
                            .child(f.label())
                    })),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .child(prio_filter_dropdown)
                    .child(
                        div()
                            .id("todo-batch-mode-toggle")
                            .h(px(24.0))
                            .px_2()
                            .rounded(px(RADIUS_SM))
                            .bg(c(if batch_mode { BG_ACTIVE } else { BG_INPUT }))
                            .border_1()
                            .border_color(c(if batch_mode {
                                ACCENT_BLUE
                            } else {
                                BORDER_SUBTLE
                            }))
                            .shadow(control_inset_shadow())
                            .cursor_pointer()
                            .hover(|s| {
                                s.bg(c(BG_HOVER))
                                    .border_color(c(if batch_mode {
                                        ACCENT_BLUE
                                    } else {
                                        BORDER_STRONG
                                    }))
                            })
                            .flex()
                            .items_center()
                            .text_size(text_micro())
                            .font_weight(if batch_mode {
                                FontWeight::MEDIUM
                            } else {
                                FontWeight::NORMAL
                            })
                            .text_color(c(if batch_mode {
                                ACCENT_BLUE
                            } else {
                                TEXT_SECONDARY
                            }))
                            .tooltip(tip(if batch_mode {
                                "退出多选模式"
                            } else {
                                "多选需求并批量派发到现存或新建会话"
                            }))
                            .on_click(cx.listener(|this, _, _, cx| {
                                if this.todo_drawer.batch_mode {
                                    this.todo_drawer.clear_batch_selection();
                                } else {
                                    this.todo_drawer.batch_mode = true;
                                }
                                cx.notify();
                            }))
                            .child(if batch_mode { "取消" } else { "多选" }),
                    ),
            );

        let batch_preferred_pid = items
            .iter()
            .filter(|item| self.todo_drawer.selected_ids.contains(&item.id))
            .find_map(|item| item.project_id.clone())
            .or_else(|| match &self.todo_drawer.scope {
                TodoDrawerScope::Project(pid) => Some(pid.clone()),
                _ => None,
            });
        let batch_bar = batch_mode.then(|| {
            let visible_for_toggle = visible_ids.clone();
            let dispatch_control = if selected_count > 0 {
                let trigger = primary_button("todo-batch-dispatch-trigger")
                    .h(px(28.0))
                    .px_2p5()
                    .rounded(px(RADIUS_MD))
                    .text_size(text_micro())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(icon(IconName::Play, 11.0))
                            .child(format!("派发 ({selected_count})"))
                            .child(icon(IconName::ChevronDown, 11.0)),
                    );
                self.render_todo_dispatch_popover(
                    "todo-batch-dispatch-popover",
                    Anchor::BottomRight,
                    trigger,
                    selected_ordered_ids.clone(),
                    batch_preferred_pid.clone(),
                    cx,
                )
            } else {
                div()
                    .h(px(28.0))
                    .px_2p5()
                    .rounded(px(RADIUS_MD))
                    .bg(c(BG_INPUT))
                    .border_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .items_center()
                    .gap_1()
                    .text_size(text_micro())
                    .text_color(c(TEXT_MUTED))
                    .child("请选择需求")
                    .into_any_element()
            };

            div()
                .px_3p5()
                .py_2()
                .flex_shrink_0()
                .bg(c(BG_PANEL))
                .border_t_1()
                .border_color(c(BORDER_SUBTLE))
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .text_size(text_micro())
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(c(if selected_count > 0 {
                                    TEXT_PRIMARY
                                } else {
                                    TEXT_MUTED
                                }))
                                .child(format!("已选 {selected_count} 项")),
                        )
                        .when(!visible_ids.is_empty(), |row| {
                            row.child(
                                div()
                                    .id("todo-batch-select-all")
                                    .px_1p5()
                                    .py_0p5()
                                    .rounded(px(RADIUS_SM))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(c(BG_HOVER)).text_color(c(TEXT_PRIMARY)))
                                    .text_size(text_micro())
                                    .text_color(c(ACCENT_BLUE))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if all_visible_selected {
                                            this.todo_drawer.selected_ids.clear();
                                        } else {
                                            for id in &visible_for_toggle {
                                                this.todo_drawer.selected_ids.insert(id.clone());
                                            }
                                        }
                                        cx.notify();
                                    }))
                                    .child(if all_visible_selected { "清空" } else { "全选" }),
                            )
                        }),
                )
                .child(dispatch_control)
        });

        let body = if items.is_empty() {
            div()
                .flex_1()
                .min_h_0()
                .px_5()
                .py_10()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap_2p5()
                .child(
                    div()
                        .size(px(36.0))
                        .rounded(px(RADIUS_LG))
                        .bg(c(BG_CARD))
                        .border_1()
                        .border_color(c(BORDER_SUBTLE))
                        .shadow(control_inset_shadow())
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon(IconName::Inbox, 17.0).text_color(c(TEXT_MUTED))),
                )
                .child(
                    div()
                        .text_size(text_caption())
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(c(TEXT_SECONDARY))
                        .child("暂无匹配的待办事项"),
                )
                .child(
                    div()
                        .text_center()
                        .text_size(text_micro())
                        .text_color(c(TEXT_MUTED))
                        .child(if mcp_enabled {
                            "点击「新建需求」手动录入，或在对话中让智能体帮你记录"
                        } else {
                            "点击「新建需求」手动录入，或在「设置 → 智能体」开启 MCP 自动录入"
                        }),
                )
                .child(
                    compact_button("todo-empty-new-btn")
                        .mt_1()
                        .icon(IconName::Plus)
                        .label("新建需求")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_new_todo_modal(window, cx);
                        })),
                )
                .into_any_element()
        } else {
            let show_project_badge = matches!(self.todo_drawer.scope, TodoDrawerScope::All);
            let project_names: std::collections::HashMap<&str, &str> = if show_project_badge {
                projects
                    .iter()
                    .map(|p| (p.id.as_str(), p.name.as_str()))
                    .collect()
            } else {
                std::collections::HashMap::new()
            };
            div()
                .id("todo-drawer-list")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .p_3()
                .flex()
                .flex_col()
                .gap_2()
                .children(items.into_iter().map(|item| {
                    let is_selected = self.todo_drawer.selected_ids.contains(&item.id);
                    let project_name = if show_project_badge {
                        item.project_id
                            .as_deref()
                            .and_then(|pid| project_names.get(pid).copied())
                    } else {
                        None
                    };
                    self.render_todo_card(item, project_name, batch_mode, is_selected, cx)
                }))
                .into_any_element()
        };

        div()
            .id("global-todo-drawer-panel")
            .relative()
            .w(px(width + 12.0))
            .h_full()
            .pr_3()
            .pb_3()
            .flex_shrink_0()
            .child(
                crate::ui::island_frame(BG_CANVAS)
                    .size_full()
                    .when(resizing_this, |d| d.border_color(c(BORDER_STRONG)))
                    .child(header)
                    .child(filter_bar)
                    .child(body)
                    .when_some(batch_bar, |frame, bar| frame.child(bar)),
            )
            .child(
                div()
                    .id("todo-drawer-resize-handle")
                    .group("todo-drawer-seam")
                    .absolute()
                    .left(px(-10.0))
                    .top_0()
                    .bottom(px(12.0))
                    .w(px(8.0))
                    .cursor_col_resize()
                    .flex()
                    .items_center()
                    .justify_center()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.resizing = Some(ResizeTarget::BotDock);
                            cx.stop_propagation();
                            cx.notify();
                        }),
                    )
                    .child(
                        div()
                            .w(px(3.0))
                            .h(px(40.0))
                            .rounded_full()
                            .bg(c(if resizing_this {
                                ACCENT_BLUE
                            } else {
                                BORDER_STRONG
                            }))
                            .when(!resizing_this, |d| {
                                d.opacity(0.0).group_hover("todo-drawer-seam", |s| s.opacity(0.85))
                            }),
                    ),
            )
            .into_any_element()
    }

    fn render_todo_card(
        &self,
        item: TodoItem,
        project_name: Option<&str>,
        batch_mode: bool,
        is_selected: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_done = item.status == TodoStatus::Done;
        let is_in_progress = item.status == TodoStatus::InProgress;
        let (status_bg, status_fg, status_dot) = match item.status {
            TodoStatus::InProgress => (ACCENT_BLUE_BG, ACCENT_BLUE, ACCENT_BLUE),
            TodoStatus::Done => (ACCENT_GREEN_BG, ACCENT_GREEN, ACCENT_GREEN),
            TodoStatus::Backlog => (BG_INPUT, TEXT_SECONDARY, TEXT_MUTED),
            TodoStatus::Archived => (BG_INPUT, TEXT_MUTED, TEXT_MUTED),
        };
        let (prio_bg, prio_fg, prio_dot, prio_label) = match item.priority {
            TodoPriority::High => (ACCENT_RED_BG, ACCENT_RED, ACCENT_RED, "高优"),
            TodoPriority::Medium => (ACCENT_AMBER_BG, ACCENT_AMBER, ACCENT_AMBER, "中优"),
            TodoPriority::Low => (BG_INPUT, TEXT_MUTED, TEXT_MUTED, "低优"),
        };
        let proj_name = project_name.map(str::to_owned);

        let id_toggle = item.id.clone();
        let next_status = item.status.toggle_done();
        let id_select_chk = item.id.clone();
        let id_body = item.id.clone();
        let card_group = SharedString::from(format!("todo-card-grp-{}", item.id));
        let file_count = item.related_files.len();

        // Square checkbox for batch multi-select vs. circular status ring for completion toggle
        // so users can distinguish selection from done state at a glance.
        let left_box = if batch_mode {
            div()
                .id(SharedString::from(format!("todo-select-{}", item.id)))
                .mt(px(2.0))
                .size(px(16.0))
                .flex_shrink_0()
                .rounded(px(4.0))
                .border_1()
                .border_color(c(if is_selected {
                    ACCENT_BLUE
                } else {
                    BORDER_STRONG
                }))
                .bg(c(if is_selected { ACCENT_BLUE } else { BG_INPUT }))
                .cursor_pointer()
                .flex()
                .items_center()
                .justify_center()
                .on_click(cx.listener(move |this, _, _, cx| {
                    if !this.todo_drawer.selected_ids.remove(&id_select_chk) {
                        this.todo_drawer.selected_ids.insert(id_select_chk.clone());
                    }
                    cx.notify();
                }))
                .when(is_selected, |d| {
                    d.child(icon(IconName::Check, 11.0).text_color(c(CTA_FG)))
                })
        } else {
            div()
                .id(SharedString::from(format!("todo-check-{}", item.id)))
                .mt(px(2.0))
                .size(px(16.0))
                .flex_shrink_0()
                .rounded_full()
                .border_1()
                .border_color(c(if is_done {
                    ACCENT_GREEN
                } else if is_in_progress {
                    ACCENT_BLUE
                } else {
                    BORDER_STRONG
                }))
                .bg(c(if is_done { ACCENT_GREEN } else { BG_INPUT }))
                .cursor_pointer()
                .when(!is_done, |d| {
                    d.hover(|s| s.border_color(c(ACCENT_GREEN)))
                })
                .flex()
                .items_center()
                .justify_center()
                .tooltip(tip(if is_done {
                    "重新打开"
                } else {
                    "标记已完成"
                }))
                .on_click(cx.listener(move |this, _, _, cx| {
                    let _ = this.service.update_todo(
                        &id_toggle,
                        TodoPatch {
                            status: Some(next_status),
                            ..Default::default()
                        },
                    );
                    cx.notify();
                }))
                .when(is_done, |d| {
                    d.child(icon(IconName::Check, 11.0).text_color(c(CTA_FG)))
                })
                .when(is_in_progress, |d| {
                    d.child(div().size(px(6.0)).rounded_full().bg(c(ACCENT_BLUE)))
                })
        };

        div()
            .id(SharedString::from(format!("todo-card-{}", item.id)))
            .group(card_group.clone())
            .w_full()
            .px_3()
            .py_2p5()
            .rounded(px(RADIUS_LG))
            .bg(c(if batch_mode && is_selected {
                BG_ACTIVE
            } else {
                BG_CARD
            }))
            .border_1()
            .border_color(c(if batch_mode && is_selected {
                ACCENT_BLUE
            } else {
                BORDER_SUBTLE
            }))
            .shadow(surface_shadow())
            .hover(|s| {
                s.border_color(c(if batch_mode && is_selected {
                    ACCENT_BLUE
                } else {
                    BORDER_STRONG
                }))
            })
            .flex()
            .items_start()
            .gap_2()
            .child(left_box)
            .child(
                div()
                    .id(SharedString::from(format!("todo-body-{}", item.id)))
                    .flex_1()
                    .min_w_0()
                    .cursor_pointer()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if batch_mode {
                            if !this.todo_drawer.selected_ids.remove(&id_body) {
                                this.todo_drawer.selected_ids.insert(id_body.clone());
                            }
                            cx.notify();
                        } else {
                            this.open_todo_detail_modal(id_body.clone(), cx);
                        }
                    }))
                    .child(
                        div()
                            .flex()
                            .items_start()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(text_caption())
                                    .line_height(lh_caption())
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(c(if is_done {
                                        TEXT_MUTED
                                    } else {
                                        TEXT_PRIMARY
                                    }))
                                    .when(is_done, |d| d.line_through())
                                    .child(item.title.clone()),
                            )
                            .when(!batch_mode, |row| {
                                row.child(
                                    div()
                                        .mt(px(2.0))
                                        .flex_shrink_0()
                                        .text_color(c(TEXT_MUTED))
                                        .opacity(0.45)
                                        .group_hover(card_group, |s| {
                                            s.opacity(1.0).text_color(c(TEXT_PRIMARY))
                                        })
                                        .child(icon(IconName::ChevronRight, 13.0)),
                                )
                            }),
                    )
                    .child(
                        // Primary metadata row: unified soft status + priority pills, quiet project name,
                        // and right-anchored file counter.
                        div()
                            .mt(px(3.0))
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
                                    .overflow_hidden()
                                    .child(
                                        div()
                                            .h(px(19.0))
                                            .px_1p5()
                                            .flex_shrink_0()
                                            .rounded(px(RADIUS_SM))
                                            .bg(c(status_bg))
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .text_size(text_micro())
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(c(status_fg))
                                            .child(
                                                div()
                                                    .size(px(5.0))
                                                    .rounded_full()
                                                    .bg(c(status_dot)),
                                            )
                                            .child(item.status.label()),
                                    )
                                    .child(
                                        div()
                                            .h(px(19.0))
                                            .px_1p5()
                                            .flex_shrink_0()
                                            .rounded(px(RADIUS_SM))
                                            .bg(c(prio_bg))
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .text_size(text_micro())
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(c(prio_fg))
                                            .child(
                                                div()
                                                    .size(px(5.0))
                                                    .rounded_full()
                                                    .bg(c(prio_dot)),
                                            )
                                            .child(prio_label),
                                    )
                                    .when_some(proj_name, |row, pname| {
                                        row.child(
                                            div()
                                                .ml(px(2.0))
                                                .min_w_0()
                                                .flex()
                                                .items_center()
                                                .gap_1()
                                                .text_size(text_micro())
                                                .text_color(c(TEXT_MUTED))
                                                .child(
                                                    icon(IconName::Folder, 11.0)
                                                        .flex_shrink_0()
                                                        .text_color(c(TEXT_MUTED)),
                                                )
                                                .child(div().min_w_0().truncate().child(pname)),
                                        )
                                    }),
                            )
                            .when(file_count > 0, |row| {
                                row.child(
                                    div()
                                        .flex_shrink_0()
                                        .flex()
                                        .items_center()
                                        .gap_0p5()
                                        .text_size(text_micro())
                                        .text_color(c(TEXT_MUTED))
                                        .child(icon(IconName::FileText, 11.0))
                                        .child(file_count.to_string()),
                                )
                            }),
                    )
                    .when(!item.tags.is_empty(), |col| {
                        let visible_tags = item.tags.iter().take(3);
                        let extra_count = item.tags.len().saturating_sub(3);
                        col.child(
                            div()
                                .mt(px(2.0))
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap_1()
                                .children(visible_tags.map(|tag| {
                                    div()
                                        .h(px(18.0))
                                        .max_w(px(124.0))
                                        .px_1p5()
                                        .rounded(px(RADIUS_SM))
                                        .bg(c(BG_INPUT))
                                        .flex()
                                        .items_center()
                                        .text_size(text_micro())
                                        .text_color(c(TEXT_MUTED))
                                        .child(div().min_w_0().truncate().child(format!("#{tag}")))
                                }))
                                .when(extra_count > 0, |row| {
                                    row.child(
                                        div()
                                            .h(px(18.0))
                                            .px_1p5()
                                            .rounded(px(RADIUS_SM))
                                            .bg(c(BG_INPUT))
                                            .flex()
                                            .items_center()
                                            .text_size(text_micro())
                                            .text_color(c(TEXT_MUTED))
                                            .child(format!("+{extra_count}")),
                                    )
                                }),
                        )
                    }),
            )
            .into_any_element()
    }
}

fn todo_dropdown_trigger(id: &'static str, height: f32, active: bool) -> Button {
    Button::new(id)
        .xsmall()
        .ghost()
        .h(px(height))
        .px_2()
        .rounded(px(RADIUS_MD))
        .bg(c(if active { BG_ACTIVE } else { BG_INPUT }))
        .border_1()
        .border_color(c(if active {
            BORDER_STRONG
        } else {
            BORDER_SUBTLE
        }))
        .shadow(control_inset_shadow())
}

fn priority_visual(priority: TodoPriority) -> (u32, &'static str) {
    match priority {
        TodoPriority::High => (ACCENT_RED, "高"),
        TodoPriority::Medium => (ACCENT_AMBER, "中"),
        TodoPriority::Low => (TEXT_MUTED, "低"),
    }
}

fn parse_todo_tags_input(raw: &str) -> Vec<String> {
    raw.split(|c: char| matches!(c, ',' | '，' | ';' | '；') || c.is_whitespace())
        .map(|s| s.trim().trim_start_matches('#').to_owned())
        .filter(|s| !s.is_empty())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::parse_todo_tags_input;

    #[test]
    fn parse_todo_tags_handles_mixed_delimiters_and_hash_prefix() {
        assert_eq!(
            parse_todo_tags_input(" #ui, refactor，#api; backend  #  "),
            vec!["ui", "refactor", "api", "backend"]
        );
        assert!(parse_todo_tags_input("   ,,,  ").is_empty());
    }
}
