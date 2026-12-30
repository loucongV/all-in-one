pub(crate) mod composer;
mod mentions;
mod quote_popover;
mod split_pane;
pub(crate) mod timeline;
mod tools;

pub(crate) use composer::ComposerContext;
pub use mentions::{
    AtMentionSuggestion, ContextBadgeKind, DbMentionTarget, PendingContextRef,
    build_at_mention_suggestions, format_database_for_agent, format_host_for_agent,
    format_todos_for_agent, parse_context_badge,
};
pub use quote_popover::{
    QuoteBubbleBounds, QuoteSessionItem, QuoteSessionLoader, QuoteSessionPopoverSpec,
    build_quote_session_items_for_path, compute_quote_bubble_anchor, floating_quote_bubble_overlay,
    matching_project_id_for_path, render_quote_to_session_popover,
};
pub(crate) use timeline::{InteractiveChoicePrompt, TimelineBlock, TimelineSlot};

use std::rc::Rc;

use aio_workbench::{SessionStatus, SessionViewSnapshot, TimelineItem};
use gpui::{
    Anchor, BoxShadow, Context, FollowMode, InteractiveElement, IntoElement, MouseButton,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, div, list,
    prelude::FluentBuilder as _, px,
};
use gpui_component::Sizable as _;
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::popover::Popover;
use gpui_component::scroll::ScrollableElement as _;

use crate::app_view::{AioApp, DomainTab};
use crate::theme::{
    ACCENT_AMBER, ACCENT_AMBER_BG, ACCENT_BLUE, ACCENT_GREEN, ACCENT_RED, ACCENT_RED_BG,
    BG_CANVAS, BG_CARD, BG_HOVER, BG_PANEL, BORDER_STRONG, BORDER_SUBTLE, IconName, SUBBAR_HEIGHT,
    TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, action_button, c, icon, status_color, tip,
};
use timeline::build_timeline_blocks;
pub use tools::render_diff_block;
use tools::shorten_path;

/// Returns `true` only when the Agent session actually lost connectivity or entered an error state.
/// A manually interrupted turn (`SessionStatus::Interrupted`) keeps the transport alive (`connected == true`)
/// and can accept follow-up messages directly without reconnecting.
pub(crate) const fn session_needs_reconnect(connected: bool, status: SessionStatus) -> bool {
    !connected || matches!(status, SessionStatus::Error)
}

impl AioApp {
    pub fn render_agent_stage(&self, cx: &mut Context<Self>) -> impl IntoElement {
        self.render_agent_stage_inner(false, cx)
    }


    pub(super) fn render_agent_stage_inner(
        &self,
        embedded_in_code: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let snap = self.current_snapshot();
        let banner = self.banner_message.clone();

        div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .h_full()
            .overflow_hidden()
            .when(embedded_in_code, |d| d.bg(c(BG_CANVAS)))
            .flex()
            .flex_col()
            .when_some(banner, |d, msg| {
                d.child(
                    div()
                        .px_4()
                        .py_1p5()
                        .bg(c(ACCENT_RED_BG))
                        .border_b_1()
                        .border_color(c(ACCENT_RED))
                        .flex()
                        .items_center()
                        .justify_between()
                        .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                        .text_color(c(TEXT_PRIMARY))
                        .child(msg)
                        .child(
                            div()
                                .id("dismiss-banner")
                                .cursor_pointer()
                                .text_color(c(TEXT_SECONDARY))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.banner_message = None;
                                    cx.notify();
                                }))
                                .child("×"),
                        ),
                )
            })
            .child(match snap {
                Some(snap) => self
                    .render_active_session(snap, embedded_in_code, cx)
                    .into_any_element(),
                None => self.render_empty_stage(cx).into_any_element(),
            })
    }

    fn render_empty_stage(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let project = self
            .selected_project_id
            .as_deref()
            .and_then(|pid| self.service.get_project(pid));

        let (title, subtitle, proj_id) = match project {
            Some(p) => (p.name, shorten_path(&p.root_path), Some(p.id)),
            None => (
                "All-in-One".to_string(),
                "添加一个项目目录，开始多 Agent 对话与工作区协作".to_string(),
                None,
            ),
        };

        let kbd = |keys: &'static str, label: &'static str| {
            div()
                .flex()
                .items_center()
                .gap_1p5()
                .child(crate::ui::kbd_hint(keys))
                .child(
                    div()
                        .text_size(crate::theme::text_caption())
                        .text_color(c(TEXT_MUTED))
                        .child(label),
                )
        };

        div()
            .flex_1()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .px_6()
            .pb_8()
            .gap_5()
            .child(
                // Minimal borderless header lockup directly on the canvas
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_2p5()
                    .child(
                        div()
                            .w(px(44.0))
                            .h(px(44.0))
                            .rounded_xl()
                            .bg(c(BG_PANEL))
                            .border_1()
                            .border_color(c(BORDER_SUBTLE))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon(IconName::Sparkles, 20.0).text_color(c(TEXT_SECONDARY))),
                    )
                    .child(
                        div()
                            .mt_1()
                            .text_size(crate::theme::text_title()).line_height(crate::theme::lh_title())
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(c(TEXT_PRIMARY))
                            .child(title),
                    )
                    .child(
                        div()
                            .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                            .text_color(c(TEXT_MUTED))
                            .child(subtitle),
                    ),
            )
            .child(
                // Restrained icon action row
                div()
                    .flex()
                    .items_center()
                    .gap_2p5()
                    .when_some(proj_id.clone(), |d, pid| {
                        d.child(
                            action_button("empty-new-session")
                                .primary()
                                .icon(IconName::Plus)
                                .label("新建会话")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.open_new_session_modal_for_current(window, cx);
                                })),
                        )
                        .child(
                            action_button("empty-import-history")
                                .secondary()
                                .icon(IconName::Download)
                                .label("导入历史对话")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.open_import_native_modal(pid.clone(), cx);
                                })),
                        )
                    })
                    .when(proj_id.is_none(), |d| {
                        d.child(
                            action_button("empty-add-project")
                                .primary()
                                .icon(IconName::FolderPlus)
                                .label("添加项目")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.open_add_project_modal(window, cx);
                                })),
                        )
                    }),
            )
            .child(
                // Subtle shortcut hints
                div()
                    .mt_2()
                    .flex()
                    .items_center()
                    .gap_4()
                    .child(kbd("Ctrl K", "快捷检索"))
                    .child(kbd("Ctrl B", "切换侧栏"))
                    .child(kbd("Enter", "发送消息")),
            )
    }

    /// Synchronizes a virtualized timeline list (`Main` or `Bot`) incrementally on
    /// `(session_id, timeline_revision, is_running)` so hover/typing frames stay O(1).
    pub(crate) fn sync_timeline_list_for(
        &self,
        slot: TimelineSlot,
        snap: &SessionViewSnapshot,
        is_running: bool,
    ) -> (Rc<Vec<TimelineBlock>>, Option<String>) {
        let list_state = self.timeline_list_state_for(slot);
        let text_views = self.timeline_text_views_for(slot);
        let mut sync = self.timeline_list_sync_for(slot).borrow_mut();
        let unchanged = sync.session_id == snap.record.id
            && sync.timeline_revision == snap.timeline_revision
            && sync.status == Some(snap.record.status)
            && (!sync.blocks.is_empty() || snap.timeline.is_empty());
        if unchanged {
            return (Rc::clone(&sync.blocks), sync.running_status_text.clone());
        }
        let running_text = derive_running_status_text(snap.record.status, &snap.timeline);
        let new_blocks = Rc::new(build_timeline_blocks(
            &snap.timeline,
            is_running,
            snap.record.agent_kind,
        ));
        let block_fingerprints: Vec<u64> = new_blocks
            .iter()
            .map(|b| fingerprint_timeline_block(b, &snap.timeline))
            .collect();
        let block_count = new_blocks.len();
        if sync.session_id != snap.record.id {
            text_views.borrow_mut().clear();
            list_state.reset_with_uniform_height(block_count, px(TIMELINE_ESTIMATED_BLOCK_HEIGHT));
            list_state.set_follow_mode(FollowMode::Tail);
            list_state.scroll_to_end();
            sync.session_id = snap.record.id.clone();
            sync.block_fingerprints = block_fingerprints;
        } else {
            let diff = diff_timeline_blocks(&sync.block_fingerprints, &block_fingerprints);
            if let Some((range, count)) = diff.splice {
                if count == 0 {
                    let mut tvs = text_views.borrow_mut();
                    tvs.retain(|&ix, _| ix < range.start);
                }
                list_state.splice(range, count);
            }
            if let Some(range) = diff.remeasure {
                list_state.remeasure_items(range);
            }
            if sync.block_fingerprints != block_fingerprints {
                sync.block_fingerprints = block_fingerprints;
            }
        }
        sync.timeline_revision = snap.timeline_revision;
        sync.status = Some(snap.record.status);
        sync.blocks = Rc::clone(&new_blocks);
        sync.running_status_text = running_text.clone();
        (new_blocks, running_text)
    }

    /// Shared conversation body (virtualized timeline + scrollbar + floating scroll-to-bottom +
    /// unified composer area) reused identically by Main Agent stage, Code Split, Wiki AI, and the
    /// persistent right-side Bot drawer.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn render_conversation_body(
        &self,
        slot: TimelineSlot,
        snap: SessionViewSnapshot,
        project_env: Rc<aio_platform::ExecutionEnv>,
        composer_ctx: composer::ComposerContext,
        compact: bool,
        empty_timeline_override: Option<gpui::AnyElement>,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let prefix = slot.id_prefix();
        let is_running = matches!(
            snap.record.status,
            SessionStatus::Running | SessionStatus::Connecting | SessionStatus::WaitingPermission
        );
        let slash_suggestions = self.current_slash_suggestions_for(slot, cx);
        let slash_suggestions_empty = slash_suggestions.is_empty();
        let list_state = self.timeline_list_state_for(slot);
        let is_scrollable = list_state.max_offset_for_scrollbar().y > px(1.0);
        let show_scroll_to_bottom = if !is_scrollable {
            false
        } else {
            match list_state.is_scrolled_to_end() {
                Some(at_end) => !at_end,
                None => !list_state.is_following_tail(),
            }
        };

        let (blocks, running_status_text) = self.sync_timeline_list_for(slot, &snap, is_running);
        let show_empty_override =
            snap.timeline.is_empty() && !is_running && empty_timeline_override.is_some();

        let snap_rc = Rc::new(snap);
        let app_entity = cx.entity();
        let blocks_for_list = Rc::clone(&blocks);
        let snap_for_list = Rc::clone(&snap_rc);
        let env_for_list = Rc::clone(&project_env);

        let timeline_canvas = if let Some(empty_el) =
            empty_timeline_override.filter(|_| show_empty_override)
        {
            empty_el
        } else {
            div()
                .flex_1()
                .min_h_0()
                .relative()
                .child(
                    list(list_state.clone(), move |ix, _window, cx| {
                        let Some(block) = blocks_for_list.get(ix) else {
                            return div().into_any_element();
                        };
                        let total = blocks_for_list.len();
                        let snap_ref = &snap_for_list;
                        let content = app_entity.update(cx, |this, cx| {
                            this.render_timeline_block(
                                timeline::TimelineBlockContext {
                                    slot,
                                    block_ix: ix,
                                    session_id: &snap_ref.record.id,
                                    is_wiki_session: snap_ref.record.project_id
                                        == aio_workbench::WIKI_PROJECT_ID,
                                    timeline_revision: snap_ref.timeline_revision,
                                    cwd: &snap_ref.record.cwd,
                                    env: &env_for_list,
                                },
                                &snap_ref.timeline,
                                block,
                                cx,
                            )
                        });
                        div()
                            .w_full()
                            .min_w_0()
                            .overflow_x_hidden()
                            .when(compact, |d| d.px_3())
                            .when(!compact, |d| d.px_6())
                            .pt(if ix == 0 { px(20.0) } else { px(0.0) })
                            .pb(if ix + 1 == total { px(28.0) } else { px(20.0) })
                            .flex()
                            .justify_center()
                            .child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .max_w(gpui::rems(crate::theme::PROSE_MAX_WIDTH_REMS))
                                    .overflow_x_hidden()
                                    .child(content),
                            )
                            .into_any_element()
                    })
                    .size_full(),
                )
                // Mount scrollbar AFTER list viewport so overlay paints & receives drags on top
                .vertical_scrollbar(list_state)
                .when(show_scroll_to_bottom && slash_suggestions_empty, |d| {
                    d.child(
                        div()
                            .absolute()
                            .bottom(px(12.0))
                            .left_0()
                            .right_0()
                            .when(compact, |d| d.px_3())
                            .when(!compact, |d| d.px_5())
                            .flex()
                            .justify_center()
                            .child(
                                div()
                                    .w_full()
                                    .max_w(gpui::rems(crate::theme::PROSE_MAX_WIDTH_REMS))
                                    .flex()
                                    .justify_end()
                                    .child(
                                        div()
                                            .id(SharedString::from(format!(
                                                "{prefix}-scroll-to-bottom-btn"
                                            )))
                                            .w(px(32.0))
                                            .h(px(32.0))
                                            .rounded_full()
                                            .bg(c(BG_CARD))
                                            .border_1()
                                            .border_color(c(BORDER_STRONG))
                                            .shadow(popover_shadow())
                                            .cursor_pointer()
                                            .hover(|s| {
                                                s.bg(c(BG_HOVER)).border_color(c(TEXT_MUTED))
                                            })
                                            .tooltip(tip("回到底部"))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                cx.stop_propagation();
                                            })
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.scroll_timeline_to_bottom_for(slot, cx);
                                            }))
                                            .child(
                                                icon(IconName::ArrowDown, 14.0)
                                                    .text_color(c(TEXT_PRIMARY)),
                                            ),
                                    ),
                            ),
                    )
                })
                .into_any_element()
        };

        let selection_bar = self.is_timeline_selecting(&snap_rc.record.id).then(|| {
            let sel_sid = snap_rc.record.id.clone();
            let sel_sid_all = snap_rc.record.id.clone();
            let sel_sid_todo = snap_rc.record.id.clone();
            let sel_sid_wiki = snap_rc.record.id.clone();
            let selected_count = self.timeline_selected_indices.len();
            let selected_for_todo = self.timeline_selected_indices.clone();
            let selected_for_wiki = self.timeline_selected_indices.clone();
            let is_wiki_session = snap_rc.record.project_id == aio_workbench::WIKI_PROJECT_ID;
            let has_selection = selected_count > 0;
            let bar_prefix = slot.id_prefix();

            div()
                .w_full()
                .flex_shrink_0()
                .when(compact, |d| d.px_3())
                .when(!compact, |d| d.px_6())
                .py_2()
                .border_t_1()
                .border_color(c(BORDER_SUBTLE))
                .bg(c(BG_PANEL))
                .flex()
                .justify_center()
                .child(
                    div()
                        .w_full()
                        .max_w(gpui::rems(crate::theme::PROSE_MAX_WIDTH_REMS))
                        .flex()
                        .flex_wrap()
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
                                        .px_2()
                                        .py(px(2.0))
                                        .rounded(px(crate::theme::RADIUS_SM))
                                        .bg(c(crate::theme::ACCENT_BLUE_BG))
                                        .text_size(crate::theme::text_caption())
                                        .font_weight(gpui::FontWeight::MEDIUM)
                                        .text_color(c(crate::theme::ACCENT_BLUE_TEXT))
                                        .child(format!("已选 {selected_count} 条消息")),
                                )
                                .child(
                                    crate::ui::ghost_pill_trigger(
                                        SharedString::from(format!("{bar_prefix}-sel-all")),
                                        false,
                                    )
                                    .h(px(26.0))
                                    .px_2()
                                    .text_size(crate::theme::text_caption())
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.select_all_timeline_messages(&sel_sid_all, cx);
                                    }))
                                    .child("全选"),
                                )
                                .when(has_selection, |row| {
                                    row.child(
                                        crate::ui::ghost_pill_trigger(
                                            SharedString::from(format!("{bar_prefix}-sel-clear")),
                                            false,
                                        )
                                        .h(px(26.0))
                                        .px_2()
                                        .text_size(crate::theme::text_caption())
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.clear_timeline_selection_items(cx);
                                        }))
                                        .child("清空"),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .child(
                                    div()
                                        .id(SharedString::from(format!("{bar_prefix}-sel-to-todo")))
                                        .h(px(28.0))
                                        .px_2p5()
                                        .rounded(px(crate::theme::RADIUS_MD))
                                        .bg(c(if has_selection {
                                            crate::theme::ACCENT_BLUE_BG
                                        } else {
                                            crate::theme::BG_INPUT
                                        }))
                                        .border_1()
                                        .border_color(c(if has_selection {
                                            crate::theme::ACCENT_BLUE_BORDER
                                        } else {
                                            BORDER_SUBTLE
                                        }))
                                        .when(has_selection, |b| {
                                            b.cursor_pointer().hover(|s| {
                                                s.border_color(c(crate::theme::ACCENT_BLUE))
                                            })
                                        })
                                        .flex()
                                        .items_center()
                                        .gap_1p5()
                                        .text_size(crate::theme::text_caption())
                                        .font_weight(gpui::FontWeight::MEDIUM)
                                        .text_color(c(if has_selection {
                                            crate::theme::ACCENT_BLUE_TEXT
                                        } else {
                                            TEXT_MUTED
                                        }))
                                        .tooltip(tip("让当前智能体综合所选对话重写整理并写入需求池"))
                                        .when(has_selection, |b| {
                                            b.on_click(cx.listener(move |this, _, _, cx| {
                                                this.convert_selected_messages_to_todo_for(
                                                    slot,
                                                    &sel_sid_todo,
                                                    &selected_for_todo,
                                                    cx,
                                                );
                                            }))
                                        })
                                        .child(
                                            icon(IconName::Inbox, 13.0).text_color(c(
                                                if has_selection {
                                                    crate::theme::ACCENT_BLUE
                                                } else {
                                                    TEXT_MUTED
                                                },
                                            )),
                                        )
                                        .child("综合转需求"),
                                )
                                .when(!is_wiki_session, |row| {
                                    row.child(
                                        div()
                                            .id(SharedString::from(format!(
                                                "{bar_prefix}-sel-to-wiki"
                                            )))
                                            .h(px(28.0))
                                            .px_2p5()
                                            .rounded(px(crate::theme::RADIUS_MD))
                                            .bg(c(if has_selection {
                                                crate::theme::ACCENT_BLUE_BG
                                            } else {
                                                crate::theme::BG_INPUT
                                            }))
                                            .border_1()
                                            .border_color(c(if has_selection {
                                                crate::theme::ACCENT_BLUE_BORDER
                                            } else {
                                                BORDER_SUBTLE
                                            }))
                                            .when(has_selection, |b| {
                                                b.cursor_pointer().hover(|s| {
                                                    s.border_color(c(crate::theme::ACCENT_BLUE))
                                                })
                                            })
                                            .flex()
                                            .items_center()
                                            .gap_1p5()
                                            .text_size(crate::theme::text_caption())
                                            .font_weight(gpui::FontWeight::MEDIUM)
                                            .text_color(c(if has_selection {
                                                crate::theme::ACCENT_BLUE_TEXT
                                            } else {
                                                TEXT_MUTED
                                            }))
                                            .tooltip(tip(
                                                "让当前智能体综合所选对话重写整理并自动聚类到知识库",
                                            ))
                                            .when(has_selection, |b| {
                                                b.on_click(cx.listener(move |this, _, _, cx| {
                                                    this.convert_selected_messages_to_wiki_for(
                                                        slot,
                                                        &sel_sid_wiki,
                                                        &selected_for_wiki,
                                                        cx,
                                                    );
                                                }))
                                            })
                                            .child(
                                                icon(IconName::BookOpen, 13.0).text_color(c(
                                                    if has_selection {
                                                        crate::theme::ACCENT_BLUE
                                                    } else {
                                                        TEXT_MUTED
                                                    },
                                                )),
                                            )
                                            .child("综合转知识库"),
                                    )
                                })
                                .child(
                                    crate::ui::ghost_pill_trigger(
                                        SharedString::from(format!("{bar_prefix}-sel-cancel")),
                                        false,
                                    )
                                    .h(px(28.0))
                                    .px_2p5()
                                    .text_size(crate::theme::text_caption())
                                    .tooltip(tip("退出多选模式 (Esc)"))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let _ = &sel_sid;
                                        this.exit_timeline_selection(cx);
                                    }))
                                    .child("取消"),
                                ),
                        ),
                )
        });

        div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(timeline_canvas)
            .when_some(selection_bar, |d, bar| d.child(bar))
            .child(self.render_composer_area(
                slot,
                &snap_rc,
                is_running,
                running_status_text,
                slash_suggestions,
                composer_ctx,
                compact,
                cx,
            ))
            .into_any_element()
    }

    fn render_active_session(
        &self,
        snap: SessionViewSnapshot,
        embedded_in_code: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let enabled = self.service.is_agent_enabled(snap.record.agent_kind);
        let needs_reconnect = session_needs_reconnect(snap.connected, snap.record.status);
        let sid_reconnect = snap.record.id.clone();

        let project_env = Rc::new(self.current_project_env());
        let env_tag = snap
            .record
            .worktree_branch
            .clone()
            .unwrap_or_else(|| project_env.label());
        let is_wt = snap.record.worktree_branch.is_some();
        let multi_wt_status = (!embedded_in_code && is_wt)
            .then(|| {
                self.multi_wt_status_cache
                    .as_ref()
                    .filter(|(cached_sid, _)| cached_sid == &snap.record.id)
                    .and_then(|(_, status)| status.clone())
            })
            .flatten();
        let wt_sid = snap.record.id.clone();
        let wt_busy_repo = self.worktree_busy_repo.clone();
        let wt_fetch_on = self.worktree_fetch_remote;
        let weak_wt = cx.entity().downgrade();

        let short_cwd = shorten_path(&snap.record.cwd);
        let full_cwd = snap.record.cwd.clone();
        let sid_open_code = snap.record.id.clone();
        let sid_open_diff = snap.record.id.clone();
        let changed_count = self.changed_files.len();
        let wt_branch_label = snap.record.worktree_branch.clone();
        let cwd_copied = self.copied_key.as_deref() == Some("subbar-cwd");
        let subbar_status = snap.record.status;
        let show_subbar_status_dot = subbar_status != SessionStatus::Idle;
        let subbar_title = snap.record.title.clone();
        let subbar_sid = snap.record.id.clone();
        let parent_iter_sid = snap.record.parent_iteration_session_id.clone();
        let active_iter = self.service.get_iteration(&subbar_sid);
        let is_internal_session = aio_workbench::is_internal_project_id(&snap.record.project_id);
        let subbar_fast_mode = snap.config.fast_mode == Some(true);
        let composer_ctx = if self.domain == DomainTab::Vault {
            composer::ComposerContext::Wiki {
                mode: self.wiki_composer_mode,
                raw_count: self.vault.read(cx).raw_doc_count(),
            }
        } else {
            composer::ComposerContext::Standard
        };

        div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .h_full()
            .overflow_hidden()
            .flex()
            .flex_col()
            .when(!embedded_in_code, |outer| {
                outer.child(
                    // Clean borderless-chrome session header seamlessly integrated into the white island
                    // (transparent background so it never paints square corners over island_surface's radius)
                    div()
                        .h(px(SUBBAR_HEIGHT))
                        .w_full()
                        .px_4()
                        .border_b_1()
                        .border_color(c(BORDER_SUBTLE))
                        .overflow_hidden()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .flex()
                                .items_center()
                                .gap_2()
                                .when(show_subbar_status_dot, |d| {
                                    d.child(
                                        div()
                                            .flex_shrink_0()
                                            .w(px(6.0))
                                            .h(px(6.0))
                                            .rounded_full()
                                            .bg(status_color(subbar_status)),
                                    )
                                })
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .max_w(px(240.0))
                                        .truncate()
                                        .text_size(crate::theme::text_ui())
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                        .text_color(c(TEXT_PRIMARY))
                                        .child(subbar_title),
                                )
                                .when(self.side_parents.contains_key(&subbar_sid), |d| {
                                    let child = subbar_sid.clone();
                                    d.child(
                                        crate::ui::ghost_pill_trigger("return-to-main", false)
                                            .h(px(24.0))
                                            .px_2()
                                            .text_size(crate::theme::text_caption())
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.return_to_parent(&child, cx)
                                            }))
                                            .child(icon(IconName::ArrowLeft, 12.0))
                                            .child("返回原会话"),
                                    )
                                })
                                .when_some(parent_iter_sid.clone(), |d, parent_id| {
                                    d.child(
                                        crate::ui::ghost_pill_trigger("return-to-iter-parent", false)
                                            .h(px(24.0))
                                            .px_2()
                                            .text_size(crate::theme::text_caption())
                                            .tooltip(tip("返回主迭代 Orchestrator 会话"))
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.select_session(parent_id.clone(), cx);
                                                this.flush_pending_main_composer_text(window, cx);
                                            }))
                                            .child(icon(IconName::ArrowLeft, 12.0))
                                            .child("返回主迭代"),
                                    )
                                })
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .w(px(1.0))
                                        .h(px(14.0))
                                        .mx_0p5()
                                        .bg(c(BORDER_SUBTLE)),
                                )
                                .when(subbar_fast_mode, |d| {
                                    d.child(
                                        div()
                                            .flex_shrink_0()
                                            .h(px(22.0))
                                            .px_1p5()
                                            .rounded(px(crate::theme::RADIUS_SM))
                                            .bg(c(ACCENT_AMBER_BG))
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .text_size(crate::theme::text_caption())
                                            .text_color(c(ACCENT_AMBER))
                                            .child(
                                                icon(IconName::Zap, 12.0)
                                                    .text_color(c(ACCENT_AMBER)),
                                            )
                                            .child("快速"),
                                    )
                                })
                                .child(if let Some(wt_status) = multi_wt_status {
                                    let isolated_count = wt_status.isolated_repos.len();
                                    Popover::new("subbar-worktree-repos-popover")
                                        .anchor(Anchor::TopLeft)
                                        .appearance(false)
                                        .trigger(
                                            Button::new("subbar-worktree-repos-trigger")
                                                .ghost()
                                                .xsmall()
                                                .compact()
                                                .h(px(24.0))
                                                .px_2()
                                                .rounded(px(crate::theme::RADIUS_SM))
                                                .bg(c(BG_PANEL))
                                                .border_1()
                                                .border_color(c(BORDER_SUBTLE))
                                                .tooltip("Worktree 隔离分支 · 管理多仓库隔离范围")
                                                .child(
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .gap_1p5()
                                                        .text_size(crate::theme::text_caption())
                                                        .text_color(c(TEXT_SECONDARY))
                                                        .child(
                                                            icon(IconName::GitBranch, 12.0)
                                                                .flex_shrink_0()
                                                                .text_color(c(TEXT_MUTED)),
                                                        )
                                                        .child(
                                                            div()
                                                                .max_w(px(180.0))
                                                                .truncate()
                                                                .font_family("JetBrains Mono")
                                                                .text_color(c(TEXT_PRIMARY))
                                                                .child(env_tag.clone()),
                                                        )
                                                        .child(
                                                            div()
                                                                .text_color(c(TEXT_MUTED))
                                                                .child(format!(
                                                                    "· {isolated_count} 仓库"
                                                                )),
                                                        )
                                                        .child(
                                                            icon(IconName::ChevronDown, 12.0)
                                                                .text_color(c(TEXT_MUTED)),
                                                        ),
                                                ),
                                        )
                                        .content(move |_, _, cx| {
                                            let pop = cx.entity();
                                            let st = wt_status.clone();
                                            let sid = wt_sid.clone();
                                            let busy = wt_busy_repo.clone();
                                            let weak = weak_wt.clone();
                                            let can_demote = st.isolated_repos.len() > 1;
                                            let weak_fetch = weak.clone();
                                            crate::ui::menu_panel()
                                                .w(px(336.0))
                                                .p_3()
                                                .gap_2p5()
                                                .child(
                                                    div()
                                                        .flex()
                                                        .flex_col()
                                                        .gap_0p5()
                                                        .child(
                                                            div()
                                                                .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                                                                .font_weight(
                                                                    gpui::FontWeight::SEMIBOLD,
                                                                )
                                                                .text_color(c(TEXT_PRIMARY))
                                                                .child("多仓库 Worktree 管理"),
                                                        )
                                                        .child(
                                                            div()
                                                                .text_size(crate::theme::text_caption())
                                                                .text_color(c(TEXT_MUTED))
                                                                .child(match &st.base_ref {
                                                                    Some(b) => format!(
                                                                        "分支 {} · 基准 {}",
                                                                        st.branch, b
                                                                    ),
                                                                    None => format!(
                                                                        "分支 {} · 动态调整子仓库隔离",
                                                                        st.branch
                                                                    ),
                                                                }),
                                                        ),
                                                )
                                                .child(
                                                    div()
                                                        .flex()
                                                        .flex_col()
                                                        .gap_1()
                                                        .child(
                                                            div()
                                                                .text_size(crate::theme::text_caption())
                                                                .font_weight(
                                                                    gpui::FontWeight::MEDIUM,
                                                                )
                                                                .text_color(c(TEXT_SECONDARY))
                                                                .child(format!(
                                                                    "已隔离的子仓库 ({})",
                                                                    st.isolated_repos.len()
                                                                )),
                                                        )
                                                        .children(
                                                            st.isolated_repos.iter().map(|repo| {
                                                                let r = repo.clone();
                                                                let sid_d = sid.clone();
                                                                let weak_d = weak.clone();
                                                                let pop_d = pop.clone();
                                                                let is_busy = busy.as_deref()
                                                                    == Some(repo.as_str());
                                                                div()
                                                                    .px_2p5()
                                                                    .py_1p5()
                                                                    .rounded_lg()
                                                                    .bg(c(BG_PANEL))
                                                                    .flex()
                                                                    .items_center()
                                                                    .justify_between()
                                                                    .gap_2()
                                                                    .child(
                                                                        div()
                                                                            .min_w_0()
                                                                            .flex()
                                                                            .items_center()
                                                                            .gap_2()
                                                                            .child(
                                                                                div()
                                                                                    .size(px(6.0))
                                                                                    .rounded_full()
                                                                                    .bg(c(ACCENT_GREEN)),
                                                                            )
                                                                            .child(
                                                                                div()
                                                                                    .truncate()
                                                                                    .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                                                                                    .text_color(c(
                                                                                        TEXT_PRIMARY,
                                                                                    ))
                                                                                    .child(r.clone()),
                                                                            ),
                                                                    )
                                                                    .when(can_demote, |row| {
                                                                        row.child(
                                                                            div()
                                                                                .id(SharedString::from(
                                                                                    format!(
                                                                                        "wt-demote-{r}"
                                                                                    ),
                                                                                ))
                                                                                .px_2()
                                                                                .py(px(2.0))
                                                                                .rounded_md()
                                                                                .cursor_pointer()
                                                                                .hover(|s| {
                                                                                    s.bg(c(BG_HOVER))
                                                                                })
                                                                                .text_size(
                                                                                    crate::theme::text_caption(),
                                                                                )
                                                                                .text_color(c(
                                                                                    TEXT_MUTED,
                                                                                ))
                                                                                .on_click(
                                                                                    move |_,
                                                                                          window,
                                                                                          cx| {
                                                                                        pop_d.update(
                                                                                            cx,
                                                                                            |p, cx| {
                                                                                                p.dismiss(
                                                                                                    window,
                                                                                                    cx,
                                                                                                );
                                                                                            },
                                                                                        );
                                                                                        let _ = weak_d.update(
                                                                                            cx,
                                                                                            |app, cx| {
                                                                                                app.demote_worktree_repo(
                                                                                                    sid_d.clone(),
                                                                                                    r.clone(),
                                                                                                    cx,
                                                                                                );
                                                                                            },
                                                                                        );
                                                                                    },
                                                                                )
                                                                                .child(if is_busy {
                                                                                    "处理中…"
                                                                                } else {
                                                                                    "移回软链"
                                                                                }),
                                                                        )
                                                                    })
                                                            }),
                                                        ),
                                                )
                                                .when(!st.available_repos.is_empty(), |col| {
                                                    col.child(
                                                        div()
                                                            .h(px(1.0))
                                                            .w_full()
                                                            .bg(c(BORDER_SUBTLE)),
                                                    )
                                                    .child(
                                                        div()
                                                            .flex()
                                                            .items_center()
                                                            .justify_between()
                                                            .child(
                                                                div()
                                                                    .text_size(
                                                                        crate::theme::text_caption(),
                                                                    )
                                                                    .font_weight(
                                                                        gpui::FontWeight::MEDIUM,
                                                                    )
                                                                    .text_color(c(TEXT_SECONDARY))
                                                                    .child(format!(
                                                                        "可额外纳入的子仓库 ({})",
                                                                        st.available_repos.len()
                                                                    )),
                                                            )
                                                            .child(
                                                                div()
                                                                    .id("wt-pop-fetch-toggle")
                                                                    .cursor_pointer()
                                                                    .text_size(
                                                                        crate::theme::text_caption(),
                                                                    )
                                                                    .text_color(if wt_fetch_on {
                                                                        c(ACCENT_BLUE)
                                                                    } else {
                                                                        c(TEXT_MUTED)
                                                                    })
                                                                    .on_click(
                                                                        move |_, _, cx| {
                                                                            let _ = weak_fetch
                                                                                .update(
                                                                                    cx,
                                                                                    |app, cx| {
                                                                                        app.worktree_fetch_remote = !app.worktree_fetch_remote;
                                                                                        cx.notify();
                                                                                    },
                                                                                );
                                                                        },
                                                                    )
                                                                    .child(if wt_fetch_on {
                                                                        "✓ 纳入前 fetch"
                                                                    } else {
                                                                        "纳入前 fetch"
                                                                    }),
                                                            ),
                                                    )
                                                    .child(
                                                        div()
                                                            .id("wt-available-repos-scroll")
                                                            .max_h(px(180.0))
                                                            .overflow_y_scroll()
                                                            .flex()
                                                            .flex_col()
                                                            .gap_1()
                                                            .children(
                                                                st.available_repos.iter().map(
                                                                    |repo| {
                                                                        let r = repo.clone();
                                                                        let sid_p = sid.clone();
                                                                        let weak_p = weak.clone();
                                                                        let pop_p = pop.clone();
                                                                        let is_busy = busy.as_deref()
                                                                            == Some(repo.as_str());
                                                                        div()
                                                                            .px_2p5()
                                                                            .py_1p5()
                                                                            .rounded_lg()
                                                                            .bg(c(BG_PANEL))
                                                                            .flex()
                                                                            .items_center()
                                                                            .justify_between()
                                                                            .gap_2()
                                                                            .child(
                                                                                div()
                                                                                    .min_w_0()
                                                                                    .flex()
                                                                                    .items_center()
                                                                                    .gap_2()
                                                                                    .child(
                                                                                        icon(
                                                                                            IconName::Link2,
                                                                                            11.5,
                                                                                        )
                                                                                        .text_color(
                                                                                            c(TEXT_MUTED),
                                                                                        ),
                                                                                    )
                                                                                    .child(
                                                                                        div()
                                                                                            .truncate()
                                                                                            .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                                                                                            .text_color(c(
                                                                                                TEXT_SECONDARY,
                                                                                            ))
                                                                                            .child(r.clone()),
                                                                                    ),
                                                                            )
                                                                            .child(
                                                                                div()
                                                                                    .id(SharedString::from(
                                                                                        format!(
                                                                                            "wt-promote-{r}"
                                                                                        ),
                                                                                    ))
                                                                                    .px_2()
                                                                                    .py(px(2.0))
                                                                                    .rounded_md()
                                                                                    .cursor_pointer()
                                                                                    .bg(c(crate::theme::ACCENT_BLUE_BG))
                                                                                    .hover(|s| {
                                                                                        s.bg(c(BG_HOVER))
                                                                                    })
                                                                                    .text_size(
                                                                                        crate::theme::text_caption(),
                                                                                    )
                                                                                    .font_weight(
                                                                                        gpui::FontWeight::MEDIUM,
                                                                                    )
                                                                                    .text_color(c(
                                                                                        crate::theme::ACCENT_BLUE_TEXT,
                                                                                    ))
                                                                                    .on_click(
                                                                                        move |_,
                                                                                              window,
                                                                                              cx| {
                                                                                            pop_p.update(
                                                                                                cx,
                                                                                                |p, cx| {
                                                                                                    p.dismiss(
                                                                                                        window,
                                                                                                        cx,
                                                                                                    );
                                                                                                },
                                                                                            );
                                                                                            let _ = weak_p.update(
                                                                                                cx,
                                                                                                |app, cx| {
                                                                                                    app.promote_worktree_repo(
                                                                                                        sid_p.clone(),
                                                                                                        r.clone(),
                                                                                                        cx,
                                                                                                    );
                                                                                                },
                                                                                            );
                                                                                        },
                                                                                    )
                                                                                    .child(if is_busy {
                                                                                        "纳入中…"
                                                                                    } else {
                                                                                        "+ 纳入隔离"
                                                                                    }),
                                                                            )
                                                                    },
                                                                ),
                                                            ),
                                                    )
                                                })
                                        })
                                        .into_any_element()
                                } else {
                                    crate::ui::subtle_chip()
                                        .when(is_wt, |d| {
                                            d.child(
                                                icon(IconName::GitBranch, 12.0)
                                                    .flex_shrink_0()
                                                    .text_color(c(TEXT_MUTED)),
                                            )
                                        })
                                        .child(
                                            div()
                                                .max_w(px(180.0))
                                                .truncate()
                                                .when(is_wt, |d| {
                                                    d.font_family("JetBrains Mono")
                                                        .text_color(c(TEXT_PRIMARY))
                                                })
                                                .child(env_tag),
                                        )
                                        .into_any_element()
                                })
                                .child(
                                    crate::ui::ghost_pill_trigger("subbar-cwd-copy", false)
                                        .min_w_0()
                                        .max_w(px(280.0))
                                        .h(px(24.0))
                                        .px_2()
                                        .tooltip({
                                            let cwd_tip = format!("{full_cwd}\n点击复制完整路径");
                                            move |window, cx| {
                                                gpui_component::tooltip::Tooltip::new(
                                                    cwd_tip.clone(),
                                                )
                                                .build(window, cx)
                                            }
                                        })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.copy_text_with_feedback(
                                                "subbar-cwd",
                                                full_cwd.clone(),
                                                Some("已复制工作目录路径"),
                                                cx,
                                            );
                                        }))
                                        .child(
                                            div()
                                                .min_w_0()
                                                .truncate()
                                                .font_family("JetBrains Mono")
                                                .text_size(crate::theme::text_caption())
                                                .text_color(c(TEXT_MUTED))
                                                .child(short_cwd),
                                        )
                                        .child(
                                            icon(
                                                if cwd_copied {
                                                    IconName::Check
                                                } else {
                                                    IconName::Copy
                                                },
                                                12.0,
                                            )
                                            .flex_shrink_0()
                                            .text_color(if cwd_copied {
                                                c(ACCENT_GREEN)
                                            } else {
                                                c(TEXT_MUTED)
                                            }),
                                        ),
                                ),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .child(
                                    crate::ui::toolbar_group()
                                        .when(
                                            parent_iter_sid.is_none() && !is_internal_session,
                                            |grp| {
                                                let iter_el = if let Some(iter) = active_iter.clone() {
                                                    let waiting = iter.status
                                                        == aio_workbench::IterationStatus::WaitingGate;
                                                    let done = iter.status
                                                        == aio_workbench::IterationStatus::Completed;
                                                    let active_step = (iter.active_stage_index + 1)
                                                        .min(iter.stages.len().max(1));
                                                    let total_steps = iter.stages.len();
                                                    let label = if waiting {
                                                        "待确认".to_owned()
                                                    } else if done {
                                                        "迭代完成".to_owned()
                                                    } else {
                                                        format!("迭代 {active_step}/{total_steps}")
                                                    };
                                                    let is_open = self.inspector_open
                                                        && self.inspector_tab
                                                            == crate::app_view::InspectorTab::Iteration;
                                                    crate::ui::toolbar_group_item(
                                                        "subbar-iteration-open",
                                                        is_open,
                                                    )
                                                    .px_2()
                                                    .gap_1p5()
                                                    .tooltip(tip("打开右侧迭代编排看板"))
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        if this.inspector_open
                                                            && this.inspector_tab
                                                                == crate::app_view::InspectorTab::Iteration
                                                        {
                                                            this.inspector_open = false;
                                                            cx.notify();
                                                        } else {
                                                            this.open_inspector_tab(
                                                                crate::app_view::InspectorTab::Iteration,
                                                                cx,
                                                            );
                                                        }
                                                    }))
                                                    .child(
                                                        icon(IconName::ListTree, 13.5)
                                                            .flex_shrink_0()
                                                            .text_color(c(if waiting {
                                                                ACCENT_AMBER
                                                            } else if done {
                                                                ACCENT_GREEN
                                                            } else {
                                                                ACCENT_BLUE
                                                            })),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_size(crate::theme::text_caption())
                                                            .font_weight(if waiting {
                                                                gpui::FontWeight::MEDIUM
                                                            } else {
                                                                gpui::FontWeight::NORMAL
                                                            })
                                                            .text_color(c(if waiting {
                                                                ACCENT_AMBER
                                                            } else {
                                                                TEXT_PRIMARY
                                                            }))
                                                            .child(label),
                                                    )
                                                    .into_any_element()
                                                } else {
                                                    let sid_iter = subbar_sid.clone();
                                                    let workflows_for_pop: Vec<(String, String, String)> = self
                                                        .service
                                                        .list_workflows_for_project(Some(
                                                            &snap.record.project_id,
                                                        ))
                                                        .into_iter()
                                                        .map(|w| {
                                                            (
                                                                w.meta.id,
                                                                w.meta.name,
                                                                w.meta.description,
                                                            )
                                                        })
                                                        .collect();
                                                    let weak_iter = cx.entity().downgrade();
                                                    Popover::new("subbar-iteration-enable-pop")
                                                        .anchor(Anchor::TopRight)
                                                        .appearance(false)
                                                        .trigger(
                                                            Button::new("subbar-iteration-enable-btn")
                                                                .ghost()
                                                                .xsmall()
                                                                .compact()
                                                                .h(px(26.0))
                                                                .px_2()
                                                                .tooltip("将当前会话升级为多阶段角色流程编排")
                                                                .child(
                                                                    div()
                                                                        .flex()
                                                                        .items_center()
                                                                        .gap_1()
                                                                        .text_size(
                                                                            crate::theme::text_caption(),
                                                                        )
                                                                        .text_color(c(
                                                                            TEXT_SECONDARY,
                                                                        ))
                                                                        .child(
                                                                            icon(
                                                                                IconName::ListTree,
                                                                                13.0,
                                                                            )
                                                                            .text_color(c(
                                                                                TEXT_SECONDARY,
                                                                            )),
                                                                        )
                                                                        .child("流程"),
                                                                ),
                                                        )
                                                        .content(move |_, _, cx| {
                                                            let pop = cx.entity();
                                                            let mut panel = crate::ui::menu_panel()
                                                                .w(px(296.0))
                                                                .p_2()
                                                                .gap_1()
                                                                .child(
                                                                    crate::ui::menu_section_header(
                                                                        "选择并开启协作流程",
                                                                        None,
                                                                    ),
                                                                );
                                                            for (tid, tname, tdesc) in &workflows_for_pop {
                                                                let tid_c = tid.clone();
                                                                let sid_c = sid_iter.clone();
                                                                let weak_c = weak_iter.clone();
                                                                let pop_c = pop.clone();
                                                                panel = panel.child(
                                                                    div()
                                                                        .id(SharedString::from(
                                                                            format!(
                                                                                "iter-tpl-pick-{tid}"
                                                                            ),
                                                                        ))
                                                                        .px_2p5()
                                                                        .py_2()
                                                                        .rounded_md()
                                                                        .cursor_pointer()
                                                                        .hover(|s| {
                                                                            s.bg(c(BG_HOVER))
                                                                        })
                                                                        .flex()
                                                                        .flex_col()
                                                                        .gap_0p5()
                                                                        .on_click(
                                                                            move |_, window, cx| {
                                                                                pop_c.update(
                                                                                    cx,
                                                                                    |p, cx| {
                                                                                        p.dismiss(
                                                                                            window,
                                                                                            cx,
                                                                                        );
                                                                                    },
                                                                                );
                                                                                let _ = weak_c
                                                                                    .update(
                                                                                        cx,
                                                                                        |app, cx| {
                                                                                            app.enable_iteration_for_session(
                                                                                                sid_c.clone(),
                                                                                                &tid_c,
                                                                                                cx,
                                                                                            );
                                                                                        },
                                                                                    );
                                                                            },
                                                                        )
                                                                        .child(
                                                                            div()
                                                                                .text_size(crate::theme::text_caption())
                                                                                .font_weight(gpui::FontWeight::MEDIUM)
                                                                                .text_color(c(TEXT_PRIMARY))
                                                                                .child(tname.clone()),
                                                                        )
                                                                        .when(!tdesc.is_empty(), |col| {
                                                                            col.child(
                                                                                div()
                                                                                    .text_size(crate::theme::text_micro())
                                                                                    .text_color(c(TEXT_MUTED))
                                                                                    .child(tdesc.clone()),
                                                                            )
                                                                        }),
                                                                );
                                                            }
                                                            panel
                                                        })
                                                        .into_any_element()
                                                };
                                                grp.child(iter_el)
                                                    .child(crate::ui::toolbar_group_divider())
                                            },
                                        )
                                        .child(self.terminal_toggle(cx))
                                        .child(crate::ui::toolbar_group_divider())
                                        .child({
                                            let diff_tip = if changed_count > 0 {
                                                format!(
                                                    "查看工作区变更 Diff（{changed_count} 个文件）"
                                                )
                                            } else {
                                                "查看工作区变更 Diff".to_owned()
                                            };
                                            crate::ui::toolbar_group_item("subbar-open-diff", false)
                                                .when(changed_count == 0, |d| d.w(px(26.0)))
                                                .when(changed_count > 0, |d| d.px_2().gap_1p5())
                                                .tooltip(move |window, cx| {
                                                    gpui_component::tooltip::Tooltip::new(
                                                        diff_tip.clone(),
                                                    )
                                                    .build(window, cx)
                                                })
                                                .on_click(cx.listener(move |this, _, window, cx| {
                                                    this.open_session_changes_in_code(
                                                        &sid_open_diff,
                                                        window,
                                                        cx,
                                                    );
                                                }))
                                                .child(
                                                    icon(IconName::GitCompareArrows, 14.0)
                                                        .flex_shrink_0()
                                                        .text_color(c(if changed_count > 0 {
                                                            TEXT_PRIMARY
                                                        } else {
                                                            TEXT_SECONDARY
                                                        })),
                                                )
                                                .when(changed_count > 0, |p| {
                                                    p.child(
                                                        div()
                                                            .font_family("JetBrains Mono")
                                                            .text_size(crate::theme::text_caption())
                                                            .text_color(c(TEXT_SECONDARY))
                                                            .child(changed_count.to_string()),
                                                    )
                                                })
                                        })
                                        .child(crate::ui::toolbar_group_divider())
                                        .child(
                                            crate::ui::toolbar_group_item(
                                                "subbar-open-in-code",
                                                false,
                                            )
                                            .w(px(26.0))
                                            .tooltip({
                                                let open_tip = if let Some(br) = wt_branch_label {
                                                    format!("在工作区中打开当前 Worktree（{br}）")
                                                } else {
                                                    "在工作区中打开当前目录".to_owned()
                                                };
                                                move |window, cx| {
                                                    gpui_component::tooltip::Tooltip::new(
                                                        open_tip.clone(),
                                                    )
                                                    .build(window, cx)
                                                }
                                            })
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.open_session_in_code(
                                                    &sid_open_code,
                                                    None,
                                                    window,
                                                    cx,
                                                );
                                            }))
                                            .child(
                                                icon(IconName::FolderCode, 14.0)
                                                    .flex_shrink_0()
                                                    .text_color(c(TEXT_SECONDARY)),
                                            ),
                                        ),
                                )
                                .when(needs_reconnect, |d| {
                                    d.child(
                                        crate::ui::reconnect_tag("reconnect-session-btn", enabled)
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                if enabled {
                                                    this.connect_session(sid_reconnect.clone(), cx);
                                                } else {
                                                    this.open_settings(window, cx);
                                                }
                                            })),
                                    )
                                }),
                        ),
                )
            })
            .child(self.render_conversation_body(
                TimelineSlot::Main,
                snap,
                project_env,
                composer_ctx,
                embedded_in_code,
                None,
                cx,
            ))
    }
}

pub(super) fn popover_shadow() -> Vec<BoxShadow> {
    crate::ui::popover_shadow()
}

/// Collapses newlines and consecutive whitespace into single spaces so fixed-height
/// single-line rows (tool headers, running pills, thought summaries) never overflow vertically.
pub(super) fn single_line_preview(raw: &str, max_chars: usize) -> String {
    let mut out = String::new();
    let mut prev_space = false;
    let mut count = 0usize;
    for ch in raw.trim().chars() {
        if ch.is_whitespace() {
            if !prev_space && !out.is_empty() {
                if count >= max_chars {
                    out.push('…');
                    break;
                }
                out.push(' ');
                count += 1;
                prev_space = true;
            }
        } else {
            if count >= max_chars {
                out.push('…');
                break;
            }
            out.push(ch);
            count += 1;
            prev_space = false;
        }
    }
    out
}

/// Escapes plain text into minimal HTML preserving line breaks so `TextView::html`
/// renders verbatim conversation text with native drag-selection support.
pub(super) fn plain_text_to_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 16);
    out.push_str("<p>");
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\r' => {}
            '\n' => out.push_str("<br/>"),
            other => out.push(other),
        }
    }
    out.push_str("</p>");
    out
}


#[cfg(test)]
mod tests {
    use super::timeline::{collapsible_activity_prefix_len, summarize_activity_group};
    use super::{plain_text_to_html, single_line_preview};
    use aio_agent::ToolCallState;
    use aio_workbench::TimelineItem;

    fn sample_tool(name: &str, status: &str) -> TimelineItem {
        TimelineItem::ToolCall(ToolCallState {
            tool_call_id: format!("id-{name}-{status}"),
            name: name.into(),
            title: None,
            kind: None,
            status: status.into(),
            locations: Vec::new(),
            raw_input: None,
            raw_output: None,
            diff_preview: None,
        })
    }

    #[test]
    fn collapses_alternating_thought_and_tool_steps_while_keeping_running_tail_visible() {
        let items = vec![
            TimelineItem::Thought {
                id: "t1".into(),
                text: "inspect pod".into(),
            },
            sample_tool("run_command", "completed"),
            TimelineItem::Thought {
                id: "t2".into(),
                text: "read output".into(),
            },
            sample_tool("read_file", "completed"),
            sample_tool("run_command", "in_progress"),
        ];
        assert_eq!(collapsible_activity_prefix_len(&items), 4);
        let (heading, summary, has_failure) = summarize_activity_group(&items[..4]);
        assert_eq!(heading, "执行过程 · 2 步");
        assert_eq!(summary, "思考 2 · 读取 1 · 命令 1");
        assert!(!has_failure);

        let all_done = &items[..4];
        assert_eq!(collapsible_activity_prefix_len(all_done), 4);
    }

    #[test]
    fn flattens_multiline_tool_commands_without_vertical_overflow() {
        let cmd = "KUBECONFIG=/home/user/.kube/cfg bash -c '\nPOD=demo-pod\n  echo \"=== Pod status ===\"'";
        let flat = single_line_preview(cmd, 160);
        assert!(!flat.contains('\n'));
        assert!(!flat.contains('\r'));
        assert_eq!(
            flat,
            "KUBECONFIG=/home/user/.kube/cfg bash -c ' POD=demo-pod echo \"=== Pod status ===\"'"
        );

        let short = single_line_preview("第一行内容\n第二行内容", 6);
        assert_eq!(short, "第一行内容 …");
    }

    #[test]
    fn escapes_plain_text_for_selectable_html_preserving_breaks() {
        assert_eq!(
            plain_text_to_html("a < b & c > d\r\n第二行"),
            "<p>a &lt; b &amp; c &gt; d<br/>第二行</p>"
        );
    }

    #[test]
    fn parses_agy_multiple_choice_prompt_and_ignores_normal_numbered_reports() {
        let prompt_text = "\
检测到本机已登录 registry.example.com，请确认要推送的镜像地址？（或选 Other 指定其他仓库与标签）

- [1] (Recommended) registry.example.com/library/app:0.1.0（公共基础镜像库）
- [2] registry.example.com/team/app:0.1.0（项目库）
- [3] 同时推送生产版与轻量版";

        let parsed = super::timeline::parse_interactive_choices(prompt_text)
            .expect("should parse [1]..[3] choice prompt");
        assert_eq!(parsed.questions.len(), 1);
        assert!(parsed.questions[0].prompt.contains("请确认要推送的镜像地址"));
        assert_eq!(parsed.questions[0].options.len(), 3);
        assert!(parsed.questions[0].options[0].recommended);
        assert_eq!(parsed.questions[0].options[0].number, 1);
        assert!(
            parsed.questions[0].options[0]
                .label
                .starts_with("registry.example.com/library/app:0.1.0")
        );
        assert!(!parsed.questions[0].options[1].recommended);
        assert_eq!(parsed.questions[0].options[2].number, 3);

        // Multi-question ask_question prompt must parse EVERY question instead of only the last one.
        let multi = "\
知识库首版（MVP）包含哪些条目类型？

- [1] (Recommended) 4 种全带：凭证 + 命令 + 笔记 + 常用链接
- [2] 只做 3 种：凭证 + 命令 + 笔记

密码/凭证的加密与解锁方式偏好？

- [1] (Recommended) 本机系统加密静默读取
- [2] 增加主密码解锁

将凭证引用给 AI Agent 时，聊天界面如何展示？

- [1] (Recommended) 聊天记录脱敏展示
- [2] 按普通文本明文插入

敲定以上选项后的下一步？

- [1] (Recommended) 确认后直接开始分步实现
- [2] 先输出详细设计方案";

        let multi_parsed = super::timeline::parse_interactive_choices(multi)
            .expect("should parse all 4 ask_question blocks");
        assert!(multi_parsed.preamble.is_empty());
        assert_eq!(multi_parsed.questions.len(), 4);
        assert!(multi_parsed.questions[0].prompt.contains("条目类型"));
        assert!(multi_parsed.questions[1].prompt.contains("加密与解锁"));
        assert!(multi_parsed.questions[2].prompt.contains("聊天界面"));
        assert!(multi_parsed.questions[3].prompt.contains("下一步"));
        for q in &multi_parsed.questions {
            assert_eq!(q.options.len(), 2);
            assert!(q.options[0].recommended);
        }

        // Regular numbered weekly summary without question/bracket format must stay plain Markdown.
        let report = "本周主要完成了以下事项：\n\n1. 修复数据库连接超时\n2. 优化构建缓存";
        assert!(super::timeline::parse_interactive_choices(report).is_none());
    }

    #[test]
    fn diff_timeline_blocks_updates_incrementally_without_resetting() {
        use super::{TimelineListDiff, diff_timeline_blocks};

        // Identical fingerprints -> zero mutations.
        assert_eq!(
            diff_timeline_blocks(&[10, 20, 30], &[10, 20, 30]),
            TimelineListDiff {
                splice: None,
                remeasure: None,
            }
        );

        // Streaming update in the last block -> remeasure only that block.
        assert_eq!(
            diff_timeline_blocks(&[10, 20, 30], &[10, 20, 31]),
            TimelineListDiff {
                splice: None,
                remeasure: Some(2..3),
            }
        );

        // ActivityRun behind a trailing RunningStatus changed -> remeasure the ActivityRun too.
        assert_eq!(
            diff_timeline_blocks(&[10, 20, 99], &[10, 21, 99]),
            TimelineListDiff {
                splice: None,
                remeasure: Some(1..2),
            }
        );

        // New block appended while previous tail also changed (e.g. RunningStatus shifted right).
        assert_eq!(
            diff_timeline_blocks(&[10, 99], &[10, 20, 99]),
            TimelineListDiff {
                splice: Some((2..2, 1)),
                remeasure: Some(1..2),
            }
        );

        // Trailing RunningStatus removed (e.g. Connecting -> Idle or Running -> Idle):
        // must splice away only the removed tail index so upward scroll position is preserved.
        assert_eq!(
            diff_timeline_blocks(&[10, 20, 30, 99], &[10, 20, 30]),
            TimelineListDiff {
                splice: Some((3..4, 0)),
                remeasure: None,
            }
        );

        // Trailing RunningStatus removed AND previous block updated (e.g. interactive choices unlocked).
        assert_eq!(
            diff_timeline_blocks(&[10, 20, 30, 99], &[10, 20, 31]),
            TimelineListDiff {
                splice: Some((3..4, 0)),
                remeasure: Some(2..3),
            }
        );
    }

    #[test]
    fn speaker_header_anchors_above_turn_activity_without_repeating_on_reply() {
        use super::timeline::{TimelineBlock, build_timeline_blocks};
        use aio_agent::AgentKind;
        use aio_workbench::TimelineItem;

        let timeline = vec![
            TimelineItem::UserMessage {
                id: "u1".into(),
                text: "修一下 bug".into(),
                image_paths: Vec::new(),
                vault_refs: Vec::new(),
            },
            TimelineItem::Thought {
                id: "t1".into(),
                text: "分析中".into(),
            },
            sample_tool("read_file", "completed"),
            TimelineItem::AssistantMessage {
                id: "a1".into(),
                text: "已修复".into(),
                agent_kind: Some(AgentKind::Agy),
            },
            TimelineItem::UserMessage {
                id: "u2".into(),
                text: "再解释一下".into(),
                image_paths: Vec::new(),
                vault_refs: Vec::new(),
            },
            TimelineItem::AssistantMessage {
                id: "a2".into(),
                text: "原因如下".into(),
                agent_kind: Some(AgentKind::Agy),
            },
        ];

        let blocks = build_timeline_blocks(&timeline, false, AgentKind::Codex);
        assert_eq!(blocks.len(), 5);
        match &blocks[1] {
            TimelineBlock::ActivityRun { speaker_header, .. } => {
                assert_eq!(*speaker_header, Some(AgentKind::Agy));
            }
            other => panic!("expected ActivityRun at block 1, got {other:?}"),
        }
        match &blocks[2] {
            TimelineBlock::SingleItem { speaker_header, .. } => {
                assert_eq!(*speaker_header, None);
            }
            other => panic!("expected AssistantMessage SingleItem at block 2, got {other:?}"),
        }
        match &blocks[4] {
            TimelineBlock::SingleItem { speaker_header, .. } => {
                assert_eq!(*speaker_header, Some(AgentKind::Agy));
            }
            other => panic!("expected direct reply SingleItem at block 4, got {other:?}"),
        }
    }

    #[test]
    fn mid_turn_narration_folds_into_execution_process_above_final_reply() {
        use super::timeline::{TimelineBlock, build_timeline_blocks};
        use aio_agent::AgentKind;

        let timeline = vec![
            TimelineItem::UserMessage {
                id: "u1".into(),
                text: "在 Mac 下这样了".into(),
                image_paths: Vec::new(),
                vault_refs: Vec::new(),
            },
            TimelineItem::Thought {
                id: "t1".into(),
                text: "Visual inspection...".into(),
            },
            TimelineItem::AssistantMessage {
                id: "a_mid".into(),
                text: "看到图了！马上排查 theme.rs 和 main.rs。".into(),
                agent_kind: Some(AgentKind::Agy),
            },
            sample_tool("read_file", "completed"),
            sample_tool("run_command", "completed"),
            TimelineItem::AssistantMessage {
                id: "a_final".into(),
                text: "从照片和源码排查来看，现象非常明确...".into(),
                agent_kind: Some(AgentKind::Agy),
            },
        ];

        let blocks = build_timeline_blocks(&timeline, false, AgentKind::Codex);
        assert_eq!(blocks.len(), 3);
        match &blocks[1] {
            TimelineBlock::ActivityRun {
                block_start,
                block_end,
                collapsed_len,
                speaker_header,
            } => {
                assert_eq!((*block_start, *block_end, *collapsed_len), (1, 5, 4));
                assert_eq!(*speaker_header, Some(AgentKind::Agy));
            }
            other => panic!("expected single ActivityRun covering mid-turn narration, got {other:?}"),
        }
        match &blocks[2] {
            TimelineBlock::SingleItem {
                idx,
                speaker_header,
                ..
            } => {
                assert_eq!(*idx, 5);
                assert_eq!(*speaker_header, None);
            }
            other => panic!("expected final reply below ActivityRun, got {other:?}"),
        }
    }

    #[test]
    fn manual_interrupt_while_connected_does_not_prompt_reconnect() {
        use super::session_needs_reconnect;
        use aio_workbench::SessionStatus;

        assert!(!session_needs_reconnect(true, SessionStatus::Interrupted));
        assert!(!session_needs_reconnect(true, SessionStatus::Idle));
        assert!(!session_needs_reconnect(true, SessionStatus::Running));
        assert!(session_needs_reconnect(false, SessionStatus::Interrupted));
        assert!(session_needs_reconnect(false, SessionStatus::Idle));
        assert!(session_needs_reconnect(true, SessionStatus::Error));
    }

    #[test]
    fn running_status_stays_visible_while_waiting_on_background_subagents_or_streaming() {
        use super::derive_running_status_text;
        use aio_workbench::SessionStatus;

        let mut subagent_tc = sample_tool("tool", "completed");
        subagent_tc = match subagent_tc {
            TimelineItem::ToolCall(mut tc) => {
                tc.raw_output = Some("Created the following subagent:\n{\"conversationId\":\"abc\"}".into());
                TimelineItem::ToolCall(tc)
            }
            other => other,
        };

        let timeline = vec![
            TimelineItem::UserMessage {
                id: "u1".into(),
                text: "先做深度调研".into(),
                image_paths: Vec::new(),
                vault_refs: Vec::new(),
            },
            subagent_tc.clone(),
            subagent_tc.clone(),
            subagent_tc.clone(),
            subagent_tc,
            TimelineItem::AssistantMessage {
                id: "a1".into(),
                text: "已启动 4 个并行深度调研分支...".into(),
                agent_kind: None,
            },
        ];

        assert_eq!(
            derive_running_status_text(SessionStatus::Running, &timeline).as_deref(),
            Some("后台子任务执行中 · 4 个子代理...")
        );
        assert_eq!(
            derive_running_status_text(SessionStatus::Idle, &timeline),
            None
        );

        let streaming = vec![
            TimelineItem::UserMessage {
                id: "u2".into(),
                text: "hi".into(),
                image_paths: Vec::new(),
                vault_refs: Vec::new(),
            },
            TimelineItem::AssistantMessage {
                id: "a2".into(),
                text: "正在分析...".into(),
                agent_kind: None,
            },
        ];
        assert_eq!(
            derive_running_status_text(SessionStatus::Running, &streaming).as_deref(),
            Some("回复生成中...")
        );

        let mut bg_cmd = sample_tool("run_command", "completed");
        bg_cmd = match bg_cmd {
            TimelineItem::ToolCall(mut tc) => {
                tc.title = Some("powershell.exe Get-Process".into());
                tc.raw_output = Some("Tool is running as a background task with task id: 123".into());
                TimelineItem::ToolCall(tc)
            }
            other => other,
        };
        let waiting_bg = vec![
            TimelineItem::UserMessage {
                id: "u3".into(),
                text: "查进程".into(),
                image_paths: Vec::new(),
                vault_refs: Vec::new(),
            },
            bg_cmd,
            TimelineItem::AssistantMessage {
                id: "a3".into(),
                text: "正在确认进程状态。".into(),
                agent_kind: None,
            },
        ];
        assert_eq!(
            derive_running_status_text(SessionStatus::Running, &waiting_bg).as_deref(),
            Some("后台任务执行中 · powershell.exe Get-Process")
        );

        let mut stuck_prev = sample_tool("run_command", "in_progress");
        stuck_prev = match stuck_prev {
            TimelineItem::ToolCall(mut tc) => {
                tc.title = Some("powershell.exe old".into());
                TimelineItem::ToolCall(tc)
            }
            other => other,
        };
        let stuck_across_turn = vec![
            TimelineItem::UserMessage {
                id: "u4".into(),
                text: "旧命令".into(),
                image_paths: Vec::new(),
                vault_refs: Vec::new(),
            },
            stuck_prev,
            TimelineItem::UserMessage {
                id: "u5".into(),
                text: "插话新问题".into(),
                image_paths: Vec::new(),
                vault_refs: Vec::new(),
            },
            TimelineItem::AssistantMessage {
                id: "a5".into(),
                text: "收到".into(),
                agent_kind: None,
            },
        ];
        assert_eq!(
            derive_running_status_text(SessionStatus::Running, &stuck_across_turn).as_deref(),
            Some("等待前序命令 · powershell.exe old")
        );
    }
}

fn is_subagent_tool(tc: &aio_agent::ToolCallState) -> bool {
    let name_lower = tc.name.to_ascii_lowercase();
    if name_lower.contains("subagent")
        || name_lower.contains("swarm")
        || name_lower.contains("workflow")
    {
        return true;
    }
    if tc.title.as_deref().is_some_and(|t| {
        let lower = t.to_ascii_lowercase();
        lower.contains("subagent") || lower.contains("workflow") || t.contains("子代理")
    }) {
        return true;
    }
    tc.raw_output
        .as_deref()
        .is_some_and(|out| out.contains("Created the following subagent"))
}

fn is_background_task_tool(tc: &aio_agent::ToolCallState) -> bool {
    tc.raw_output.as_deref().is_some_and(|out| {
        out.contains("running as a background task") || out.contains("running in the background")
    })
}

/// Derives the live tail status pill text whenever a session is actively executing.
/// Always returns `Some(...)` while `Connecting`, `WaitingPermission`, or `Running` so
/// waiting on background subagents / async commands after an interim message never looks idle.
fn derive_running_status_text<T: AsRef<TimelineItem>>(
    status: SessionStatus,
    timeline: &[T],
) -> Option<String> {
    match status {
        SessionStatus::Connecting => Some("连接中...".to_string()),
        SessionStatus::WaitingPermission => Some("等待审批...".to_string()),
        SessionStatus::Running => {
            if let Some(TimelineItem::SystemNotice { message, .. }) =
                timeline.last().map(AsRef::as_ref)
            {
                if message.contains("自动生成交接摘要") {
                    return Some("正在生成交接摘要...".to_string());
                }
                if message.contains("正在提炼引用会话") {
                    return Some("正在提炼引用会话...".to_string());
                }
            }
            let turn_start = timeline
                .iter()
                .rposition(|item| matches!(item.as_ref(), TimelineItem::UserMessage { .. }))
                .map_or(0, |ix| ix + 1);
            let current_turn = &timeline[turn_start..];

            if let Some(active_tool) =
                current_turn
                    .iter()
                    .rev()
                    .find_map(|item| match item.as_ref() {
                        TimelineItem::ToolCall(tc) if tc.is_running() => {
                            let raw_title = tc
                                .title
                                .as_deref()
                                .filter(|s| !s.trim().is_empty())
                                .unwrap_or(&tc.name);
                            let title = single_line_preview(raw_title, 80);
                            Some(format!("执行 · {title}"))
                        }
                        _ => None,
                    })
            {
                return Some(active_tool);
            }

            // Surface a still-running tool call left over from an earlier turn (e.g. a wedged
            // background command after live steer) instead of misleadingly showing "回复生成中...".
            if turn_start > 0
                && let Some(stale_tool) =
                    timeline[..turn_start]
                        .iter()
                        .rev()
                        .find_map(|item| match item.as_ref() {
                            TimelineItem::ToolCall(tc) if tc.is_running() => {
                                let raw_title = tc
                                    .title
                                    .as_deref()
                                    .filter(|s| !s.trim().is_empty())
                                    .unwrap_or(&tc.name);
                                let title = single_line_preview(raw_title, 72);
                                Some(format!("等待前序命令 · {title}"))
                            }
                            _ => None,
                        })
            {
                return Some(stale_tool);
            }

            let has_tail_reply = matches!(
                current_turn.last().map(AsRef::as_ref),
                Some(TimelineItem::AssistantMessage { text, .. }) if !text.trim().is_empty()
            );
            if has_tail_reply {
                let subagent_count = current_turn
                    .iter()
                    .filter(|item| {
                        matches!(item.as_ref(), TimelineItem::ToolCall(tc) if is_subagent_tool(tc))
                    })
                    .count();
                if subagent_count > 1 {
                    return Some(format!("后台子任务执行中 · {subagent_count} 个子代理..."));
                }
                if subagent_count == 1 {
                    return Some("后台子任务执行中...".to_string());
                }
                if let Some(bg_title) = current_turn.iter().rev().find_map(|item| match item.as_ref()
                {
                    TimelineItem::ToolCall(tc) if is_background_task_tool(tc) => {
                        let raw_title = tc
                            .title
                            .as_deref()
                            .filter(|s| !s.trim().is_empty())
                            .unwrap_or(&tc.name);
                        Some(single_line_preview(raw_title, 72))
                    }
                    _ => None,
                }) {
                    return Some(format!("后台任务执行中 · {bg_title}"));
                }
                return Some("回复生成中...".to_string());
            }

            Some("思考中...".to_string())
        }
        SessionStatus::Idle | SessionStatus::Interrupted | SessionStatus::Error => None,
    }
}

const TIMELINE_ESTIMATED_BLOCK_HEIGHT: f32 = 120.0;

#[derive(Debug, Clone, PartialEq, Eq)]
struct TimelineListDiff {
    splice: Option<(std::ops::Range<usize>, usize)>,
    remeasure: Option<std::ops::Range<usize>>,
}

fn diff_timeline_blocks(old: &[u64], new: &[u64]) -> TimelineListDiff {
    let common_prefix = old.iter().zip(new.iter()).take_while(|(a, b)| a == b).count();
    if old.len() == new.len() {
        if common_prefix == new.len() {
            return TimelineListDiff {
                splice: None,
                remeasure: None,
            };
        }
        let last_diff = (common_prefix..new.len())
            .rev()
            .find(|&i| old[i] != new[i])
            .unwrap_or(common_prefix);
        TimelineListDiff {
            splice: None,
            remeasure: Some(common_prefix..last_diff + 1),
        }
    } else if new.len() > old.len() {
        TimelineListDiff {
            splice: Some((old.len()..old.len(), new.len() - old.len())),
            remeasure: (common_prefix < old.len()).then_some(common_prefix..old.len()),
        }
    } else {
        TimelineListDiff {
            splice: Some((new.len()..old.len(), 0)),
            remeasure: (common_prefix < new.len()).then_some(common_prefix..new.len()),
        }
    }
}

fn fingerprint_timeline_item(item: &TimelineItem, hasher: &mut std::collections::hash_map::DefaultHasher) {
    use std::hash::Hash as _;
    match item {
        TimelineItem::UserMessage {
            text,
            image_paths,
            vault_refs,
            ..
        } => {
            1u8.hash(hasher);
            text.len().hash(hasher);
            image_paths.len().hash(hasher);
            vault_refs.len().hash(hasher);
        }
        TimelineItem::AssistantMessage { text, .. } => {
            2u8.hash(hasher);
            text.len().hash(hasher);
        }
        TimelineItem::Thought { id, text } => {
            3u8.hash(hasher);
            id.hash(hasher);
            text.len().hash(hasher);
        }
        TimelineItem::ToolCall(tc) => {
            4u8.hash(hasher);
            tc.tool_call_id.hash(hasher);
            tc.status.hash(hasher);
            tc.title.as_ref().map(String::len).hash(hasher);
            tc.raw_output.as_ref().map(String::len).hash(hasher);
            tc.diff_preview.as_ref().map(String::len).hash(hasher);
            tc.locations.len().hash(hasher);
        }
        TimelineItem::Permission {
            request,
            resolved_option,
        } => {
            5u8.hash(hasher);
            request.request_id.hash(hasher);
            resolved_option.hash(hasher);
        }
        TimelineItem::SystemNotice { level, message, .. } => {
            6u8.hash(hasher);
            std::mem::discriminant(level).hash(hasher);
            message.len().hash(hasher);
        }
        TimelineItem::AgentSwitched {
            from,
            to,
            inherited_turns,
        } => {
            7u8.hash(hasher);
            std::mem::discriminant(from).hash(hasher);
            std::mem::discriminant(to).hash(hasher);
            inherited_turns.hash(hasher);
        }
        TimelineItem::RoleSwitched {
            from_role_id,
            to_role_id,
            ..
        } => {
            8u8.hash(hasher);
            from_role_id.hash(hasher);
            to_role_id.hash(hasher);
        }
    }
}

fn fingerprint_timeline_block<T: AsRef<TimelineItem>>(
    block: &timeline::TimelineBlock,
    timeline: &[T],
) -> u64 {
    use std::hash::{Hash as _, Hasher as _};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    match block {
        timeline::TimelineBlock::ActivityRun {
            block_start,
            block_end,
            collapsed_len,
            speaker_header,
        } => {
            1u8.hash(&mut hasher);
            block_start.hash(&mut hasher);
            block_end.hash(&mut hasher);
            collapsed_len.hash(&mut hasher);
            speaker_header.as_ref().map(std::mem::discriminant).hash(&mut hasher);
            for item in &timeline[*block_start..*block_end] {
                fingerprint_timeline_item(item.as_ref(), &mut hasher);
            }
        }
        timeline::TimelineBlock::SingleItem {
            idx,
            allow_interactive_choices,
            is_streaming,
            speaker_header,
        } => {
            2u8.hash(&mut hasher);
            idx.hash(&mut hasher);
            allow_interactive_choices.hash(&mut hasher);
            is_streaming.hash(&mut hasher);
            speaker_header.as_ref().map(std::mem::discriminant).hash(&mut hasher);
            if let Some(item) = timeline.get(*idx) {
                fingerprint_timeline_item(item.as_ref(), &mut hasher);
            }
        }
    }
    hasher.finish()
}
