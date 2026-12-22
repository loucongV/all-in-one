use aio_workbench::{NoticeLevel, SessionStatus, TimelineItem, is_image_path};
use gpui::{
    AnyElement, AppContext as _, Context, Entity, InteractiveElement, IntoElement, ObjectFit,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, StyledImage as _, div, img,
    prelude::FluentBuilder as _, px,
};
use gpui_component::button::ButtonVariants as _;
use gpui_component::text::{TextView, TextViewState};

use super::tools::human_tool_action;
use super::{plain_text_to_html, single_line_preview};
use crate::app_view::{AioApp, CachedReplyMeta, CachedTimelineTextView};
use crate::theme::{
    ACCENT_AMBER, ACCENT_BLUE, ACCENT_BLUE_BG, ACCENT_GREEN, ACCENT_GREEN_BG, ACCENT_RED,
    BG_CANVAS, BG_CARD, BG_HOVER, BG_PANEL, BORDER_STRONG, BORDER_SUBTLE, IconName, TEXT_MUTED,
    TEXT_PRIMARY, TEXT_SECONDARY, action_button, c, fs, icon, status_color, tip,
};

/// Lightweight descriptor for one virtualized row inside `gpui::list`.
/// Building the full `Vec<TimelineBlock>` takes microseconds without constructing off-screen
/// `TextView` or GPUI elements.
#[derive(Debug, Clone)]
pub(super) enum TimelineBlock {
    ActivityRun {
        block_start: usize,
        block_end: usize,
        collapsed_len: usize,
    },
    SingleItem {
        idx: usize,
        allow_interactive_choices: bool,
    },
    RunningStatus(String),
}

pub(super) fn build_timeline_blocks(
    timeline: &[TimelineItem],
    is_running: bool,
    running_status_text: Option<String>,
) -> Vec<TimelineBlock> {
    let last_idx = timeline.len().checked_sub(1);
    let mut blocks = Vec::with_capacity(timeline.len() + 1);
    let mut i = 0;
    while i < timeline.len() {
        if matches!(
            timeline[i],
            TimelineItem::Thought { .. } | TimelineItem::ToolCall(_)
        ) {
            let block_start = i;
            while i < timeline.len()
                && matches!(
                    timeline[i],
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
            });
            i += 1;
        }
    }
    if let Some(status_text) = running_status_text {
        blocks.push(TimelineBlock::RunningStatus(status_text));
    }
    blocks
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ChoiceOption {
    pub number: usize,
    pub label: String,
    pub recommended: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ChoiceQuestion {
    pub prompt: String,
    pub options: Vec<ChoiceOption>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct InteractiveChoicePrompt {
    pub preamble: String,
    pub questions: Vec<ChoiceQuestion>,
}

struct RawChoiceBlock {
    start_line: usize,
    end_line: usize,
    options: Vec<ChoiceOption>,
    has_bracket_style: bool,
    has_recommended: bool,
}

/// Detects single- or multi-question numbered multiple-choice prompts emitted by agents
/// (including `agy --acp`'s `ask_question` format: `- [1] (Recommended) ...`, `- [2] ...`,
/// `• [1] ...`, `1. ...`).
pub(super) fn parse_interactive_choices(text: &str) -> Option<InteractiveChoicePrompt> {
    let lines: Vec<&str> = text.lines().collect();
    if lines.len() < 2 {
        return None;
    }

    // Trim trailing blank lines.
    let mut end = lines.len();
    while end > 0 && lines[end - 1].trim().is_empty() {
        end -= 1;
    }
    if end < 2 {
        return None;
    }

    // Forward scan collecting every contiguous sequential `1..=N` option block.
    let mut blocks: Vec<RawChoiceBlock> = Vec::new();
    let mut i = 0;
    while i < end {
        let trimmed = lines[i].trim();
        if let Some((1, first_rest, first_bracket)) = parse_choice_line(trimmed) {
            let start_line = i;
            let mut options: Vec<ChoiceOption> = Vec::new();
            let mut has_bracket_style = first_bracket;
            let mut has_recommended = false;
            let mut cur_num: usize = 1;
            let mut cur_text = first_rest.to_owned();
            let mut cont_lines = 0usize;
            let mut last_opt_line = i;
            i += 1;

            while i < end {
                let t = lines[i].trim();
                if t.is_empty() {
                    // Allow a single blank line inside a loose Markdown list ONLY when the next
                    // non-empty line continues the sequential numbering (`cur_num + 1`).
                    let mut look = i + 1;
                    while look < end && lines[look].trim().is_empty() {
                        look += 1;
                    }
                    if look < end
                        && let Some((next_num, _, _)) = parse_choice_line(lines[look].trim())
                        && next_num == cur_num + 1
                    {
                        i = look;
                        continue;
                    }
                    break;
                }

                if let Some((num, rest, is_bracket)) = parse_choice_line(t) {
                    if num == cur_num + 1 && options.len() < 8 {
                        let (label, rec) = strip_recommended_tag(&cur_text);
                        if label.is_empty() {
                            options.clear();
                            break;
                        }
                        has_recommended |= rec;
                        options.push(ChoiceOption {
                            number: cur_num,
                            label,
                            recommended: rec,
                        });
                        has_bracket_style |= is_bracket;
                        cur_num = num;
                        cur_text = rest.to_owned();
                        cont_lines = 0;
                        last_opt_line = i;
                        i += 1;
                        continue;
                    }
                    break;
                }

                // Wrapped continuation line inside the current option (never swallow a question
                // heading ending with `?`/`？` or a line immediately preceding `[1]`).
                let next_starts_new_block = (i + 1..end)
                    .find(|&k| !lines[k].trim().is_empty())
                    .and_then(|k| parse_choice_line(lines[k].trim()))
                    .is_some_and(|(n, _, _)| n == 1);
                if cont_lines < 2
                    && !t.ends_with('?')
                    && !t.ends_with('？')
                    && !next_starts_new_block
                {
                    cur_text.push(' ');
                    cur_text.push_str(t);
                    cont_lines += 1;
                    last_opt_line = i;
                    i += 1;
                    continue;
                }
                break;
            }

            let (label, rec) = strip_recommended_tag(&cur_text);
            if !label.is_empty() {
                has_recommended |= rec;
                options.push(ChoiceOption {
                    number: cur_num,
                    label,
                    recommended: rec,
                });
            }

            if options.len() >= 2 && options.len() <= 8 {
                blocks.push(RawChoiceBlock {
                    start_line,
                    end_line: last_opt_line + 1,
                    options,
                    has_bracket_style,
                    has_recommended,
                });
                i = last_opt_line + 1;
                continue;
            }
        }
        i += 1;
    }

    // Must have at least one valid choice block, and the last block must reach the end of
    // non-empty content so numbered lists embedded mid-report are never hijacked.
    let last_end = blocks.last()?.end_line;
    if last_end < end {
        return None;
    }

    let mut preamble = String::new();
    let mut questions = Vec::with_capacity(blocks.len());
    let mut prev_end = 0usize;

    for (idx, block) in blocks.into_iter().enumerate() {
        let header_slice = &lines[prev_end..block.start_line];
        let (block_preamble, prompt) = if idx == 0 {
            split_preamble_and_question(header_slice)
        } else {
            (String::new(), header_slice.join("\n").trim().to_owned())
        };
        if idx == 0 {
            preamble = block_preamble;
        }
        if prompt.is_empty() {
            return None;
        }

        // For plain `1. ...` lists (without `[1]` brackets or `(Recommended)`), require explicit
        // choice cues so ordinary numbered reports stay plain Markdown.
        let cue_source = if idx == 0 && !preamble.is_empty() {
            format!("{preamble}\n{prompt}")
        } else {
            prompt.clone()
        };
        let asks_choice = cue_source.contains('？')
            || cue_source.contains('?')
            || cue_source.contains("请确认")
            || cue_source.contains("请选择")
            || cue_source.contains("选 Other")
            || cue_source.contains("希望")
            || cue_source.contains("哪一种")
            || cue_source.contains("哪个");

        if !block.has_bracket_style && !block.has_recommended && !asks_choice {
            return None;
        }

        questions.push(ChoiceQuestion {
            prompt,
            options: block.options,
        });
        prev_end = block.end_line;
    }

    if questions.is_empty() {
        return None;
    }

    Some(InteractiveChoicePrompt {
        preamble,
        questions,
    })
}

/// Splits leading lines before the first option block into `(optional_preamble, question_prompt)`.
fn split_preamble_and_question(lines: &[&str]) -> (String, String) {
    let mut end = lines.len();
    while end > 0 && lines[end - 1].trim().is_empty() {
        end -= 1;
    }
    if end == 0 {
        return (String::new(), String::new());
    }
    let mut q_start = end;
    while q_start > 0 && !lines[q_start - 1].trim().is_empty() {
        q_start -= 1;
    }
    let prompt = lines[q_start..end].join("\n").trim().to_owned();
    let preamble = lines[..q_start].join("\n").trim().to_owned();
    (preamble, prompt)
}

fn parse_choice_line(trimmed: &str) -> Option<(usize, &str, bool)> {
    // Strip optional Markdown bullet prefix (`- `, `* `, `• `).
    let s = trimmed
        .strip_prefix("- ")
        .or_else(|| trimmed.strip_prefix("* "))
        .or_else(|| trimmed.strip_prefix("• "))
        .unwrap_or(trimmed)
        .trim_start();

    // Bracket style: `[1] ...` (exact `agy --acp` ask_question output)
    if let Some(after_open) = s.strip_prefix('[')
        && let Some((num_str, rest)) = after_open.split_once(']')
        && let Ok(num) = num_str.trim().parse::<usize>()
    {
        let body = rest.trim();
        if !body.is_empty() {
            return Some((num, body, true));
        }
    }

    // Plain numbered style: `1. ...` or `1) ...`
    let digit_len = s.bytes().take_while(u8::is_ascii_digit).count();
    if digit_len > 0 && digit_len <= 2 {
        let num = s[..digit_len].parse::<usize>().ok()?;
        let rest = &s[digit_len..];
        if let Some(body) = rest.strip_prefix(". ").or_else(|| rest.strip_prefix(") ")) {
            let body = body.trim();
            if !body.is_empty() {
                return Some((num, body, false));
            }
        }
    }

    None
}

fn strip_recommended_tag(raw: &str) -> (String, bool) {
    let trimmed = raw.trim();
    for tag in [
        "(Recommended)",
        "（Recommended）",
        "(推荐)",
        "（推荐）",
        "[Recommended]",
        "[推荐]",
    ] {
        if let Some(rest) = trimmed.strip_prefix(tag) {
            return (rest.trim().to_owned(), true);
        }
        if let Some(rest) = trimmed.strip_suffix(tag) {
            return (rest.trim().to_owned(), true);
        }
    }
    (trimmed.to_owned(), false)
}

/// Shared context passed while rendering a virtualized timeline block so click handlers
/// can re-measure only the affected block without resetting the list's scroll anchor.
#[derive(Clone, Copy)]
pub(super) struct TimelineBlockContext<'a> {
    pub block_ix: usize,
    pub session_id: &'a str,
    pub cwd: &'a str,
    pub status: SessionStatus,
}

impl AioApp {
    /// Returns a retained `TextViewState` for a virtualized timeline block so GPUI's `ListState`
    /// can check `is_parsing()` via `set_item_measurement_readiness`, keeping off-screen `> 4KB`
    /// replies provisional until background parsing completes instead of caching a 0px height.
    fn cached_timeline_text_view(
        &self,
        block_ix: usize,
        key: String,
        is_markdown: bool,
        text: String,
        cx: &mut Context<Self>,
    ) -> Entity<TextViewState> {
        {
            let mut map = self.timeline_text_views.borrow_mut();
            if let Some(entry) = map.get_mut(&block_ix)
                && entry.key == key
            {
                if entry.text != text {
                    let next_text = text.clone();
                    entry.state.update(cx, |state, cx| {
                        state.set_text(&next_text, cx);
                    });
                    entry.was_parsing.set(entry.state.read(cx).is_parsing());
                    entry.text = text;
                }
                return entry.state.clone();
            }
        }

        let initial_text = text.clone();
        let state = cx.new(move |cx| {
            if is_markdown {
                TextViewState::markdown(&initial_text, cx)
            } else {
                TextViewState::html(&initial_text, cx)
            }
        });
        let was_parsing = std::rc::Rc::new(std::cell::Cell::new(state.read(cx).is_parsing()));
        let was_parsing_obs = std::rc::Rc::clone(&was_parsing);
        let obs = cx.observe(&state, move |this, tv, cx| {
            let parsing = tv.read(cx).is_parsing();
            if was_parsing_obs.replace(parsing) && !parsing {
                let matches_slot = this
                    .timeline_text_views
                    .borrow()
                    .get(&block_ix)
                    .is_some_and(|e| e.state.entity_id() == tv.entity_id());
                if matches_slot && block_ix < this.timeline_list_state.item_count() {
                    this.timeline_list_state
                        .remeasure_items(block_ix..block_ix + 1);
                    cx.notify();
                }
            }
        });
        self.timeline_text_views.borrow_mut().insert(
            block_ix,
            CachedTimelineTextView {
                key,
                text,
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
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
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
                        .bg(c(BG_CARD))
                        .border_1()
                        .border_color(c(BORDER_SUBTLE))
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
                                            .border_color(c(0x4A3A18))
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .text_size(crate::theme::fs(11.0))
                                            .text_color(c(ACCENT_AMBER))
                                            .child(
                                                icon(IconName::Lock, 11.0)
                                                    .text_color(c(ACCENT_AMBER)),
                                            )
                                            .child(format!("已引用凭证 · {badge}"))
                                    })),
                            )
                        })
                        .when(!text.is_empty(), |d| {
                            let tv_state = self.cached_timeline_text_view(
                                block_ix,
                                format!("user-msg-{session_id}-{idx}"),
                                false,
                                plain_text_to_html(text),
                                cx,
                            );
                            d.child(
                                div()
                                    .min_w_0()
                                    .text_sm()
                                    .text_color(c(TEXT_PRIMARY))
                                    .child(TextView::new(&tv_state).selectable(true)),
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
                                        let img_src = self.resolve_attachment_host_path(p);
                                        // Fixed thumbnail height keeps ListState's cached block
                                        // height identical before and after async image decode.
                                        div()
                                            .id(SharedString::from(format!(
                                                "user-msg-img-{idx}-{img_i}"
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
                            .text_xs()
                            .text_color(c(TEXT_MUTED))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if !this.expanded_thoughts.remove(&toggle_key) {
                                    this.expanded_thoughts.insert(toggle_key.clone());
                                }
                                this.timeline_list_state.pause_following_tail();
                                this.timeline_list_state
                                    .remeasure_items(block_ix..block_ix + 1);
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
                                    13.0,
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
                                .text_xs()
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
            } => {
                let env = self.current_project_env();
                let (inline_images, shell_blocks, cached_markdown) = {
                    let mut cache = self.assistant_reply_cache.borrow_mut();
                    if let Some(hit) = cache.get(id)
                        && hit.text_len == text.len()
                    {
                        (
                            hit.inline_images.clone(),
                            hit.shell_blocks.clone(),
                            hit.normalized_markdown.clone(),
                        )
                    } else {
                        if cache.len() >= 512 {
                            cache.clear();
                        }
                        let imgs = extract_existing_image_paths(
                            text,
                            cwd,
                            &env,
                            &self.inline_image_exists,
                        );
                        let shells = crate::views::terminal::shell_blocks(text);
                        let normalized =
                            crate::views::markdown::normalize_cjk_markdown_emphasis(text.as_str());
                        cache.insert(
                            id.clone(),
                            CachedReplyMeta {
                                text_len: text.len(),
                                inline_images: imgs.clone(),
                                shell_blocks: shells.clone(),
                                normalized_markdown: normalized.clone(),
                            },
                        );
                        (imgs, shells, normalized)
                    }
                };
                let weak_app = cx.entity().downgrade();
                let copy_key = format!("msg-{idx}");
                let is_copied = self.copied_key.as_deref() == Some(copy_key.as_str());
                let copy_text = text.clone();
                let copy_key_click = copy_key.clone();
                let interactive_prompt = allow_interactive_choices
                    .then(|| parse_interactive_choices(text))
                    .flatten();
                let markdown_body = match interactive_prompt.as_ref() {
                    Some(prompt) if prompt.questions.len() == 1 => {
                        let combined = if prompt.preamble.is_empty() {
                            prompt.questions[0].prompt.clone()
                        } else {
                            format!("{}\n\n{}", prompt.preamble, prompt.questions[0].prompt)
                        };
                        crate::views::markdown::normalize_cjk_markdown_emphasis(&combined)
                    }
                    Some(prompt) => {
                        crate::views::markdown::normalize_cjk_markdown_emphasis(&prompt.preamble)
                    }
                    None => cached_markdown,
                };
                let choice_key = format!("{session_id}:{idx}");

                // Clean borderless editorial column directly on canvas
                div()
                    .w_full()
                    .px_1()
                    .py_0p5()
                    .flex()
                    .flex_col()
                    .gap_2p5()
                    .when_some(*agent_kind, |col, kind| {
                        col.child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .child(crate::theme::agent_icon(kind, 12.0))
                                .child(
                                    div()
                                        .text_size(crate::theme::fs(10.5))
                                        .font_weight(gpui::FontWeight::MEDIUM)
                                        .text_color(c(TEXT_MUTED))
                                        .child(kind.name()),
                                ),
                        )
                    })
                    .when(!markdown_body.trim().is_empty(), |d| {
                        let tv_state = self.cached_timeline_text_view(
                            block_ix,
                            format!("md-{session_id}-{idx}"),
                            true,
                            markdown_body,
                            cx,
                        );
                        d.child(
                            TextView::new(&tv_state)
                                .selectable(true)
                                .on_link_click(move |href, _ev, window, cx| {
                                    let target = href.to_string();
                                    if target.starts_with("http://")
                                        || target.starts_with("https://")
                                    {
                                        cx.open_url(&target);
                                        return;
                                    }
                                    if let Some(app) = weak_app.upgrade() {
                                        app.update(cx, |this, cx| {
                                            this.open_preview(target, false, window, cx);
                                        });
                                    }
                                }),
                        )
                    })
                    .when_some(interactive_prompt, |d, mut prompt| {
                        if prompt.questions.len() == 1 {
                            let Some(q) = prompt.questions.pop() else {
                                return d;
                            };
                            d.child(
                                div()
                                    .w_full()
                                    .flex()
                                    .flex_col()
                                    .gap_1p5()
                                    .children(q.options.into_iter().map(|opt| {
                                        let reply = format!("[{}] {}", opt.number, opt.label);
                                        let rec = opt.recommended;
                                        div()
                                            .id(SharedString::from(format!(
                                                "choice-opt-{session_id}-{idx}-{}",
                                                opt.number
                                            )))
                                            .w_full()
                                            .px_3()
                                            .py_2()
                                            .rounded_lg()
                                            .cursor_pointer()
                                            .bg(if rec { c(ACCENT_BLUE_BG) } else { c(BG_CARD) })
                                            .border_1()
                                            .border_color(if rec {
                                                c(ACCENT_BLUE)
                                            } else {
                                                c(BORDER_STRONG)
                                            })
                                            .hover(|s| {
                                                s.bg(if rec {
                                                    c(0x1D3354)
                                                } else {
                                                    c(BG_HOVER)
                                                })
                                                .border_color(c(ACCENT_BLUE))
                                            })
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .gap_2()
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.submit_quick_choice(reply.clone(), cx);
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
                                                            .w(px(20.0))
                                                            .h(px(20.0))
                                                            .flex_shrink_0()
                                                            .rounded_md()
                                                            .bg(if rec {
                                                                c(ACCENT_BLUE)
                                                            } else {
                                                                c(BG_PANEL)
                                                            })
                                                            .border_1()
                                                            .border_color(if rec {
                                                                c(ACCENT_BLUE)
                                                            } else {
                                                                c(BORDER_SUBTLE)
                                                            })
                                                            .flex()
                                                            .items_center()
                                                            .justify_center()
                                                            .text_size(fs(11.0))
                                                            .font_weight(
                                                                gpui::FontWeight::SEMIBOLD,
                                                            )
                                                            .text_color(if rec {
                                                                c(0xFFFFFF)
                                                            } else {
                                                                c(TEXT_SECONDARY)
                                                            })
                                                            .child(opt.number.to_string()),
                                                    )
                                                    .when(rec, |b| {
                                                        b.child(
                                                            div()
                                                                .px_1p5()
                                                                .py(px(1.0))
                                                                .rounded_sm()
                                                                .flex_shrink_0()
                                                                .bg(c(ACCENT_GREEN_BG))
                                                                .text_size(fs(10.5))
                                                                .font_weight(
                                                                    gpui::FontWeight::MEDIUM,
                                                                )
                                                                .text_color(c(ACCENT_GREEN))
                                                                .child("推荐"),
                                                        )
                                                    })
                                                    .child(
                                                        div()
                                                            .flex_1()
                                                            .min_w_0()
                                                            .text_size(fs(13.0))
                                                            .text_color(c(TEXT_PRIMARY))
                                                            .child(opt.label),
                                                    ),
                                            )
                                            .child(
                                                icon(IconName::ArrowRight, 13.0)
                                                    .text_color(c(TEXT_MUTED)),
                                            )
                                    }))
                                    .child(
                                        div()
                                            .id(SharedString::from(format!(
                                                "choice-other-{session_id}-{idx}"
                                            )))
                                            .px_3()
                                            .py_1p5()
                                            .rounded_lg()
                                            .cursor_pointer()
                                            .bg(c(BG_PANEL))
                                            .border_1()
                                            .border_color(c(BORDER_SUBTLE))
                                            .hover(|s| {
                                                s.bg(c(BG_CARD)).border_color(c(BORDER_STRONG))
                                            })
                                            .flex()
                                            .items_center()
                                            .gap_2()
                                            .text_size(fs(12.0))
                                            .text_color(c(TEXT_SECONDARY))
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.focus_composer(window, cx);
                                            }))
                                            .child(
                                                icon(IconName::PenLine, 12.5)
                                                    .text_color(c(TEXT_MUTED)),
                                            )
                                            .child("其他（在下方输入框自定义回复）"),
                                    ),
                            )
                        } else {
                            // Multi-question prompt: select per question, then submit all answers together.
                            let total_q = prompt.questions.len();
                            let selections = self
                                .pending_choice_selections
                                .get(&choice_key)
                                .cloned()
                                .unwrap_or_else(|| vec![None; total_q]);
                            let answered_count = (0..total_q)
                                .filter(|&qi| selections.get(qi).copied().flatten().is_some())
                                .count();
                            let all_answered = answered_count == total_q;
                            let recommended_nums: Vec<Option<usize>> = prompt
                                .questions
                                .iter()
                                .map(|q| {
                                    q.options
                                        .iter()
                                        .find(|o| o.recommended)
                                        .map(|o| o.number)
                                })
                                .collect();
                            let has_any_rec = recommended_nums.iter().any(Option::is_some);
                            let submit_payload: Vec<(String, Vec<(usize, String)>)> = prompt
                                .questions
                                .iter()
                                .map(|q| {
                                    (
                                        q.prompt.clone(),
                                        q.options
                                            .iter()
                                            .map(|o| (o.number, o.label.clone()))
                                            .collect(),
                                    )
                                })
                                .collect();
                            let key_rec = choice_key.clone();
                            let key_submit = choice_key.clone();

                            d.child(
                                div()
                                    .w_full()
                                    .flex()
                                    .flex_col()
                                    .gap_2p5()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .gap_2()
                                            .child(
                                                div()
                                                    .text_size(fs(12.0))
                                                    .text_color(c(TEXT_MUTED))
                                                    .child(format!(
                                                        "共 {total_q} 个问题，请逐题选择后统一提交（已选 {answered_count}/{total_q}）"
                                                    )),
                                            )
                                            .when(has_any_rec, |row| {
                                                let recs = recommended_nums.clone();
                                                row.child(
                                                    div()
                                                        .id(SharedString::from(format!(
                                                            "choice-rec-all-{session_id}-{idx}"
                                                        )))
                                                        .px_2p5()
                                                        .py(px(3.0))
                                                        .rounded_md()
                                                        .cursor_pointer()
                                                        .bg(c(ACCENT_GREEN_BG))
                                                        .border_1()
                                                        .border_color(c(0x1E4B32))
                                                        .hover(|s| s.border_color(c(ACCENT_GREEN)))
                                                        .text_size(fs(11.5))
                                                        .font_weight(gpui::FontWeight::MEDIUM)
                                                        .text_color(c(ACCENT_GREEN))
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                this.select_all_recommended_choices(
                                                                    key_rec.clone(),
                                                                    recs.clone(),
                                                                    cx,
                                                                );
                                                            },
                                                        ))
                                                        .child("一键选全部推荐"),
                                                )
                                            }),
                                    )
                                    .children(prompt.questions.into_iter().enumerate().map(
                                        |(q_idx, q)| {
                                            let chosen =
                                                selections.get(q_idx).copied().flatten();
                                            let key_q = choice_key.clone();
                                            div()
                                                .w_full()
                                                .p_3()
                                                .rounded_xl()
                                                .bg(c(BG_PANEL))
                                                .border_1()
                                                .border_color(if chosen.is_some() {
                                                    c(0x2B4D7E)
                                                } else {
                                                    c(BORDER_SUBTLE)
                                                })
                                                .flex()
                                                .flex_col()
                                                .gap_2()
                                                .child(
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .gap_2()
                                                        .child(
                                                            div()
                                                                .px_1p5()
                                                                .py(px(1.5))
                                                                .rounded_sm()
                                                                .flex_shrink_0()
                                                                .bg(if chosen.is_some() {
                                                                    c(ACCENT_GREEN_BG)
                                                                } else {
                                                                    c(BG_CARD)
                                                                })
                                                                .border_1()
                                                                .border_color(if chosen.is_some() {
                                                                    c(0x1E4B32)
                                                                } else {
                                                                    c(BORDER_STRONG)
                                                                })
                                                                .text_size(fs(10.5))
                                                                .font_weight(
                                                                    gpui::FontWeight::SEMIBOLD,
                                                                )
                                                                .text_color(if chosen.is_some() {
                                                                    c(ACCENT_GREEN)
                                                                } else {
                                                                    c(TEXT_SECONDARY)
                                                                })
                                                                .child(format!(
                                                                    "Q{}",
                                                                    q_idx + 1
                                                                )),
                                                        )
                                                        .child(
                                                            div()
                                                                .flex_1()
                                                                .min_w_0()
                                                                .text_size(fs(13.0))
                                                                .font_weight(
                                                                    gpui::FontWeight::MEDIUM,
                                                                )
                                                                .text_color(c(TEXT_PRIMARY))
                                                                .child(q.prompt),
                                                        ),
                                                )
                                                .child(
                                                    div()
                                                        .flex()
                                                        .flex_col()
                                                        .gap_1p5()
                                                        .children(q.options.into_iter().map(
                                                            |opt| {
                                                                let is_sel =
                                                                    chosen == Some(opt.number);
                                                                let rec = opt.recommended;
                                                                let opt_num = opt.number;
                                                                let key_opt = key_q.clone();
                                                                div()
                                                                    .id(SharedString::from(
                                                                        format!(
                                                                            "mq-{session_id}-{idx}-{q_idx}-{opt_num}"
                                                                        ),
                                                                    ))
                                                                    .w_full()
                                                                    .px_3()
                                                                    .py_2()
                                                                    .rounded_lg()
                                                                    .cursor_pointer()
                                                                    .bg(if is_sel {
                                                                        c(ACCENT_BLUE_BG)
                                                                    } else {
                                                                        c(BG_CARD)
                                                                    })
                                                                    .border_1()
                                                                    .border_color(if is_sel {
                                                                        c(ACCENT_BLUE)
                                                                    } else {
                                                                        c(BORDER_SUBTLE)
                                                                    })
                                                                    .hover(|s| {
                                                                        s.bg(if is_sel {
                                                                            c(0x1D3354)
                                                                        } else {
                                                                            c(BG_HOVER)
                                                                        })
                                                                        .border_color(c(
                                                                            ACCENT_BLUE,
                                                                        ))
                                                                    })
                                                                    .flex()
                                                                    .items_center()
                                                                    .justify_between()
                                                                    .gap_2()
                                                                    .on_click(cx.listener(
                                                                        move |this, _, _, cx| {
                                                                            this.select_multi_choice_option(
                                                                                key_opt.clone(),
                                                                                total_q,
                                                                                q_idx,
                                                                                opt_num,
                                                                                cx,
                                                                            );
                                                                        },
                                                                    ))
                                                                    .child(
                                                                        div()
                                                                            .flex_1()
                                                                            .min_w_0()
                                                                            .flex()
                                                                            .items_center()
                                                                            .gap_2()
                                                                            .child(
                                                                                div()
                                                                                    .w(px(20.0))
                                                                                    .h(px(20.0))
                                                                                    .flex_shrink_0()
                                                                                    .rounded_md()
                                                                                    .bg(if is_sel {
                                                                                        c(ACCENT_BLUE)
                                                                                    } else {
                                                                                        c(BG_PANEL)
                                                                                    })
                                                                                    .border_1()
                                                                                    .border_color(
                                                                                        if is_sel {
                                                                                            c(ACCENT_BLUE)
                                                                                        } else {
                                                                                            c(BORDER_SUBTLE)
                                                                                        },
                                                                                    )
                                                                                    .flex()
                                                                                    .items_center()
                                                                                    .justify_center()
                                                                                    .text_size(fs(11.0))
                                                                                    .font_weight(
                                                                                        gpui::FontWeight::SEMIBOLD,
                                                                                    )
                                                                                    .text_color(
                                                                                        if is_sel {
                                                                                            c(0xFFFFFF)
                                                                                        } else {
                                                                                            c(TEXT_SECONDARY)
                                                                                        },
                                                                                    )
                                                                                    .child(
                                                                                        opt_num
                                                                                            .to_string(),
                                                                                    ),
                                                                            )
                                                                            .when(rec, |b| {
                                                                                b.child(
                                                                                    div()
                                                                                        .px_1p5()
                                                                                        .py(px(1.0))
                                                                                        .rounded_sm()
                                                                                        .flex_shrink_0()
                                                                                        .bg(c(ACCENT_GREEN_BG))
                                                                                        .text_size(fs(10.5))
                                                                                        .font_weight(
                                                                                            gpui::FontWeight::MEDIUM,
                                                                                        )
                                                                                        .text_color(c(ACCENT_GREEN))
                                                                                        .child("推荐"),
                                                                                )
                                                                            })
                                                                            .child(
                                                                                div()
                                                                                    .flex_1()
                                                                                    .min_w_0()
                                                                                    .text_size(fs(12.5))
                                                                                    .text_color(c(
                                                                                        TEXT_PRIMARY,
                                                                                    ))
                                                                                    .child(
                                                                                        opt.label,
                                                                                    ),
                                                                            ),
                                                                    )
                                                                    .when(is_sel, |row| {
                                                                        row.child(
                                                                            icon(
                                                                                IconName::Check,
                                                                                13.5,
                                                                            )
                                                                            .text_color(c(
                                                                                ACCENT_BLUE,
                                                                            )),
                                                                        )
                                                                    })
                                                            },
                                                        )),
                                                )
                                        },
                                    ))
                                    .child(
                                        div()
                                            .pt_1()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .gap_2()
                                            .child(
                                                div()
                                                    .id(SharedString::from(format!(
                                                        "choice-other-{session_id}-{idx}"
                                                    )))
                                                    .px_3()
                                                    .py_1p5()
                                                    .rounded_lg()
                                                    .cursor_pointer()
                                                    .bg(c(BG_PANEL))
                                                    .border_1()
                                                    .border_color(c(BORDER_SUBTLE))
                                                    .hover(|s| {
                                                        s.bg(c(BG_CARD))
                                                            .border_color(c(BORDER_STRONG))
                                                    })
                                                    .flex()
                                                    .items_center()
                                                    .gap_1p5()
                                                    .text_size(fs(12.0))
                                                    .text_color(c(TEXT_SECONDARY))
                                                    .on_click(cx.listener(
                                                        |this, _, window, cx| {
                                                            this.focus_composer(window, cx);
                                                        },
                                                    ))
                                                    .child(
                                                        icon(IconName::PenLine, 12.5)
                                                            .text_color(c(TEXT_MUTED)),
                                                    )
                                                    .child("自定义回复"),
                                            )
                                            .child(
                                                div()
                                                    .id(SharedString::from(format!(
                                                        "choice-submit-all-{session_id}-{idx}"
                                                    )))
                                                    .px_4()
                                                    .py_1p5()
                                                    .rounded_lg()
                                                    .cursor_pointer()
                                                    .bg(if all_answered {
                                                        c(ACCENT_BLUE)
                                                    } else {
                                                        c(BG_CARD)
                                                    })
                                                    .border_1()
                                                    .border_color(if all_answered {
                                                        c(ACCENT_BLUE)
                                                    } else {
                                                        c(BORDER_STRONG)
                                                    })
                                                    .hover(|s| {
                                                        s.bg(if all_answered {
                                                            c(0x2563EB)
                                                        } else {
                                                            c(BG_HOVER)
                                                        })
                                                    })
                                                    .flex()
                                                    .items_center()
                                                    .gap_1p5()
                                                    .text_size(fs(12.5))
                                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                                    .text_color(if all_answered {
                                                        c(0xFFFFFF)
                                                    } else {
                                                        c(TEXT_MUTED)
                                                    })
                                                    .on_click(cx.listener(
                                                        move |this, _, _, cx| {
                                                            this.submit_multi_choice_answers(
                                                                &key_submit,
                                                                &submit_payload,
                                                                cx,
                                                            );
                                                        },
                                                    ))
                                                    .child(format!(
                                                        "提交全部选择 ({answered_count}/{total_q})"
                                                    ))
                                                    .child(icon(IconName::ArrowRight, 13.0)),
                                            ),
                                    ),
                            )
                        }
                    })
                    .when(!inline_images.is_empty(), |d| {
                        d.child(
                            div()
                                .flex()
                                .flex_wrap()
                                .gap_2()
                                .pt_1()
                                .children(inline_images.into_iter().enumerate().map(|(i, p)| {
                                    let click_p = p.clone();
                                    let img_src = self.resolve_attachment_host_path(&p);
                                    // Fixed thumbnail height prevents async image decode from
                                    // shifting cached ListState block heights while scrolling.
                                    div()
                                        .id(SharedString::from(format!("inline-img-{idx}-{i}")))
                                        .h(px(180.0))
                                        .cursor_pointer()
                                        .rounded_lg()
                                        .border_1()
                                        .border_color(c(BORDER_SUBTLE))
                                        .p_1()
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
                                                .max_w(px(360.0))
                                                .object_fit(ObjectFit::Contain)
                                                .rounded_md(),
                                        )
                                })),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .when(!shell_blocks.is_empty(), |d| {
                                d.child(self.command_to_terminal(idx, shell_blocks, cx))
                            })
                            .child(
                                div()
                                    .id(SharedString::from(format!("copy-btn-{idx}")))
                                    .px_1p5()
                                    .py_0p5()
                                    .rounded_sm()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(c(BG_CARD)))
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .text_size(crate::theme::fs(11.0))
                                    .text_color(if is_copied {
                                        c(ACCENT_GREEN)
                                    } else {
                                        c(TEXT_MUTED)
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.copy_text_with_feedback(
                                            copy_key_click.clone(),
                                            copy_text.clone(),
                                            None,
                                            cx,
                                        );
                                    }))
                                    .child(
                                        icon(
                                            if is_copied {
                                                IconName::Check
                                            } else {
                                                IconName::Copy
                                            },
                                            11.0,
                                        )
                                        .text_color(if is_copied {
                                            c(ACCENT_GREEN)
                                        } else {
                                            c(TEXT_MUTED)
                                        }),
                                    )
                                    .child(if is_copied { "已复制" } else { "复制" }),
                            ),
                    )
                    .into_any_element()
            }

            TimelineItem::ToolCall(tc) => {
                self.render_tool_card(block_ix, idx, tc, cwd, cx)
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
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(c(ACCENT_AMBER))
                                    .child(header_title),
                            )
                            .when_some(resolved_option.clone(), |d, chosen| {
                                d.child(
                                    div()
                                        .flex_shrink_0()
                                        .text_xs()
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
                                .text_xs()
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
                                    button
                                        .max_w_full()
                                        .label(opt.name.clone())
                                        .tooltip(opt.name.clone())
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.respond_permission(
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
                        c(BG_PANEL),
                        c(0x3D321B),
                        IconName::TriangleAlert,
                        c(ACCENT_AMBER),
                        c(TEXT_SECONDARY),
                    ),
                    NoticeLevel::Error => (
                        c(crate::theme::ACCENT_RED_BG),
                        c(0x52252A),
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
                                icon(icon_name, 13.0)
                                    .flex_shrink_0()
                                    .text_color(icon_color),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .text_xs()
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
                                    .text_size(crate::theme::fs(11.0))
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
    pub(super) fn render_timeline_block(
        &self,
        rctx: TimelineBlockContext<'_>,
        timeline: &[TimelineItem],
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
                            item,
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
            } => self
                .render_timeline_item(
                    rctx,
                    *idx,
                    &timeline[*idx],
                    *allow_interactive_choices,
                    cx,
                )
                .into_any_element(),
            TimelineBlock::RunningStatus(status_text) => {
                let is_waiting = rctx.status == SessionStatus::WaitingPermission;
                div()
                    .flex()
                    .items_center()
                    .child(
                        div()
                            .max_w(px(460.0))
                            .overflow_hidden()
                            .px_3()
                            .py_1()
                            .rounded_full()
                            .bg(c(if is_waiting {
                                crate::theme::ACCENT_AMBER_BG
                            } else {
                                ACCENT_BLUE_BG
                            }))
                            .border_1()
                            .border_color(c(if is_waiting { 0x5A4216 } else { 0x264470 }))
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .w(px(7.0))
                                    .h(px(7.0))
                                    .rounded_full()
                                    .bg(status_color(rctx.status)),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(crate::theme::fs(11.5))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(c(if is_waiting {
                                        ACCENT_AMBER
                                    } else {
                                        0x97C4FF
                                    }))
                                    .child(status_text.clone()),
                            ),
                    )
                    .into_any_element()
            }
        }
    }

    fn render_activity_group(
        &self,
        rctx: TimelineBlockContext<'_>,
        start_idx: usize,
        items: &[TimelineItem],
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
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
                    .h(gpui::rems(1.75))
                    .overflow_hidden()
                    .px_1p5()
                    .rounded_md()
                    .cursor_pointer()
                    .hover(|s| s.bg(c(BG_PANEL)))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.expanded_tool_groups.remove(&toggle_key) {
                            this.expanded_tool_groups.insert(toggle_key.clone());
                        }
                        this.timeline_list_state.pause_following_tail();
                        this.timeline_list_state
                            .remeasure_items(block_ix..block_ix + 1);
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
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(c(TEXT_SECONDARY))
                                    .child(heading),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_xs()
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
                            .text_size(crate::theme::fs(11.0))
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
                                item,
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

fn extract_existing_image_paths(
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


pub(super) fn collapsible_activity_prefix_len(items: &[TimelineItem]) -> usize {
    items
        .iter()
        .position(|item| {
            matches!(
                item,
                TimelineItem::ToolCall(tc)
                    if !matches!(tc.status.as_str(), "completed" | "failed" | "error")
            )
        })
        .unwrap_or(items.len())
}

pub(super) fn summarize_activity_group(items: &[TimelineItem]) -> (String, String, bool) {
    let mut thoughts = 0usize;
    let mut read = 0usize;
    let mut edit = 0usize;
    let mut cmd = 0usize;
    let mut search = 0usize;
    let mut other = 0usize;
    let mut failed = 0usize;
    for item in items {
        match item {
            TimelineItem::Thought { .. } => thoughts += 1,
            TimelineItem::ToolCall(tc) => {
                if matches!(tc.status.as_str(), "failed" | "error") {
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

