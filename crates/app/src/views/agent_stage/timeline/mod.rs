mod assistant;
mod choices;
pub(crate) use choices::InteractiveChoicePrompt;
#[cfg(test)]
pub(super) use choices::parse_interactive_choices;

use aio_agent::AgentKind;
use aio_workbench::{NoticeLevel, TimelineItem, is_image_path};
use gpui::{
    AnyElement, AppContext as _, Context, Entity, InteractiveElement, IntoElement, ObjectFit,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, StyledImage as _, div, img,
    prelude::FluentBuilder as _, px,
};
use gpui_component::ActiveTheme as _;
use gpui_component::button::ButtonVariants as _;
use gpui_component::text::{TextView, TextViewState};

use super::tools::human_tool_action;
use super::{plain_text_to_html, single_line_preview};
use crate::app_view::{AioApp, CachedTimelineTextView};
use crate::theme::{
    ACCENT_AMBER, ACCENT_BLUE, ACCENT_GREEN, ACCENT_RED, BG_PANEL, BORDER_STRONG, BORDER_SUBTLE,
    IconName, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, TypographyExt as _, action_button, c, icon,
    tip,
};

/// Lightweight descriptor for one virtualized row inside `gpui::list`.
/// Building the full `Vec<TimelineBlock>` takes microseconds without constructing off-screen
/// `TextView` or GPUI elements.
#[derive(Debug, Clone)]
pub(crate) enum TimelineBlock {
    ActivityRun {
        block_start: usize,
        block_end: usize,
        collapsed_len: usize,
        speaker_header: Option<AgentKind>,
    },
    SingleItem {
        idx: usize,
        allow_interactive_choices: bool,
        is_streaming: bool,
        speaker_header: Option<AgentKind>,
    },
}

fn resolve_initial_turn_agent<T: AsRef<TimelineItem>>(
    timeline: &[T],
    fallback: AgentKind,
) -> AgentKind {
    for item in timeline {
        match item.as_ref() {
            TimelineItem::AgentSwitched { from, .. } => return *from,
            TimelineItem::AssistantMessage {
                agent_kind: Some(kind),
                ..
            } => return *kind,
            _ => {}
        }
    }
    fallback
}

fn peek_turn_agent<T: AsRef<TimelineItem>>(
    timeline: &[T],
    from_idx: usize,
    current_agent: AgentKind,
) -> AgentKind {
    for item in &timeline[from_idx..] {
        match item.as_ref() {
            TimelineItem::UserMessage { .. } | TimelineItem::AgentSwitched { .. } => break,
            TimelineItem::AssistantMessage {
                agent_kind: Some(kind),
                ..
            } => return *kind,
            _ => {}
        }
    }
    current_agent
}

pub(super) fn render_agent_speaker_header(kind: AgentKind) -> gpui::Div {
    div()
        .px_1()
        .flex()
        .items_center()
        .gap_1p5()
        .child(crate::theme::agent_icon(kind, 14.0))
        .child(
            div()
                .typo_caption()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(c(TEXT_SECONDARY))
                .child(kind.name()),
        )
}

fn is_turn_activity_item(item: &TimelineItem) -> bool {
    matches!(item, TimelineItem::Thought { .. } | TimelineItem::ToolCall(_))
}

fn is_turn_segment_item(item: &TimelineItem) -> bool {
    matches!(
        item,
        TimelineItem::Thought { .. }
            | TimelineItem::ToolCall(_)
            | TimelineItem::AssistantMessage { .. }
    )
}

pub(super) fn build_timeline_blocks<T: AsRef<TimelineItem>>(
    timeline: &[T],
    is_running: bool,
    fallback_agent: AgentKind,
) -> Vec<TimelineBlock> {
    let last_idx = timeline.len().checked_sub(1);
    let mut blocks = Vec::with_capacity(timeline.len());
    let mut current_agent = resolve_initial_turn_agent(timeline, fallback_agent);
    let mut turn_header_shown = false;
    let mut i = 0;
    while i < timeline.len() {
        if is_turn_segment_item(timeline[i].as_ref()) {
            let seg_start = i;
            let mut seg_end = i;
            let mut last_activity: Option<usize> = None;
            while seg_end < timeline.len() && is_turn_segment_item(timeline[seg_end].as_ref()) {
                let item = timeline[seg_end].as_ref();
                if let TimelineItem::AssistantMessage {
                    agent_kind: Some(kind),
                    ..
                } = item
                {
                    current_agent = *kind;
                }
                if is_turn_activity_item(item) {
                    last_activity = Some(seg_end);
                }
                seg_end += 1;
            }

            // Fold all pre-reply thoughts, tool calls, and mid-turn progress narrations into
            // a single execution-process block directly under the speaker icon, keeping only
            // the trailing final reply(ies) below it.
            let reply_start = if let Some(last_act_idx) = last_activity {
                let block_end = last_act_idx + 1;
                let collapsed_len =
                    collapsible_activity_prefix_len(&timeline[seg_start..block_end]);
                let speaker_header = if !turn_header_shown {
                    turn_header_shown = true;
                    Some(peek_turn_agent(timeline, seg_start, current_agent))
                } else {
                    None
                };
                blocks.push(TimelineBlock::ActivityRun {
                    block_start: seg_start,
                    block_end,
                    collapsed_len,
                    speaker_header,
                });
                block_end
            } else {
                seg_start
            };

            for (offset, item) in timeline[reply_start..seg_end].iter().enumerate() {
                let idx = reply_start + offset;
                let speaker_header = if !turn_header_shown {
                    turn_header_shown = true;
                    match item.as_ref() {
                        TimelineItem::AssistantMessage { agent_kind, .. } => {
                            (*agent_kind).or(Some(current_agent))
                        }
                        _ => Some(current_agent),
                    }
                } else {
                    None
                };
                blocks.push(TimelineBlock::SingleItem {
                    idx,
                    allow_interactive_choices: !is_running && last_idx == Some(idx),
                    is_streaming: is_running && last_idx == Some(idx),
                    speaker_header,
                });
            }
            i = seg_end;
        } else {
            match timeline[i].as_ref() {
                TimelineItem::UserMessage { .. } => {
                    turn_header_shown = false;
                }
                TimelineItem::AgentSwitched { to, .. } => {
                    current_agent = *to;
                    turn_header_shown = false;
                }
                _ => {}
            }
            blocks.push(TimelineBlock::SingleItem {
                idx: i,
                allow_interactive_choices: !is_running && last_idx == Some(i),
                is_streaming: is_running && last_idx == Some(i),
                speaker_header: None,
            });
            i += 1;
        }
    }
    blocks
}

/// Identifies which virtualized conversation list owns a rendered timeline block so the main
/// Agent stage and the right-side persistent Bot drawer can render side-by-side independently.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TimelineSlot {
    Main,
    Bot,
}

impl TimelineSlot {
    pub(crate) const fn id_prefix(self) -> &'static str {
        match self {
            Self::Main => "main",
            Self::Bot => "bot",
        }
    }
}

/// Shared context passed while rendering a virtualized timeline block so click handlers
/// can re-measure only the affected block without resetting the list's scroll anchor.
#[derive(Clone, Copy)]
pub(crate) struct TimelineBlockContext<'a> {
    pub slot: TimelineSlot,
    pub block_ix: usize,
    pub session_id: &'a str,
    pub is_wiki_session: bool,
    pub timeline_revision: u64,
    pub cwd: &'a str,
    pub env: &'a aio_platform::ExecutionEnv,
}

impl AioApp {
    /// Returns a retained `TextViewState` for a virtualized timeline block so GPUI's `ListState`
    /// can check `is_parsing()` via `set_item_measurement_readiness`, keeping off-screen `> 4KB`
    /// replies provisional until background parsing completes instead of caching a 0px height.
    /// Compares `raw_key_text` against the cached text before invoking `build_rendered`, avoiding
    /// per-frame HTML/Markdown string allocations on cache hits. Supports multiple cached views
    /// within a single `block_ix` (e.g. multiple expanded `Thought` items inside an `ActivityRun`).
    pub(super) fn cached_timeline_text_view(
        &self,
        rctx: TimelineBlockContext<'_>,
        key: String,
        is_markdown: bool,
        raw_text: &str,
        build_rendered: impl FnOnce() -> String,
        cx: &mut Context<Self>,
    ) -> Entity<TextViewState> {
        use std::collections::hash_map::DefaultHasher;
        use std::hash::{Hash as _, Hasher as _};

        let slot = rctx.slot;
        let block_ix = rctx.block_ix;
        let text_len = raw_text.len();
        let text_ptr = raw_text.as_ptr() as usize;
        let rev = rctx.timeline_revision;
        let hash_text = |s: &str| {
            let mut h = DefaultHasher::new();
            s.hash(&mut h);
            h.finish()
        };

        let update_existing = {
            let mut map = self.timeline_text_views_for(slot).borrow_mut();
            if let Some(entries) = map.get_mut(&block_ix)
                && let Some(entry) = entries.iter_mut().find(|e| e.key == key)
            {
                // O(1) fast path: unchanged immutable snapshot buffer skips hashing & full compare.
                if entry.text_len == text_len
                    && entry.text_ptr == text_ptr
                    && entry.timeline_revision == rev
                {
                    return entry.state.clone();
                }
                let next_hash = hash_text(raw_text);
                if entry.text_len == text_len && entry.text_hash == next_hash {
                    entry.text_ptr = text_ptr;
                    entry.timeline_revision = rev;
                    return entry.state.clone();
                }
                entry.text_len = text_len;
                entry.text_ptr = text_ptr;
                entry.timeline_revision = rev;
                entry.text_hash = next_hash;
                Some((entry.state.clone(), std::rc::Rc::clone(&entry.was_parsing)))
            } else {
                None
            }
        };
        if let Some((state, was_parsing)) = update_existing {
            // RefCell borrow is dropped before `state.update` so re-entrant observers cannot panic.
            let rendered = build_rendered();
            state.update(cx, |s, cx| {
                s.set_text(&rendered, cx);
            });
            was_parsing.set(state.read(cx).is_parsing());
            return state;
        }

        let text_hash = hash_text(raw_text);
        let rendered = build_rendered();
        let state = cx.new(move |cx| {
            if is_markdown {
                TextViewState::markdown(&rendered, cx)
            } else {
                TextViewState::html(&rendered, cx)
            }
        });
        let was_parsing = std::rc::Rc::new(std::cell::Cell::new(state.read(cx).is_parsing()));
        let was_parsing_obs = std::rc::Rc::clone(&was_parsing);
        let obs = cx.observe(&state, move |this, tv, cx| {
            let parsing = tv.read(cx).is_parsing();
            if was_parsing_obs.replace(parsing) && !parsing {
                let matches_slot = this
                    .timeline_text_views_for(slot)
                    .borrow()
                    .get(&block_ix)
                    .is_some_and(|entries| {
                        entries.iter().any(|e| e.state.entity_id() == tv.entity_id())
                    });
                let list_state = this.timeline_list_state_for(slot);
                if matches_slot && block_ix < list_state.item_count() {
                    list_state.remeasure_items(block_ix..block_ix + 1);
                    cx.notify();
                }
            }
        });
        let entry = CachedTimelineTextView {
            key,
            text_len,
            text_ptr,
            timeline_revision: rev,
            text_hash,
            state: state.clone(),
            was_parsing,
            _obs: obs,
        };
        let mut map = self.timeline_text_views_for(slot).borrow_mut();
        // Bound cached blocks in long scrolling sessions by evicting the block farthest from `block_ix`.
        if map.len() >= 96
            && !map.contains_key(&block_ix)
            && let Some(&evict_ix) = map.keys().max_by_key(|&&k| k.abs_diff(block_ix))
        {
            map.remove(&evict_ix);
        }
        let bucket = map.entry(block_ix).or_default();
        if let Some(existing) = bucket.iter_mut().find(|e| e.key == entry.key) {
            *existing = entry;
        } else {
            // Evict only the single oldest entry rather than wiping the whole bucket,
            // preventing entity thrashing when many thoughts are expanded in one ActivityRun.
            if bucket.len() >= 64 {
                bucket.remove(0);
            }
            bucket.push(entry);
        }
        state
    }

    #[allow(clippy::too_many_arguments)]
    fn render_timeline_item(
        &self,
        rctx: TimelineBlockContext<'_>,
        idx: usize,
        item: &TimelineItem,
        allow_interactive_choices: bool,
        is_streaming: bool,
        speaker_header: Option<AgentKind>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let slot = rctx.slot;
        let block_ix = rctx.block_ix;
        let session_id = rctx.session_id;
        let cwd = rctx.cwd;
        match item {
            TimelineItem::UserMessage {
                text,
                image_paths,
                vault_refs,
                ..
            } => {
                let is_selecting = self.is_timeline_selecting(session_id) && !text.trim().is_empty();
                let is_selected = is_selecting && self.timeline_selected_indices.contains(&idx);
                let toggle_sid = session_id.to_owned();
                div()
                    .w_full()
                    .flex()
                    .items_start()
                    .when(is_selecting, |row| {
                        row.justify_between().gap_3().child(
                            div()
                                .id(SharedString::from(format!(
                                    "{}-user-chk-{idx}",
                                    slot.id_prefix()
                                )))
                                .mt(px(10.0))
                                .size(px(16.0))
                                .flex_shrink_0()
                                .rounded(px(4.0))
                                .border_1()
                                .border_color(c(if is_selected {
                                    ACCENT_BLUE
                                } else {
                                    BORDER_STRONG
                                }))
                                .bg(c(if is_selected {
                                    ACCENT_BLUE
                                } else {
                                    crate::theme::BG_INPUT
                                }))
                                .cursor_pointer()
                                .flex()
                                .items_center()
                                .justify_center()
                                .tooltip(tip(if is_selected {
                                    "取消选中此条提问"
                                } else {
                                    "勾选此条提问"
                                }))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.toggle_timeline_message_selected(&toggle_sid, idx, cx);
                                }))
                                .when(is_selected, |d| {
                                    d.child(
                                        icon(IconName::Check, 11.0)
                                            .text_color(c(crate::theme::CTA_FG)),
                                    )
                                }),
                        )
                    })
                    .when(!is_selecting, |row| row.justify_end())
                    .child(
                        div()
                            .min_w_0()
                            .max_w(gpui::rems(42.0))
                            .px_4()
                            .py_2p5()
                            .rounded(px(crate::theme::RADIUS_LG))
                            .bg(c(if is_selected {
                                crate::theme::ACCENT_BLUE_BG
                            } else {
                                crate::theme::BG_CHAT_USER
                            }))
                            .border_1()
                            .border_color(c(if is_selected {
                                ACCENT_BLUE
                            } else {
                                BORDER_SUBTLE
                            }))
                            .shadow(crate::ui::tactile_shadow())
                            .flex()
                            .flex_col()
                            .gap_2()
                        .when(!vault_refs.is_empty(), |d| {
                            d.child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .gap_1p5()
                                    .children(vault_refs.iter().enumerate().map(|(bi, badge)| {
                                        let badge_raw = badge.clone();
                                        let (badge_kind, rest) =
                                            super::mentions::parse_context_badge(badge);
                                        let vis = badge_kind.visual();
                                        let is_previewable = badge_kind.is_previewable();
                                        let (badge_icon, fg, bg, border, label) = (
                                            vis.icon,
                                            vis.fg,
                                            vis.bg,
                                            vis.border,
                                            format!("{}{rest}", badge_kind.display_prefix()),
                                        );
                                        div()
                                            .id(SharedString::from(format!(
                                                "{}-user-badge-{idx}-{bi}",
                                                rctx.slot.id_prefix()
                                            )))
                                            .px_2()
                                            .py(px(2.0))
                                            .rounded_md()
                                            .bg(c(bg))
                                            .border_1()
                                            .border_color(c(border))
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .text_size(crate::theme::text_caption())
                                            .text_color(c(fg))
                                            .when(is_previewable, |pill| {
                                                pill.cursor_pointer()
                                                    .hover(move |s| s.border_color(c(fg)))
                                                    .tooltip(tip("点击预览详情"))
                                                    .on_click(cx.listener(
                                                        move |this, _, _, cx| {
                                                            this.preview_sent_context_badge(
                                                                &badge_raw, cx,
                                                            );
                                                        },
                                                    ))
                                            })
                                            .child(icon(badge_icon, 12.0).text_color(c(fg)))
                                            .child(label)
                                    })),
                            )
                        })
                        .when(!text.is_empty(), |d| {
                            let tv_state = self.cached_timeline_text_view(
                                rctx,
                                format!("user-msg-{session_id}-{idx}"),
                                false,
                                text,
                                || plain_text_to_html(text),
                                cx,
                            );
                            d.child(
                                div()
                                    .min_w_0()
                                    .text_size(crate::theme::text_body())
                                    .line_height(crate::theme::lh_body())
                                    .text_color(c(TEXT_PRIMARY))
                                    .child(
                                        TextView::new(&tv_state)
                                            .style(crate::theme::markdown_prose_style())
                                            .selectable(true),
                                    ),
                            )
                        })
                        .when(!image_paths.is_empty(), |d| {
                            d.child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .gap_2()
                                    .children(image_paths.iter().enumerate().map(|(img_i, p)| {
                                        let click_p = p.clone();
                                        let img_src =
                                            crate::app_view::resolve_attachment_host_path_for_env(
                                                rctx.env, p,
                                            );
                                        // Fixed thumbnail height keeps ListState's cached block
                                        // height identical before and after async image decode.
                                        div()
                                            .id(SharedString::from(format!(
                                                "{}-user-msg-img-{idx}-{img_i}",
                                                slot.id_prefix()
                                            )))
                                            .h(px(140.0))
                                            .cursor_pointer()
                                            .rounded_lg()
                                            .border_1()
                                            .border_color(c(BORDER_SUBTLE))
                                            .p_0p5()
                                            .bg(c(BG_PANEL))
                                            .hover(|s| s.border_color(c(ACCENT_BLUE)))
                                            .tooltip(tip("点击预览大图"))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.open_image_preview_for(slot, click_p.clone(), cx);
                                            }))
                                            .child(
                                                img(img_src)
                                                    .h_full()
                                                    .max_w(px(280.0))
                                                    .object_fit(ObjectFit::Contain)
                                                    .rounded_md(),
                                            )
                                    })),
                            )
                        }),
                )
                .into_any_element()
            }

            TimelineItem::Thought { id, text } => {
                let key = format!("{idx}-{id}");
                let expanded = self.expanded_thoughts.contains(&key);
                let toggle_key = key.clone();
                let preview = single_line_preview(
                    text.lines()
                        .find(|line| !line.trim().is_empty())
                        .unwrap_or(""),
                    88,
                );

                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .id(SharedString::from(format!("thought-{key}")))
                            .cursor_pointer()
                            .px_1()
                            .py_0p5()
                            .rounded_md()
                            .hover(|s| s.bg(c(BG_PANEL)))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                            .text_color(c(TEXT_MUTED))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if !this.expanded_thoughts.remove(&toggle_key) {
                                    this.expanded_thoughts.insert(toggle_key.clone());
                                }
                                let list_state = this.timeline_list_state_for(slot);
                                list_state.pause_following_tail();
                                list_state.remeasure_items(block_ix..block_ix + 1);
                                cx.notify();
                            }))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .child(icon(IconName::Sparkles, 12.0).text_color(c(TEXT_MUTED)))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .child(format!("已思考 · {preview}")),
                                    ),
                            )
                            .child(
                                icon(
                                    if expanded {
                                        IconName::ChevronDown
                                    } else {
                                        IconName::ChevronRight
                                    },
                                    12.0,
                                )
                                .text_color(c(TEXT_MUTED)),
                            ),
                    )
                    .when(expanded, |d| {
                        let tv_state = self.cached_timeline_text_view(
                            rctx,
                            format!("thought-body-{session_id}-{idx}"),
                            false,
                            text,
                            || plain_text_to_html(text),
                            cx,
                        );
                        d.child(
                            div()
                                .ml_1p5()
                                .pl_3()
                                .py_1()
                                .border_l_2()
                                .border_color(c(BORDER_STRONG))
                                .text_size(crate::theme::text_caption())
                                .line_height(crate::theme::lh_caption())
                                .text_color(c(TEXT_SECONDARY))
                                .child(TextView::new(&tv_state).selectable(true)),
                        )
                    })
                    .into_any_element()
            }

            TimelineItem::AssistantMessage { id, text, .. } => self.render_assistant_message(
                rctx,
                idx,
                id,
                text,
                speaker_header,
                allow_interactive_choices,
                is_streaming,
                cx,
            ),

            TimelineItem::ToolCall(tc) => {
                self.render_tool_card(slot, block_ix, idx, tc, cwd, cx)
                    .into_any_element()
            }

            TimelineItem::Permission {
                request,
                resolved_option,
            } => {
                let req_id = request.request_id.clone();
                let is_pending = resolved_option.is_none();
                let header_title = single_line_preview(
                    &format!(
                        "{} {}",
                        request.tool_call.name,
                        request.tool_call.title.as_deref().unwrap_or_default()
                    ),
                    180,
                );
                div()
                    .w_full()
                    .min_w_0()
                    .overflow_hidden()
                    .px_4()
                    .py_3()
                    .rounded(px(crate::theme::RADIUS_LG))
                    .bg(c(crate::theme::BG_FLOAT))
                    .border_1()
                    .border_color(if is_pending {
                        c(crate::theme::BORDER_FLOAT)
                    } else {
                        c(BORDER_SUBTLE)
                    })
                    .shadow(crate::ui::popover_shadow())
                    .flex()
                    .flex_col()
                    .gap_2p5()
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_3()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .gap_2p5()
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .size(px(8.0))
                                            .rounded_full()
                                            .bg(c(if is_pending {
                                                ACCENT_AMBER
                                            } else {
                                                ACCENT_GREEN
                                            })),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .flex()
                                            .flex_col()
                                            .gap(px(1.0))
                                            .child(
                                                div()
                                                    .truncate()
                                                    .text_size(crate::theme::text_ui())
                                                    .font_weight(gpui::FontWeight::MEDIUM)
                                                    .text_color(c(TEXT_PRIMARY))
                                                    .child(if is_pending {
                                                        "等待操作审批"
                                                    } else {
                                                        "审批已处理"
                                                    }),
                                            )
                                            .child(
                                                div()
                                                    .truncate()
                                                    .font_family(cx.theme().mono_font_family.clone())
                                                    .text_size(crate::theme::text_caption())
                                                    .text_color(c(TEXT_MUTED))
                                                    .child(header_title),
                                            ),
                                    ),
                            )
                            .when_some(resolved_option.clone(), |d, chosen| {
                                d.child(
                                    div()
                                        .flex_shrink_0()
                                        .px_2p5()
                                        .py(px(2.0))
                                        .rounded_full()
                                        .bg(c(crate::theme::ACCENT_GREEN_BG))
                                        .text_size(crate::theme::text_caption())
                                        .text_color(c(ACCENT_GREEN))
                                        .child(format!("已选择 · {chosen}")),
                                )
                            }),
                    )
                    .when_some(request.tool_call.raw_input.as_ref(), |d, inp| {
                        let summary = serde_json::to_string_pretty(inp).unwrap_or_default();
                        let tv_state = self.cached_timeline_text_view(
                            rctx,
                            format!("perm-input-body-{session_id}-{idx}"),
                            false,
                            &summary,
                            || plain_text_to_html(&summary),
                            cx,
                        );
                        d.child(
                            div()
                                .id(SharedString::from(format!("perm-input-{idx}")))
                                .w_full()
                                .min_w_0()
                                .max_h(px(220.0))
                                .overflow_y_scroll()
                                .px_3()
                                .py_2()
                                .rounded(px(crate::theme::RADIUS_MD))
                                .bg(c(crate::theme::EDITOR_BG))
                                .border_1()
                                .border_color(c(BORDER_SUBTLE))
                                .font_family(cx.theme().mono_font_family.clone())
                                .text_size(crate::theme::text_caption())
                                .line_height(crate::theme::lh_caption())
                                .text_color(c(TEXT_SECONDARY))
                                .child(TextView::new(&tv_state).selectable(true)),
                        )
                    })
                    .when(is_pending, |d| {
                        d.child(
                            div()
                                .flex()
                                .items_center()
                                .justify_end()
                                .gap_2()
                                .flex_wrap()
                                .children(request.options.iter().map(|opt| {
                                    let opt_id = opt.option_id.clone();
                                    let req_id_btn = req_id.clone();
                                    let is_deny = opt
                                        .kind
                                        .as_deref()
                                        .is_some_and(|k| k.contains("reject"))
                                        || opt.option_id.contains("deny");
                                    let button = action_button(SharedString::from(format!(
                                        "perm-{idx}-{}",
                                        opt.option_id
                                    )));
                                    let button = if is_deny {
                                        button.danger()
                                    } else {
                                        button.primary()
                                    };
                                    let perm_sid = session_id.to_owned();
                                    button
                                        .max_w_full()
                                        .label(opt.name.clone())
                                        .tooltip(opt.name.clone())
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.respond_permission_for_session(
                                                &perm_sid,
                                                req_id_btn.clone(),
                                                opt_id.clone(),
                                                cx,
                                            );
                                        }))
                                })),
                        )
                    })
                    .into_any_element()
            }

            TimelineItem::SystemNotice { level, message } => {
                let tv_state = self.cached_timeline_text_view(
                    rctx,
                    format!("notice-{session_id}-{idx}"),
                    false,
                    message,
                    || plain_text_to_html(message),
                    cx,
                );
                if matches!(level, NoticeLevel::Info) {
                    return div()
                        .w_full()
                        .py_1()
                        .flex()
                        .justify_center()
                        .child(
                            div()
                                .max_w_full()
                                .min_w_0()
                                .px_3p5()
                                .py_1()
                                .rounded_full()
                                .bg(c(crate::theme::BG_INPUT))
                                .border_1()
                                .border_color(c(BORDER_SUBTLE))
                                .text_size(crate::theme::text_caption())
                                .line_height(crate::theme::lh_caption())
                                .text_color(c(TEXT_MUTED))
                                .child(TextView::new(&tv_state).selectable(true)),
                        )
                        .into_any_element();
                }
                let (bg, border, icon_name, icon_color, text_color) = match level {
                    NoticeLevel::Warning => (
                        c(crate::theme::ACCENT_AMBER_BG),
                        c(crate::theme::ACCENT_AMBER_BORDER),
                        IconName::TriangleAlert,
                        c(ACCENT_AMBER),
                        c(TEXT_PRIMARY),
                    ),
                    NoticeLevel::Error => (
                        c(crate::theme::ACCENT_RED_BG),
                        c(crate::theme::ACCENT_RED_BORDER),
                        IconName::CircleAlert,
                        c(ACCENT_RED),
                        c(TEXT_PRIMARY),
                    ),
                    NoticeLevel::Info => unreachable!(),
                };
                div()
                    .w_full()
                    .flex()
                    .justify_start()
                    .child(
                        div()
                            .max_w_full()
                            .min_w_0()
                            .px_3()
                            .py_2()
                            .rounded(px(crate::theme::RADIUS_MD))
                            .bg(bg)
                            .border_1()
                            .border_color(border)
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                icon(icon_name, 14.0)
                                    .flex_shrink_0()
                                    .text_color(icon_color),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .text_size(crate::theme::text_caption())
                                    .line_height(crate::theme::lh_caption())
                                    .text_color(text_color)
                                    .child(TextView::new(&tv_state).selectable(true)),
                            ),
                    )
                    .into_any_element()
            }

            TimelineItem::AgentSwitched {
                from,
                to,
                inherited_turns,
            } => {
                let note = if *inherited_turns > 0 {
                    format!(
                        "已从 {} 切换至 {} · 下一条消息自动继承前序 {} 轮上下文",
                        from.name(),
                        to.name(),
                        inherited_turns
                    )
                } else {
                    format!("已从 {} 切换至 {}", from.name(), to.name())
                };
                div()
                    .w_full()
                    .py_2()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(div().flex_1().h(px(1.0)).bg(c(BORDER_SUBTLE)))
                    .child(
                        div()
                            .flex_shrink_0()
                            .px_2p5()
                            .py_1()
                            .rounded_full()
                            .bg(c(BG_PANEL))
                            .border_1()
                            .border_color(c(BORDER_SUBTLE))
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .child(crate::theme::agent_icon(*to, 12.0))
                            .child(
                                div()
                                    .text_size(crate::theme::text_caption())
                                    .text_color(c(TEXT_SECONDARY))
                                    .child(note),
                            ),
                    )
                    .child(div().flex_1().h(px(1.0)).bg(c(BORDER_SUBTLE)))
                    .into_any_element()
            }
            TimelineItem::RoleSwitched {
                from_role_name,
                to_role_name,
                ..
            } => {
                let note = match (from_role_name.as_deref(), to_role_name.as_deref()) {
                    (Some(from), Some(to)) => format!("角色已从「{from}」切换至「{to}」"),
                    (None, Some(to)) => format!("已切换角色为「{to}」"),
                    (Some(from), None) => format!("已取消角色「{from}」（恢复通用模式）"),
                    (None, None) => "已清除会话角色".to_owned(),
                };
                div()
                    .w_full()
                    .py_2()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(div().flex_1().h(px(1.0)).bg(c(BORDER_SUBTLE)))
                    .child(
                        div()
                            .flex_shrink_0()
                            .px_2p5()
                            .py_1()
                            .rounded_full()
                            .bg(c(BG_PANEL))
                            .border_1()
                            .border_color(c(BORDER_SUBTLE))
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .child(icon(IconName::Sparkles, 12.0).text_color(c(ACCENT_BLUE)))
                            .child(
                                div()
                                    .text_size(crate::theme::text_caption())
                                    .text_color(c(TEXT_SECONDARY))
                                    .child(note),
                            ),
                    )
                    .child(div().flex_1().h(px(1.0)).bg(c(BORDER_SUBTLE)))
                    .into_any_element()
            }
        }
    }

    /// Groups consecutive thought/tool activity items and auto-collapses any completed
    /// multi-step activity prefix (`>= 2` items, including alternating thought + tool calls)
    /// into a single expandable summary row, while keeping any currently running step visible.
    pub(crate) fn render_timeline_block<T: AsRef<TimelineItem>>(
        &self,
        rctx: TimelineBlockContext<'_>,
        timeline: &[T],
        block: &TimelineBlock,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match block {
            TimelineBlock::ActivityRun {
                block_start,
                block_end,
                collapsed_len,
                speaker_header,
            } => {
                let slice = &timeline[*block_start..*block_end];
                let mut rows: Vec<AnyElement> = Vec::new();
                if *collapsed_len >= 2 {
                    rows.push(
                        self.render_activity_group(
                            rctx,
                            *block_start,
                            &slice[..*collapsed_len],
                            cx,
                        )
                        .into_any_element(),
                    );
                }
                let tail_start = if *collapsed_len >= 2 {
                    *block_start + *collapsed_len
                } else {
                    *block_start
                };
                for (offset, item) in timeline[tail_start..*block_end].iter().enumerate() {
                    rows.push(
                        self.render_timeline_item(
                            rctx,
                            tail_start + offset,
                            item.as_ref(),
                            false,
                            false,
                            None,
                            cx,
                        )
                        .into_any_element(),
                    );
                }
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .when_some(*speaker_header, |col, kind| {
                        col.child(render_agent_speaker_header(kind))
                    })
                    .child(div().w_full().flex().flex_col().gap_0p5().children(rows))
                    .into_any_element()
            }
            TimelineBlock::SingleItem {
                idx,
                allow_interactive_choices,
                is_streaming,
                speaker_header,
            } => self
                .render_timeline_item(
                    rctx,
                    *idx,
                    timeline[*idx].as_ref(),
                    *allow_interactive_choices,
                    *is_streaming,
                    *speaker_header,
                    cx,
                )
                .into_any_element(),
        }
    }

    fn render_activity_group<T: AsRef<TimelineItem>>(
        &self,
        rctx: TimelineBlockContext<'_>,
        start_idx: usize,
        items: &[T],
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let slot = rctx.slot;
        let block_ix = rctx.block_ix;
        let group_key = format!("activity-grp-{}-{start_idx}", rctx.session_id);
        let expanded = self.expanded_tool_groups.contains(&group_key);
        let toggle_key = group_key.clone();
        let (heading, summary, has_failure) = summarize_activity_group(items);

        div()
            .w_full()
            .flex()
            .flex_col()
            .gap_1p5()
            .child(
                div()
                    .id(SharedString::from(group_key))
                    .h(px(30.0))
                    .overflow_hidden()
                    .px_2p5()
                    .rounded(px(crate::theme::RADIUS_MD))
                    .bg(c(crate::theme::BG_INPUT))
                    .border_1()
                    .border_color(c(BORDER_SUBTLE))
                    .cursor_pointer()
                    .hover(|s| {
                        s.bg(c(crate::theme::BG_CONTROL_HOVER))
                            .border_color(c(BORDER_STRONG))
                    })
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.expanded_tool_groups.remove(&toggle_key) {
                            this.expanded_tool_groups.insert(toggle_key.clone());
                        }
                        let list_state = this.timeline_list_state_for(slot);
                        list_state.pause_following_tail();
                        list_state.remeasure_items(block_ix..block_ix + 1);
                        cx.notify();
                    }))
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
                                    .w(px(7.0))
                                    .h(px(7.0))
                                    .rounded_full()
                                    .bg(c(if has_failure {
                                        ACCENT_AMBER
                                    } else {
                                        ACCENT_GREEN
                                    })),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(crate::theme::text_caption())
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(c(TEXT_PRIMARY))
                                    .child(heading),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .font_family(cx.theme().mono_font_family.clone())
                                    .text_size(crate::theme::text_caption())
                                    .text_color(c(TEXT_MUTED))
                                    .child(summary),
                            ),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap_1()
                            .text_size(crate::theme::text_caption())
                            .text_color(c(TEXT_MUTED))
                            .child(if expanded { "收起" } else { "展开" })
                            .child(
                                icon(
                                    if expanded {
                                        IconName::ChevronDown
                                    } else {
                                        IconName::ChevronRight
                                    },
                                    12.0,
                                )
                                .text_color(c(TEXT_MUTED)),
                            ),
                    ),
            )
            .when(expanded, |d| {
                d.child(
                    div()
                        .ml_3()
                        .pl_3p5()
                        .py_0p5()
                        .border_l_1()
                        .border_color(c(BORDER_STRONG))
                        .flex()
                        .flex_col()
                        .gap_1()
                        .children(items.iter().enumerate().map(|(offset, item)| {
                            self.render_timeline_item(
                                rctx,
                                start_idx + offset,
                                item.as_ref(),
                                false,
                                false,
                                None,
                                cx,
                            )
                                .into_any_element()
                        })),
                )
            })
    }

}

fn looks_like_has_image_ext(markdown: &str) -> bool {
    let bytes = markdown.as_bytes();
    bytes.iter().enumerate().any(|(i, &b)| {
        if b != b'.' {
            return false;
        }
        let rest = &bytes[i..];
        let matches_ext = |ext: &[u8]| {
            rest.len() >= ext.len() && rest[..ext.len()].eq_ignore_ascii_case(ext)
        };
        matches_ext(b".png")
            || matches_ext(b".jpg")
            || matches_ext(b".jpeg")
            || matches_ext(b".webp")
            || matches_ext(b".gif")
            || matches_ext(b".bmp")
            || matches_ext(b".svg")
    })
}

/// Extracts candidate inline image paths (`(display_path, host_path)`) from Markdown text
/// without touching the filesystem (existence checks run asynchronously off the UI thread).
pub(super) fn extract_candidate_image_paths(
    markdown: &str,
    cwd: &str,
    env: &aio_platform::ExecutionEnv,
) -> Vec<(String, std::path::PathBuf)> {
    if !looks_like_has_image_ext(markdown) {
        return Vec::new();
    }
    let mut found: Vec<(String, std::path::PathBuf)> = Vec::new();
    for token in markdown.split_whitespace() {
        // Also unwrap Markdown image/link syntax like `![alt](/path/to/img.png)` or `[img](file:///...)`.
        let inner = token
            .rsplit_once("](")
            .map(|(_, url)| url)
            .unwrap_or(token);
        let cleaned = inner.trim_matches(|ch: char| {
            matches!(ch, '(' | ')' | '[' | ']' | '"' | '\'' | '`' | ',' | ';' | '<' | '>')
        });
        let candidate = cleaned.strip_prefix("file://").unwrap_or(cleaned);
        if !is_image_path(candidate) {
            continue;
        }
        let full = if candidate.starts_with('/') || aio_platform::env::is_windows_host_path(candidate)
        {
            candidate.to_string()
        } else {
            format!("{}/{}", cwd.trim_end_matches('/'), candidate)
        };
        if !found.iter().any(|(existing, _)| existing == &full) {
            let host_path = env.to_host_path(&full);
            found.push((full, host_path));
        }
    }
    found
}

fn looks_like_has_ppt_ext(s: &str) -> bool {
    let bytes = s.as_bytes();
    bytes.windows(4).any(|w| {
        w[0] == b'.'
            && w[1].eq_ignore_ascii_case(&b'p')
            && w[2].eq_ignore_ascii_case(&b'p')
            && (w[3].eq_ignore_ascii_case(&b't') || w[3].eq_ignore_ascii_case(&b's'))
    })
}

pub(super) fn extract_candidate_ppt_paths(
    markdown: &str,
    cwd: &str,
    env: &aio_platform::ExecutionEnv,
) -> Vec<(String, std::path::PathBuf)> {
    if !looks_like_has_ppt_ext(markdown) {
        return Vec::new();
    }
    let mut found: Vec<(String, std::path::PathBuf)> = Vec::new();
    for raw_seg in markdown.split(|ch: char| {
        ch.is_whitespace()
            || matches!(
                ch,
                '`' | ','
                    | ';'
                    | '<'
                    | '>'
                    | '"'
                    | '\''
                    | '，'
                    | '。'
                    | '；'
                    | '：'
                    | '！'
                    | '？'
                    | '（'
                    | '）'
                    | '【'
                    | '】'
                    | '、'
            )
    }) {
        let inner = raw_seg
            .rsplit_once("](")
            .map(|(_, url)| url)
            .unwrap_or(raw_seg);
        let cleaned = inner.trim_matches(|ch: char| matches!(ch, '(' | ')' | '[' | ']'));
        let candidate = cleaned.strip_prefix("file://").unwrap_or(cleaned);
        if !aio_code::is_ppt_path_str(candidate) {
            continue;
        }
        let clean = candidate.split('#').next().unwrap_or(candidate);
        let full = if clean.starts_with('/') || aio_platform::env::is_windows_host_path(clean) {
            clean.to_string()
        } else {
            format!(
                "{}/{}",
                cwd.trim_end_matches('/'),
                clean.trim_start_matches("./")
            )
        };
        if !found.iter().any(|(existing, _)| existing == &full) {
            let host_path = env.to_host_path(&full);
            found.push((full, host_path));
        }
    }
    found
}


pub(super) fn collapsible_activity_prefix_len<T: AsRef<TimelineItem>>(items: &[T]) -> usize {
    items
        .iter()
        .position(|item| matches!(item.as_ref(), TimelineItem::ToolCall(tc) if tc.is_running()))
        .unwrap_or(items.len())
}

pub(super) fn summarize_activity_group<T: AsRef<TimelineItem>>(items: &[T]) -> (String, String, bool) {
    let mut thoughts = 0usize;
    let mut read = 0usize;
    let mut edit = 0usize;
    let mut cmd = 0usize;
    let mut search = 0usize;
    let mut other = 0usize;
    let mut failed = 0usize;
    for item in items {
        match item.as_ref() {
            TimelineItem::Thought { .. } => thoughts += 1,
            TimelineItem::ToolCall(tc) => {
                if tc.is_failed() {
                    failed += 1;
                }
                match human_tool_action(&tc.name) {
                    "读取" => read += 1,
                    "编辑" | "写入" => edit += 1,
                    "命令" => cmd += 1,
                    "搜索" => search += 1,
                    _ => other += 1,
                }
            }
            _ => {}
        }
    }
    let tool_count = read + edit + cmd + search + other;
    let heading = if tool_count > 0 {
        format!("执行过程 · {tool_count} 步")
    } else {
        format!("思考过程 · {thoughts} 段")
    };
    let mut parts = Vec::new();
    if thoughts > 0 && tool_count > 0 {
        parts.push(format!("思考 {thoughts}"));
    }
    if read > 0 {
        parts.push(format!("读取 {read}"));
    }
    if edit > 0 {
        parts.push(format!("修改 {edit}"));
    }
    if cmd > 0 {
        parts.push(format!("命令 {cmd}"));
    }
    if search > 0 {
        parts.push(format!("搜索 {search}"));
    }
    if other > 0 {
        parts.push(format!("其他 {other}"));
    }
    if failed > 0 {
        parts.push(format!("失败 {failed}"));
    }
    (heading, parts.join(" · "), failed > 0)
}

