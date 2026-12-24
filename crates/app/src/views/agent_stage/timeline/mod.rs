mod assistant;
mod choices;
pub(crate) use choices::InteractiveChoicePrompt;
#[cfg(test)]
pub(super) use choices::parse_interactive_choices;

use aio_workbench::{NoticeLevel, TimelineItem, is_image_path};
use gpui::{
    AnyElement, AppContext as _, Context, Entity, InteractiveElement, IntoElement, ObjectFit,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, StyledImage as _, div, img,
    prelude::FluentBuilder as _, px,
};
use gpui_component::button::ButtonVariants as _;
use gpui_component::text::{TextView, TextViewState};

use super::tools::human_tool_action;
use super::{plain_text_to_html, single_line_preview};
use crate::app_view::{AioApp, CachedTimelineTextView};
use crate::theme::{
    ACCENT_AMBER, ACCENT_BLUE, ACCENT_GREEN, ACCENT_RED, BG_CANVAS, BG_CARD, BG_HOVER, BG_PANEL,
    BORDER_STRONG, BORDER_SUBTLE, IconName, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY,
    action_button, c, icon, tip,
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
    },
    SingleItem {
        idx: usize,
        allow_interactive_choices: bool,
        is_streaming: bool,
    },
}

pub(super) fn build_timeline_blocks<T: AsRef<TimelineItem>>(
    timeline: &[T],
    is_running: bool,
) -> Vec<TimelineBlock> {
    let last_idx = timeline.len().checked_sub(1);
    let mut blocks = Vec::with_capacity(timeline.len());
    let mut i = 0;
    while i < timeline.len() {
        if matches!(
            timeline[i].as_ref(),
            TimelineItem::Thought { .. } | TimelineItem::ToolCall(_)
        ) {
            let block_start = i;
            while i < timeline.len()
                && matches!(
                    timeline[i].as_ref(),
                    TimelineItem::Thought { .. } | TimelineItem::ToolCall(_)
                )
            {
                i += 1;
            }
            let collapsed_len = collapsible_activity_prefix_len(&timeline[block_start..i]);
            blocks.push(TimelineBlock::ActivityRun {
                block_start,
                block_end: i,
                collapsed_len,
            });
        } else {
            blocks.push(TimelineBlock::SingleItem {
                idx: i,
                allow_interactive_choices: !is_running && last_idx == Some(i),
                is_streaming: is_running && last_idx == Some(i),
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
    pub cwd: &'a str,
    pub env: &'a aio_platform::ExecutionEnv,
}

impl AioApp {
    /// Returns a retained `TextViewState` for a virtualized timeline block so GPUI's `ListState`
    /// can check `is_parsing()` via `set_item_measurement_readiness`, keeping off-screen `> 4KB`
    /// replies provisional until background parsing completes instead of caching a 0px height.
    /// Compares `raw_key_text` against the cached text before invoking `build_rendered`, avoiding
    /// per-frame HTML/Markdown string allocations on cache hits.
    pub(super) fn cached_timeline_text_view(
        &self,
        rctx: TimelineBlockContext<'_>,
        key: String,
        is_markdown: bool,
        raw_text: &str,
        build_rendered: impl FnOnce() -> String,
        cx: &mut Context<Self>,
    ) -> Entity<TextViewState> {
        let slot = rctx.slot;
        let block_ix = rctx.block_ix;
        {
            let mut map = self.timeline_text_views_for(slot).borrow_mut();
            if let Some(entry) = map.get_mut(&block_ix)
                && entry.key == key
            {
                if entry.text != raw_text {
                    let rendered = build_rendered();
                    entry.state.update(cx, |state, cx| {
                        state.set_text(&rendered, cx);
                    });
                    entry.was_parsing.set(entry.state.read(cx).is_parsing());
                    entry.text.clear();
                    entry.text.push_str(raw_text);
                }
                return entry.state.clone();
            }
        }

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
                    .is_some_and(|e| e.state.entity_id() == tv.entity_id());
                let list_state = this.timeline_list_state_for(slot);
                if matches_slot && block_ix < list_state.item_count() {
                    list_state.remeasure_items(block_ix..block_ix + 1);
                    cx.notify();
                }
            }
        });
        self.timeline_text_views_for(slot).borrow_mut().insert(
            block_ix,
            CachedTimelineTextView {
                key,
                text: raw_text.to_owned(),
                state: state.clone(),
                was_parsing,
                _obs: obs,
            },
        );
        state
    }

    fn render_timeline_item(
        &self,
        rctx: TimelineBlockContext<'_>,
        idx: usize,
        item: &TimelineItem,
        allow_interactive_choices: bool,
        is_streaming: bool,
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
            } => div()
                .w_full()
                .flex()
                .justify_end()
                .child(
                    div()
                        .min_w_0()
                        .max_w(gpui::rems(42.0))
                        .px_4()
                        .py_2p5()
                        .rounded_2xl()
                        .bg(if crate::theme::is_light_theme() {
                            c(BG_HOVER)
                        } else {
                            c(BG_CARD)
                        })
                        .border_1()
                        .border_color(if crate::theme::is_light_theme() {
                            c(BG_HOVER)
                        } else {
                            c(BORDER_SUBTLE)
                        })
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
                                    .children(vault_refs.iter().map(|badge| {
                                        div()
                                            .px_2()
                                            .py(px(2.0))
                                            .rounded_md()
                                            .bg(c(crate::theme::ACCENT_AMBER_BG))
                                            .border_1()
                                            .border_color(c(crate::theme::ACCENT_AMBER_BORDER))
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .text_size(crate::theme::text_caption())
                                            .text_color(c(ACCENT_AMBER))
                                            .child(
                                                icon(IconName::Lock, 12.0)
                                                    .text_color(c(ACCENT_AMBER)),
                                            )
                                            .child(format!("已引用凭证 · {badge}"))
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
                                                this.open_image_preview(click_p.clone(), cx);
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
                .into_any_element(),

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
                        d.child(
                            div()
                                .ml_1p5()
                                .pl_3()
                                .py_1()
                                .border_l_2()
                                .border_color(c(BORDER_STRONG))
                                .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                                .text_color(c(TEXT_SECONDARY))
                                .child(
                                    TextView::html(
                                        SharedString::from(format!(
                                            "thought-body-{session_id}-{idx}"
                                        )),
                                        plain_text_to_html(text),
                                    )
                                    .selectable(true),
                                ),
                        )
                    })
                    .into_any_element()
            }

            TimelineItem::AssistantMessage {
                id,
                text,
                agent_kind,
            } => self.render_assistant_message(
                rctx,
                idx,
                id,
                text,
                *agent_kind,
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
                let header_title = single_line_preview(
                    &format!(
                        "等待审批 · {} {}",
                        request.tool_call.name,
                        request.tool_call.title.as_deref().unwrap_or_default()
                    ),
                    180,
                );
                div()
                    .w_full()
                    .min_w_0()
                    .overflow_hidden()
                    .p_3()
                    .rounded_lg()
                    .bg(c(BG_CARD))
                    .border_1()
                    .border_color(if resolved_option.is_some() {
                        c(BORDER_SUBTLE)
                    } else {
                        c(ACCENT_AMBER)
                    })
                    .flex()
                    .flex_col()
                    .gap_2()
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
                                    .truncate()
                                    .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(c(ACCENT_AMBER))
                                    .child(header_title),
                            )
                            .when_some(resolved_option.clone(), |d, chosen| {
                                d.child(
                                    div()
                                        .flex_shrink_0()
                                        .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                                        .text_color(c(ACCENT_GREEN))
                                        .child(format!("已处理: {chosen}")),
                                )
                            }),
                    )
                    .when_some(request.tool_call.raw_input.as_ref(), |d, inp| {
                        let summary = serde_json::to_string_pretty(inp).unwrap_or_default();
                        d.child(
                            div()
                                .id(SharedString::from(format!("perm-input-{idx}")))
                                .w_full()
                                .min_w_0()
                                .max_h(px(260.0))
                                .overflow_y_scroll()
                                .p_2()
                                .rounded_md()
                                .bg(c(BG_CANVAS))
                                .border_1()
                                .border_color(c(BORDER_SUBTLE))
                                .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                                .text_color(c(TEXT_SECONDARY))
                                .child(
                                    TextView::html(
                                        SharedString::from(format!(
                                            "perm-input-body-{session_id}-{idx}"
                                        )),
                                        plain_text_to_html(&summary),
                                    )
                                    .selectable(true),
                                ),
                        )
                    })
                    .when(resolved_option.is_none(), |d| {
                        d.child(
                            div()
                                .flex()
                                .items_center()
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
                                        "perm-{idx}-{}", opt.option_id
                                    )));
                                    let button = if is_deny {
                                        button.danger()
                                    } else {
                                        button.success()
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
                let (bg, border, icon_name, icon_color, text_color) = match level {
                    NoticeLevel::Info => (
                        c(BG_PANEL),
                        c(BORDER_SUBTLE),
                        IconName::Info,
                        c(ACCENT_BLUE),
                        c(TEXT_SECONDARY),
                    ),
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
                            .py_1p5()
                            .rounded_lg()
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
                                    .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                                    .text_color(text_color)
                                    .child(
                                        TextView::html(
                                            SharedString::from(format!(
                                                "notice-{session_id}-{idx}"
                                            )),
                                            plain_text_to_html(message),
                                        )
                                        .selectable(true),
                                    ),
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
                            cx,
                        )
                        .into_any_element(),
                    );
                }
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .children(rows)
                    .into_any_element()
            }
            TimelineBlock::SingleItem {
                idx,
                allow_interactive_choices,
                is_streaming,
            } => self
                .render_timeline_item(
                    rctx,
                    *idx,
                    timeline[*idx].as_ref(),
                    *allow_interactive_choices,
                    *is_streaming,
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
            .gap_1()
            .child(
                div()
                    .id(SharedString::from(group_key))
                    .h(px(28.0))
                    .overflow_hidden()
                    .px_2()
                    .rounded(px(crate::theme::RADIUS_MD))
                    .cursor_pointer()
                    .hover(|s| s.bg(c(BG_HOVER)))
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
                                    .w(px(6.0))
                                    .h(px(6.0))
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
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(c(TEXT_SECONDARY))
                                    .child(heading),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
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
                        .ml_2()
                        .pl_2p5()
                        .border_l_1()
                        .border_color(c(BORDER_SUBTLE))
                        .flex()
                        .flex_col()
                        .gap_0p5()
                        .children(items.iter().enumerate().map(|(offset, item)| {
                            self.render_timeline_item(
                                rctx,
                                start_idx + offset,
                                item.as_ref(),
                                false,
                                false,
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

pub(super) fn extract_existing_image_paths(
    markdown: &str,
    cwd: &str,
    env: &aio_platform::ExecutionEnv,
    exists_cache: &std::cell::RefCell<std::collections::HashMap<String, bool>>,
) -> Vec<String> {
    if !looks_like_has_image_ext(markdown) {
        return Vec::new();
    }
    let mut found = Vec::new();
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
        let host_path = env.to_host_path(&full);
        let cache_key = host_path.to_string_lossy().into_owned();
        let exists = {
            let mut cache = exists_cache.borrow_mut();
            if let Some(&cached) = cache.get(&cache_key) {
                cached
            } else {
                if cache.len() >= 512 {
                    cache.clear();
                }
                let ok = host_path.exists();
                cache.insert(cache_key, ok);
                ok
            }
        };
        if exists && !found.contains(&full) {
            found.push(full);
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

