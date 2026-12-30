use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash as _, Hasher as _};
use std::rc::Rc;

use aio_agent::AgentKind;
use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ObjectFit, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, StyledImage as _, div, img, prelude::FluentBuilder as _, px,
};
use gpui_component::text::TextView;

use super::choices::{InteractiveChoicePrompt, parse_interactive_choices};
use super::{TimelineBlockContext, extract_candidate_image_paths, extract_candidate_ppt_paths};
use crate::app_view::{AioApp, CachedReplyMeta, ReplyCacheKey};
use crate::theme::{
    ACCENT_BLUE, ACCENT_BLUE_BG, ACCENT_GREEN, ACCENT_GREEN_BG, BG_CARD, BG_HOVER, BG_PANEL,
    BORDER_STRONG, BORDER_SUBTLE, IconName, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY,
    TypographyExt as _, apply_prose_text_view, c, icon, tip,
};

fn hash_reply_text(text: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

fn reply_cache_matches(entry: &CachedReplyMeta, text_len: usize, text_hash: u64) -> bool {
    entry.text_len == text_len && entry.text_hash == text_hash
}

impl AioApp {
    fn resolve_inline_media_async(
        &self,
        markdown: &str,
        rctx: TimelineBlockContext<'_>,
        is_streaming: bool,
        reply_key: &ReplyCacheKey,
        cx: &mut Context<Self>,
    ) -> (Vec<String>, Vec<String>, bool) {
        if is_streaming {
            return (Vec::new(), Vec::new(), false);
        }
        let image_candidates = extract_candidate_image_paths(markdown, rctx.cwd, rctx.env);
        let ppt_candidates = extract_candidate_ppt_paths(markdown, rctx.cwd, rctx.env);
        if image_candidates.is_empty() && ppt_candidates.is_empty() {
            return (Vec::new(), Vec::new(), true);
        }
        let mut confirmed_images = Vec::new();
        let mut confirmed_ppts = Vec::new();
        let mut to_probe: Vec<(String, std::path::PathBuf)> = Vec::new();
        let mut any_in_flight = false;
        {
            let mut cache = self.inline_image_exists.borrow_mut();
            if cache.len() >= 512 {
                cache.clear();
            }
            for (is_ppt, display_path, host_path) in image_candidates
                .into_iter()
                .map(|(d, h)| (false, d, h))
                .chain(ppt_candidates.into_iter().map(|(d, h)| (true, d, h)))
            {
                let cache_key = host_path.to_string_lossy().into_owned();
                match cache.get(&cache_key).copied() {
                    Some(Some(true)) => {
                        if is_ppt {
                            confirmed_ppts.push(display_path);
                        } else {
                            confirmed_images.push(display_path);
                        }
                    }
                    Some(Some(false)) => {}
                    Some(None) => {
                        any_in_flight = true;
                    }
                    None => {
                        // Mark in-flight so repeated frames never spawn duplicate probes.
                        cache.insert(cache_key.clone(), None);
                        any_in_flight = true;
                        to_probe.push((cache_key, host_path));
                    }
                }
            }
        }
        if !to_probe.is_empty() {
            let runtime = self.service.runtime().clone();
            let invalidate_key = reply_key.clone();
            let slot = rctx.slot;
            let block_ix = rctx.block_ix;
            let probe_keys: Vec<String> = to_probe.iter().map(|(k, _)| k.clone()).collect();
            cx.spawn(async move |this, cx| {
                let probed = runtime
                    .spawn_blocking(move || {
                        to_probe
                            .into_iter()
                            .map(|(k, p)| (k, p.exists()))
                            .collect::<Vec<_>>()
                    })
                    .await;
                let _ = this.update(cx, |app, cx| {
                    let Ok(results) = probed else {
                        // Clear in-flight sentinels so failed/cancelled probes don't get stuck forever.
                        let mut cache = app.inline_image_exists.borrow_mut();
                        for k in probe_keys {
                            if cache.get(&k).copied() == Some(None) {
                                cache.remove(&k);
                            }
                        }
                        return;
                    };
                    let mut any_found = false;
                    {
                        let mut cache = app.inline_image_exists.borrow_mut();
                        for (k, ok) in results {
                            if ok {
                                any_found = true;
                            }
                            cache.insert(k, Some(ok));
                        }
                    }
                    if any_found {
                        // Evict both the triggering reply and any sibling reply that was awaiting
                        // an in-flight probe, then re-measure the virtualized row height.
                        app.assistant_reply_cache.borrow_mut().retain(|k, v| {
                            k != &invalidate_key && v.inline_images_checked
                        });
                        app.timeline_list_state_for(slot)
                            .remeasure_items(block_ix..block_ix + 1);
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        (confirmed_images, confirmed_ppts, !any_in_flight)
    }

    #[allow(clippy::too_many_arguments)]
    fn resolve_reply_meta(
        &self,
        rctx: TimelineBlockContext<'_>,
        idx: usize,
        id: &str,
        text: &str,
        allow_interactive_choices: bool,
        is_streaming: bool,
        cx: &mut Context<Self>,
    ) -> Rc<CachedReplyMeta> {
        let key = ReplyCacheKey {
            session_id: rctx.session_id.to_owned(),
            item_idx: idx,
            message_id: id.to_owned(),
            cwd: rctx.cwd.to_owned(),
            env: rctx.env.clone(),
        };
        let text_len = text.len();
        let text_ptr = text.as_ptr() as usize;
        let rev = rctx.timeline_revision;

        let text_hash = {
            let cache = self.assistant_reply_cache.borrow();
            // O(1) fast path: unchanged immutable snapshot buffer skips hashing long replies on hover/scroll.
            if let Some(hit) = cache.get(&key).and_then(|entry| {
                (entry.text_len == text_len
                    && entry.text_ptr.get() == text_ptr
                    && entry.timeline_revision.get() == rev
                    && (!allow_interactive_choices || entry.interactive_checked)
                    && (is_streaming || (entry.inline_images_checked && entry.shell_blocks_checked)))
                    .then(|| Rc::clone(entry))
            }) {
                return hit;
            }

            let hash = hash_reply_text(text);
            if let Some(hit) = cache.get(&key).and_then(|entry| {
                (reply_cache_matches(entry, text_len, hash)
                    && (!allow_interactive_choices || entry.interactive_checked)
                    && (is_streaming || (entry.inline_images_checked && entry.shell_blocks_checked)))
                    .then(|| Rc::clone(entry))
            }) {
                // Refresh pointer/revision in-place via Cell so historical messages never
                // deep-clone CachedReplyMeta or break normalized_markdown pointer stability.
                hit.text_ptr.set(text_ptr);
                hit.timeline_revision.set(rev);
                return hit;
            }
            hash
        };

        let prev_same_content = {
            let mut cache = self.assistant_reply_cache.borrow_mut();
            if cache.len() >= 512 {
                cache.clear();
            }
            cache
                .get(&key)
                .filter(|entry| reply_cache_matches(entry, text_len, text_hash))
                .cloned()
        };
        let (
            (inline_images, inline_ppts, inline_images_checked),
            (shell_blocks, shell_blocks_checked),
            normalized_markdown,
            has_mermaid_fence,
        ) = if let Some(prev) = prev_same_content {
            let media = if !is_streaming && !prev.inline_images_checked {
                self.resolve_inline_media_async(text, rctx, is_streaming, &key, cx)
            } else {
                (
                    prev.inline_images.clone(),
                    prev.inline_ppts.clone(),
                    prev.inline_images_checked,
                )
            };
            let shells = if !is_streaming && !prev.shell_blocks_checked {
                (crate::views::terminal::shell_blocks(text), true)
            } else {
                (prev.shell_blocks.clone(), prev.shell_blocks_checked)
            };
            (
                media,
                shells,
                prev.normalized_markdown.clone(),
                prev.has_mermaid_fence,
            )
        } else {
            let norm = crate::views::markdown::normalize_cjk_markdown_emphasis(text);
            let has_mermaid = crate::views::markdown::contains_mermaid_or_svg_fence(&norm);
            // Defer shell-block scanning while streaming so partial chunks skip fence scans.
            let shells = if is_streaming {
                (Vec::new(), false)
            } else {
                (crate::views::terminal::shell_blocks(text), true)
            };
            (
                self.resolve_inline_media_async(text, rctx, is_streaming, &key, cx),
                shells,
                norm,
                has_mermaid,
            )
        };
        // Skip interactive-choice parsing while streaming or on historical turns.
        let (interactive_prompt, interactive_markdown) = if allow_interactive_choices {
            let parsed_prompt = parse_interactive_choices(text);
            let parsed_md = parsed_prompt.as_ref().map(|prompt| {
                if prompt.questions.len() == 1 {
                    let combined = if prompt.preamble.is_empty() {
                        prompt.questions[0].prompt.clone()
                    } else {
                        format!("{}\n\n{}", prompt.preamble, prompt.questions[0].prompt)
                    };
                    crate::views::markdown::normalize_cjk_markdown_emphasis(&combined)
                } else {
                    crate::views::markdown::normalize_cjk_markdown_emphasis(&prompt.preamble)
                }
            });
            (parsed_prompt, parsed_md)
        } else {
            (None, None)
        };
        let entry = Rc::new(CachedReplyMeta {
            text_len,
            text_ptr: std::cell::Cell::new(text_ptr),
            timeline_revision: std::cell::Cell::new(rev),
            text_hash,
            inline_images,
            inline_ppts,
            inline_images_checked,
            shell_blocks,
            shell_blocks_checked,
            normalized_markdown,
            has_mermaid_fence,
            interactive_checked: allow_interactive_choices,
            interactive_prompt,
            interactive_markdown,
        });
        self.assistant_reply_cache
            .borrow_mut()
            .insert(key, Rc::clone(&entry));
        entry
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn render_assistant_message(
        &self,
        rctx: TimelineBlockContext<'_>,
        idx: usize,
        id: &str,
        text: &str,
        agent_kind: Option<AgentKind>,
        allow_interactive_choices: bool,
        is_streaming: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let session_id = rctx.session_id;
        let meta = self.resolve_reply_meta(
            rctx,
            idx,
            id,
            text,
            allow_interactive_choices,
            is_streaming,
            cx,
        );

        let weak_app = cx.entity().downgrade();
        let copy_key = format!("msg-{idx}");
        let is_copied = self.copied_key.as_deref() == Some(copy_key.as_str());
        let copy_sid = session_id.to_owned();
        let todo_sid = session_id.to_owned();
        let wiki_sid = session_id.to_owned();
        let select_sid = session_id.to_owned();
        let toggle_sid = session_id.to_owned();
        let is_wiki_session = rctx.is_wiki_session;
        let is_selecting = self.is_timeline_selecting(session_id);
        let is_selected = is_selecting && self.timeline_selected_indices.contains(&idx);
        let can_select_this = !is_streaming && !text.trim().is_empty();
        let todo_slot = rctx.slot;
        let wiki_slot = rctx.slot;
        let copy_key_click = copy_key.clone();
        let interactive_prompt = allow_interactive_choices
            .then(|| meta.interactive_prompt.clone())
            .flatten();
        let markdown_body: &str = if interactive_prompt.is_some() {
            meta.interactive_markdown
                .as_deref()
                .unwrap_or(meta.normalized_markdown.as_str())
        } else {
            meta.normalized_markdown.as_str()
        };

        let msg_group = SharedString::from(format!(
            "{}-assistant-msg-{idx}",
            rctx.slot.id_prefix()
        ));
        let always_show_actions = is_copied || !meta.shell_blocks.is_empty();

        // Clean borderless editorial column directly on canvas (ChatTranscript ADE flow)
        let body_col = div()
            .group(msg_group.clone())
            .flex_1()
            .min_w_0()
            .px_1()
            .py_0p5()
            .when(is_selected, |col| {
                col.px_3()
                    .py_2()
                    .rounded(px(crate::theme::RADIUS_LG))
                    .bg(c(crate::theme::ACCENT_BLUE_BG))
                    .border_1()
                    .border_color(c(crate::theme::ACCENT_BLUE_BORDER))
            })
            .flex()
            .flex_col()
            .gap_2p5()
            .when_some(agent_kind, |col, kind| {
                col.child(super::render_agent_speaker_header(kind).px_0())
            })
            .when(!markdown_body.trim().is_empty(), |d| {
                let segments = if meta.has_mermaid_fence {
                    crate::views::markdown::split_markdown_mermaid_segments(markdown_body)
                } else {
                    vec![crate::views::markdown::MarkdownSegment::Prose(
                        markdown_body,
                    )]
                };
                if segments.len() == 1
                    && let crate::views::markdown::MarkdownSegment::Prose(prose) = segments[0]
                {
                    let tv_state = self.cached_timeline_text_view(
                        rctx,
                        format!("md-{session_id}-{idx}"),
                        true,
                        prose,
                        || prose.to_owned(),
                        cx,
                    );
                    d.child(
                        div()
                            .w_full()
                            .min_w_0()
                            .typo_body()
                            .text_color(c(crate::theme::TEXT_PROSE))
                            .child(
                                apply_prose_text_view(TextView::new(&tv_state))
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
                            ),
                    )
                } else {
                    let mut md_col = div()
                        .w_full()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap_2p5()
                        .typo_body()
                        .text_color(c(crate::theme::TEXT_PROSE));
                    for (seg_idx, seg) in segments.into_iter().enumerate() {
                        match seg {
                            crate::views::markdown::MarkdownSegment::Prose(prose) => {
                                let tv_state = self.cached_timeline_text_view(
                                    rctx,
                                    format!("md-{session_id}-{idx}-p{seg_idx}"),
                                    true,
                                    prose,
                                    || prose.to_owned(),
                                    cx,
                                );
                                let link_app = weak_app.clone();
                                md_col = md_col.child(
                                    apply_prose_text_view(TextView::new(&tv_state))
                                        .selectable(true)
                                        .on_link_click(move |href, _ev, window, cx| {
                                            let target = href.to_string();
                                            if target.starts_with("http://")
                                                || target.starts_with("https://")
                                            {
                                                cx.open_url(&target);
                                                return;
                                            }
                                            if let Some(app) = link_app.upgrade() {
                                                app.update(cx, |this, cx| {
                                                    this.open_preview(target, false, window, cx);
                                                });
                                            }
                                        }),
                                );
                            }
                            crate::views::markdown::MarkdownSegment::Mermaid(code) => {
                                md_col = md_col.child(crate::views::mermaid::render_mermaid_card(
                                    format!("md-{session_id}-{idx}-m{seg_idx}"),
                                    code,
                                    cx,
                                ));
                            }
                            crate::views::markdown::MarkdownSegment::Svg(code) => {
                                md_col = md_col.child(crate::views::mermaid::render_svg_card(
                                    format!("md-{session_id}-{idx}-s{seg_idx}"),
                                    code,
                                    cx,
                                ));
                            }
                        }
                    }
                    d.child(md_col)
                }
            })
            .when_some(interactive_prompt, |d, prompt| {
                d.child(self.render_interactive_choice_prompt(rctx, idx, prompt, cx))
            })
            .when(!meta.inline_images.is_empty(), |d| {
                d.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_2()
                        .pt_1()
                        .children(meta.inline_images.iter().enumerate().map(|(i, p)| {
                            let click_p = p.clone();
                            let img_src = crate::app_view::resolve_attachment_host_path_for_env(
                                rctx.env, p,
                            );
                            // Fixed thumbnail height prevents async image decode from
                            // shifting cached ListState block heights while scrolling.
                            let img_slot = rctx.slot;
                            div()
                                .id(SharedString::from(format!(
                                    "{}-inline-img-{idx}-{i}",
                                    img_slot.id_prefix()
                                )))
                                .h(px(180.0))
                                .cursor_pointer()
                                .rounded_lg()
                                .border_1()
                                .border_color(c(BORDER_SUBTLE))
                                .p_1()
                                .bg(c(BG_PANEL))
                                .hover(|s| s.border_color(c(BORDER_STRONG)))
                                .tooltip(tip("点击预览大图"))
                                .flex()
                                .items_center()
                                .justify_center()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.open_image_preview_for(img_slot, click_p.clone(), cx);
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
            .when(!meta.inline_ppts.is_empty(), |d| {
                d.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_2()
                        .pt_1()
                        .children(meta.inline_ppts.iter().enumerate().map(|(i, p)| {
                            let click_p = p.clone();
                            let ppt_slot = rctx.slot;
                            let file_name = std::path::Path::new(p)
                                .file_name()
                                .and_then(|n| n.to_str())
                                .unwrap_or(p)
                                .to_owned();
                            let ppt_tip = SharedString::from(format!("点击预览 PPT：{p}"));
                            div()
                                .id(SharedString::from(format!(
                                    "{}-inline-ppt-{idx}-{i}",
                                    ppt_slot.id_prefix()
                                )))
                                .max_w(px(360.0))
                                .h(px(46.0))
                                .px_3()
                                .cursor_pointer()
                                .rounded_lg()
                                .bg(c(BG_PANEL))
                                .border_1()
                                .border_color(c(BORDER_SUBTLE))
                                .hover(|s| s.border_color(c(BORDER_STRONG)).bg(c(BG_HOVER)))
                                .tooltip(move |window, cx| {
                                    gpui_component::tooltip::Tooltip::new(ppt_tip.clone())
                                        .build(window, cx)
                                })
                                .flex()
                                .items_center()
                                .gap_2p5()
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.open_ppt_preview_for(
                                        ppt_slot,
                                        click_p.clone(),
                                        window,
                                        cx,
                                    );
                                }))
                                .child(
                                    div()
                                        .w(px(28.0))
                                        .h(px(28.0))
                                        .flex_shrink_0()
                                        .rounded_md()
                                        .bg(c(crate::theme::ACCENT_AMBER_BG))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .child(
                                            icon(IconName::Presentation, 15.0)
                                                .text_color(c(crate::theme::ACCENT_AMBER)),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .flex_col()
                                        .overflow_hidden()
                                        .child(
                                            div()
                                                .truncate()
                                                .text_size(crate::theme::text_caption())
                                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                                .text_color(c(TEXT_PRIMARY))
                                                .child(file_name),
                                        )
                                        .child(
                                            div()
                                                .truncate()
                                                .text_size(crate::theme::text_micro())
                                                .text_color(c(TEXT_MUTED))
                                                .child("点击预览幻灯片"),
                                        ),
                                )
                        })),
                )
            })
            .when(!is_streaming && !is_selecting, |d| {
                d.child(
                    div()
                        .mt(px(-4.0))
                        .flex()
                        .items_center()
                        .gap_0p5()
                        .when(!always_show_actions, |row| {
                            row.opacity(0.0).group_hover(msg_group, |s| s.opacity(1.0))
                        })
                        .when(!meta.shell_blocks.is_empty(), |d| {
                            d.child(self.command_to_terminal(idx, meta.shell_blocks.clone(), cx))
                        })
                        .child(
                            crate::ui::ghost_pill_trigger(
                                SharedString::from(format!(
                                    "{}-copy-btn-{idx}",
                                    rctx.slot.id_prefix()
                                )),
                                false,
                            )
                            .h(px(22.0))
                            .px_1p5()
                            .gap_1()
                            .rounded(px(crate::theme::RADIUS_SM))
                            .text_size(crate::theme::text_caption())
                            .text_color(if is_copied {
                                c(ACCENT_GREEN)
                            } else {
                                c(TEXT_MUTED)
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(snap) = this.service.session_snapshot(&copy_sid)
                                    && let Some(aio_workbench::TimelineItem::AssistantMessage {
                                        text,
                                        ..
                                    }) = snap.timeline.get(idx).map(AsRef::as_ref)
                                {
                                    this.copy_text_with_feedback(
                                        copy_key_click.clone(),
                                        text.clone(),
                                        None,
                                        cx,
                                    );
                                }
                            }))
                            .child(
                                icon(
                                    if is_copied {
                                        IconName::Check
                                    } else {
                                        IconName::Copy
                                    },
                                    11.5,
                                )
                                .text_color(if is_copied {
                                    c(ACCENT_GREEN)
                                } else {
                                    c(TEXT_MUTED)
                                }),
                            )
                            .child(if is_copied { "已复制" } else { "复制" }),
                        )
                        .child(
                            crate::ui::ghost_pill_trigger(
                                SharedString::from(format!(
                                    "{}-select-btn-{idx}",
                                    rctx.slot.id_prefix()
                                )),
                                false,
                            )
                            .h(px(22.0))
                            .px_1p5()
                            .gap_1()
                            .rounded(px(crate::theme::RADIUS_SM))
                            .text_size(crate::theme::text_caption())
                            .text_color(c(TEXT_MUTED))
                            .tooltip(tip("进入多选模式，勾选多轮问答综合转需求或知识库"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.enter_timeline_selection(&select_sid, Some(idx), cx);
                            }))
                            .child(icon(IconName::Square, 11.5).text_color(c(TEXT_MUTED)))
                            .child("多选"),
                        )
                        .child(
                            crate::ui::ghost_pill_trigger(
                                SharedString::from(format!(
                                    "{}-todo-btn-{idx}",
                                    rctx.slot.id_prefix()
                                )),
                                false,
                            )
                            .h(px(22.0))
                            .px_1p5()
                            .gap_1()
                            .rounded(px(crate::theme::RADIUS_SM))
                            .text_size(crate::theme::text_caption())
                            .text_color(c(TEXT_MUTED))
                            .tooltip(tip("让当前智能体重写整理该轮问答并写入需求池"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.convert_reply_to_todo_for(todo_slot, &todo_sid, idx, cx);
                            }))
                            .child(icon(IconName::Inbox, 11.5).text_color(c(TEXT_MUTED)))
                            .child("转需求"),
                        )
                        .when(!is_wiki_session, |row| {
                            row.child(
                                crate::ui::ghost_pill_trigger(
                                    SharedString::from(format!(
                                        "{}-wiki-btn-{idx}",
                                        rctx.slot.id_prefix()
                                    )),
                                    false,
                                )
                                .h(px(22.0))
                                .px_1p5()
                                .gap_1()
                                .rounded(px(crate::theme::RADIUS_SM))
                                .text_size(crate::theme::text_caption())
                                .text_color(c(TEXT_MUTED))
                                .tooltip(tip("让当前智能体重写整理该轮问答并自动聚类到知识库"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.convert_reply_to_wiki_for(wiki_slot, &wiki_sid, idx, cx);
                                }))
                                .child(icon(IconName::BookOpen, 11.5).text_color(c(TEXT_MUTED)))
                                .child("转知识库"),
                            )
                        }),
                )
            });

        if is_selecting && can_select_this {
            div()
                .w_full()
                .flex()
                .items_start()
                .gap_3()
                .child(
                    div()
                        .id(SharedString::from(format!(
                            "{}-assist-chk-{idx}",
                            rctx.slot.id_prefix()
                        )))
                        .mt(px(4.0))
                        .size(px(16.0))
                        .flex_shrink_0()
                        .rounded(px(4.0))
                        .border_1()
                        .border_color(c(if is_selected {
                            crate::theme::ACCENT_BLUE
                        } else {
                            BORDER_STRONG
                        }))
                        .bg(c(if is_selected {
                            crate::theme::ACCENT_BLUE
                        } else {
                            crate::theme::BG_INPUT
                        }))
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .justify_center()
                        .tooltip(tip(if is_selected {
                            "取消选中此条回复"
                        } else {
                            "勾选此条回复"
                        }))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.toggle_timeline_message_selected(&toggle_sid, idx, cx);
                        }))
                        .when(is_selected, |d| {
                            d.child(icon(IconName::Check, 11.0).text_color(c(crate::theme::CTA_FG)))
                        }),
                )
                .child(body_col)
                .into_any_element()
        } else {
            body_col.w_full().into_any_element()
        }
    }

    fn render_interactive_choice_prompt(
        &self,
        rctx: TimelineBlockContext<'_>,
        idx: usize,
        mut prompt: InteractiveChoicePrompt,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if prompt.questions.len() == 1 {
            let Some(question) = prompt.questions.pop() else {
                return div().into_any_element();
            };
            self.render_single_choice_prompt(rctx, idx, question, cx)
        } else {
            self.render_multi_choice_prompt(rctx, idx, prompt, cx)
        }
    }

    fn render_single_choice_prompt(
        &self,
        rctx: TimelineBlockContext<'_>,
        idx: usize,
        q: super::choices::ChoiceQuestion,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let slot = rctx.slot;
        let session_id = rctx.session_id;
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
                            c(crate::theme::ACCENT_BLUE_BORDER)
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
                        this.submit_quick_choice_for(slot, reply.clone(), cx);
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
                                    .bg(if rec { c(ACCENT_BLUE) } else { c(BG_PANEL) })
                                    .border_1()
                                    .border_color(if rec {
                                        c(ACCENT_BLUE)
                                    } else {
                                        c(BORDER_SUBTLE)
                                    })
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(crate::theme::text_caption())
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(if rec {
                                        c(crate::theme::TEXT_ON_PRIMARY)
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
                                        .text_size(crate::theme::text_caption())
                                        .font_weight(gpui::FontWeight::MEDIUM)
                                        .text_color(c(ACCENT_GREEN))
                                        .child("推荐"),
                                )
                            })
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(crate::theme::text_ui())
                                    .text_color(c(TEXT_PRIMARY))
                                    .child(opt.label),
                            ),
                    )
                    .child(icon(IconName::ArrowRight, 13.0).text_color(c(TEXT_MUTED)))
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
                    .hover(|s| s.bg(c(BG_CARD)).border_color(c(BORDER_STRONG)))
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_size(crate::theme::text_caption())
                    .text_color(c(TEXT_SECONDARY))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.focus_composer_for(slot, window, cx);
                    }))
                    .child(icon(IconName::PenLine, 12.5).text_color(c(TEXT_MUTED)))
                    .child("其他（在下方输入框自定义回复）"),
            )
            .into_any_element()
    }

    fn render_multi_choice_prompt(
        &self,
        rctx: TimelineBlockContext<'_>,
        idx: usize,
        prompt: InteractiveChoicePrompt,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let slot = rctx.slot;
        let session_id = rctx.session_id;
        let choice_key = format!("{session_id}:{idx}");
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
                            .text_size(crate::theme::text_caption())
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
                                .border_color(c(crate::theme::ACCENT_GREEN_BORDER))
                                .hover(|s| s.border_color(c(ACCENT_GREEN)))
                                .text_size(crate::theme::text_caption())
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(c(ACCENT_GREEN))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.select_all_recommended_choices(
                                        key_rec.clone(),
                                        recs.clone(),
                                        cx,
                                    );
                                }))
                                .child("一键选全部推荐"),
                        )
                    }),
            )
            .children(prompt.questions.into_iter().enumerate().map(|(q_idx, q)| {
                let chosen = selections.get(q_idx).copied().flatten();
                let key_q = choice_key.clone();
                div()
                    .w_full()
                    .p_3()
                    .rounded_xl()
                    .bg(c(BG_PANEL))
                    .border_1()
                    .border_color(if chosen.is_some() {
                        c(crate::theme::ACCENT_BLUE_BORDER)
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
                                        c(crate::theme::ACCENT_GREEN_BORDER)
                                    } else {
                                        c(BORDER_STRONG)
                                    })
                                    .text_size(crate::theme::text_micro())
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(if chosen.is_some() {
                                        c(ACCENT_GREEN)
                                    } else {
                                        c(TEXT_SECONDARY)
                                    })
                                    .child(format!("Q{}", q_idx + 1)),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(crate::theme::text_ui())
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(c(TEXT_PRIMARY))
                                    .child(q.prompt),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1p5()
                            .children(q.options.into_iter().map(|opt| {
                                let is_sel = chosen == Some(opt.number);
                                let rec = opt.recommended;
                                let opt_num = opt.number;
                                let key_opt = key_q.clone();
                                div()
                                    .id(SharedString::from(format!(
                                        "mq-{session_id}-{idx}-{q_idx}-{opt_num}"
                                    )))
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
                                            c(crate::theme::ACCENT_BLUE_BORDER)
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
                                        this.select_multi_choice_option(
                                            key_opt.clone(),
                                            total_q,
                                            q_idx,
                                            opt_num,
                                            cx,
                                        );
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
                                                    .bg(if is_sel {
                                                        c(ACCENT_BLUE)
                                                    } else {
                                                        c(BG_PANEL)
                                                    })
                                                    .border_1()
                                                    .border_color(if is_sel {
                                                        c(ACCENT_BLUE)
                                                    } else {
                                                        c(BORDER_SUBTLE)
                                                    })
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .text_size(crate::theme::text_caption())
                                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                                    .text_color(if is_sel {
                                                        c(crate::theme::TEXT_ON_PRIMARY)
                                                    } else {
                                                        c(TEXT_SECONDARY)
                                                    })
                                                    .child(opt_num.to_string()),
                                            )
                                            .when(rec, |b| {
                                                b.child(
                                                    div()
                                                        .px_1p5()
                                                        .py(px(1.0))
                                                        .rounded_sm()
                                                        .flex_shrink_0()
                                                        .bg(c(ACCENT_GREEN_BG))
                                                        .text_size(crate::theme::text_caption())
                                                        .font_weight(gpui::FontWeight::MEDIUM)
                                                        .text_color(c(ACCENT_GREEN))
                                                        .child("推荐"),
                                                )
                                            })
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .text_size(crate::theme::text_ui())
                                                    .text_color(c(TEXT_PRIMARY))
                                                    .child(opt.label),
                                            ),
                                    )
                                    .when(is_sel, |row| {
                                        row.child(
                                            icon(IconName::Check, 13.5).text_color(c(ACCENT_BLUE)),
                                        )
                                    })
                            })),
                    )
            }))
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
                            .hover(|s| s.bg(c(BG_CARD)).border_color(c(BORDER_STRONG)))
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .text_size(crate::theme::text_caption())
                            .text_color(c(TEXT_SECONDARY))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.focus_composer_for(slot, window, cx);
                            }))
                            .child(icon(IconName::PenLine, 12.5).text_color(c(TEXT_MUTED)))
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
                                    c(ACCENT_BLUE)
                                } else {
                                    c(BG_HOVER)
                                })
                            })
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .text_size(crate::theme::text_ui())
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(if all_answered {
                                c(crate::theme::TEXT_ON_PRIMARY)
                            } else {
                                c(TEXT_MUTED)
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.submit_multi_choice_answers_for(
                                    slot,
                                    &key_submit,
                                    &submit_payload,
                                    cx,
                                );
                            }))
                            .child(format!("提交全部选择 ({answered_count}/{total_q})"))
                            .child(icon(IconName::ArrowRight, 13.0)),
                    ),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aio_platform::ExecutionEnv;

    #[test]
    fn equal_length_replies_and_distinct_scopes_do_not_collide() {
        let a = "hello world";
        let b = "world hello";
        assert_eq!(a.len(), b.len());
        assert_ne!(hash_reply_text(a), hash_reply_text(b));

        let meta_a = CachedReplyMeta {
            text_len: a.len(),
            text_ptr: std::cell::Cell::new(a.as_ptr() as usize),
            timeline_revision: std::cell::Cell::new(1),
            text_hash: hash_reply_text(a),
            inline_images: Vec::new(),
            inline_ppts: Vec::new(),
            inline_images_checked: true,
            shell_blocks: Vec::new(),
            shell_blocks_checked: true,
            normalized_markdown: a.to_owned(),
            has_mermaid_fence: false,
            interactive_checked: false,
            interactive_prompt: None,
            interactive_markdown: None,
        };
        assert!(reply_cache_matches(&meta_a, a.len(), hash_reply_text(a)));
        assert!(!reply_cache_matches(&meta_a, b.len(), hash_reply_text(b)));

        let k1 = ReplyCacheKey {
            session_id: "s1".into(),
            item_idx: 1,
            message_id: "msg".into(),
            cwd: "/repo-a".into(),
            env: ExecutionEnv::Local,
        };
        let k2 = ReplyCacheKey {
            session_id: "s2".into(),
            item_idx: 1,
            message_id: "msg".into(),
            cwd: "/repo-a".into(),
            env: ExecutionEnv::Local,
        };
        let k3 = ReplyCacheKey {
            session_id: "s1".into(),
            item_idx: 3,
            message_id: "msg".into(),
            cwd: "/repo-a".into(),
            env: ExecutionEnv::Local,
        };
        let k4 = ReplyCacheKey {
            session_id: "s1".into(),
            item_idx: 1,
            message_id: "msg".into(),
            cwd: "/repo-b".into(),
            env: ExecutionEnv::Wsl {
                distro: "Ubuntu".into(),
            },
        };
        assert_ne!(k1, k2);
        assert_ne!(k1, k3);
        assert_ne!(k1, k4);
    }

    #[test]
    fn extracts_inline_ppt_paths_from_markdown_links_and_plain_tokens() {
        let env = aio_platform::ExecutionEnv::Local;
        let md = "已生成演示文稿 [汇报.pptx](file:///tmp/demo/汇报.pptx) 以及 `slides/q4.ppt`，路径：C:\\docs\\deck.pptx（共12页），详见 docs/readme.md。";
        let found = super::super::extract_candidate_ppt_paths(md, "/work/repo", &env);
        let paths: Vec<&str> = found.iter().map(|(p, _)| p.as_str()).collect();
        assert_eq!(
            paths,
            vec![
                "/tmp/demo/汇报.pptx",
                "/work/repo/slides/q4.ppt",
                r"C:\docs\deck.pptx",
            ]
        );
    }
}
