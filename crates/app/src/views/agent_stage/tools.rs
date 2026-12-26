use aio_agent::ToolCallState;
use gpui::{
    Context, InteractiveElement, IntoElement, MouseButton, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder as _, px,
};
use gpui_component::text::TextView;

use super::timeline::TimelineSlot;
use super::{plain_text_to_html, single_line_preview};
use crate::app_view::AioApp;
use crate::theme::{
    ACCENT_BLUE, ACCENT_GREEN, ACCENT_RED, BG_CARD, BG_HOVER, BORDER_STRONG, BORDER_SUBTLE,
    IconName, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, c, icon, tip,
};

impl AioApp {
    pub(super) fn render_tool_card(
        &self,
        slot: TimelineSlot,
        block_ix: usize,
        idx: usize,
        tc: &ToolCallState,
        cwd: &str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let key = format!("{idx}-{}", tc.tool_call_id);
        let expanded = self.expanded_tools.contains(&key);
        let toggle_key = key.clone();
        let copy_out_key = format!("tool-out-{key}");
        let out_copied = self.copied_key.as_deref() == Some(copy_out_key.as_str());
        let diff_stats = tc.diff_preview.as_deref().map(count_diff_changes);
        let out_lines = tc
            .raw_output
            .as_deref()
            .map(|s| s.lines().count())
            .unwrap_or(0);
        let outcome = tc.outcome();
        let is_failed = outcome == aio_agent::ToolCallOutcome::Failed;
        let is_running = outcome == aio_agent::ToolCallOutcome::Running;
        let dot_color = match outcome {
            aio_agent::ToolCallOutcome::Failed => c(ACCENT_RED),
            aio_agent::ToolCallOutcome::Running => c(ACCENT_BLUE),
            aio_agent::ToolCallOutcome::Completed => c(ACCENT_GREEN),
        };
        let action_label = human_tool_action(&tc.name);
        let primary_loc = tc.locations.first().map(|loc| {
            let display = compact_path_label(&loc.path, cwd);
            let label = match loc.line {
                Some(ln) => format!("{display}:{ln}"),
                None => display,
            };
            (loc.path.clone(), label)
        });
        let raw_title = tc
            .title
            .as_deref()
            .filter(|t| !t.trim().is_empty())
            .unwrap_or(&tc.name);
        let header_title = single_line_preview(raw_title, 160);

        div()
            .w_full()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .id(SharedString::from(format!("tool-hdr-{key}")))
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
                        if !this.expanded_tools.remove(&toggle_key) {
                            this.expanded_tools.insert(toggle_key.clone());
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
                                    .bg(dot_color),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(crate::theme::text_caption())
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(c(TEXT_PRIMARY))
                                    .child(action_label.to_string()),
                            )
                            .child(match primary_loc {
                                Some((loc_path, loc_label)) => div()
                                    .id(SharedString::from(format!("tool-inline-loc-{key}")))
                                    .min_w_0()
                                    .truncate()
                                    .px_1p5()
                                    .py_0p5()
                                    .rounded(px(crate::theme::RADIUS_SM))
                                    .cursor_pointer()
                                    .hover(|s| {
                                        s.bg(c(crate::theme::BG_INPUT))
                                            .text_color(c(TEXT_PRIMARY))
                                    })
                                    .tooltip(tip("点击在右侧预览文件"))
                                    .font_family("JetBrains Mono")
                                    .text_size(crate::theme::text_caption())
                                    .line_height(crate::theme::lh_caption())
                                    .text_color(c(TEXT_MUTED))
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation();
                                    })
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        cx.stop_propagation();
                                        this.open_preview(loc_path.clone(), false, window, cx);
                                    }))
                                    .child(loc_label)
                                    .into_any_element(),
                                None => div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .font_family("JetBrains Mono")
                                    .text_size(crate::theme::text_caption())
                                    .line_height(crate::theme::lh_caption())
                                    .text_color(c(TEXT_MUTED))
                                    .child(header_title)
                                    .into_any_element(),
                            }),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .when(is_failed, |d| {
                                d.child(
                                    div()
                                        .text_size(crate::theme::text_caption())
                                        .text_color(c(ACCENT_RED))
                                        .child("失败"),
                                )
                            })
                            .when(is_running, |d| {
                                d.child(
                                    div()
                                        .text_size(crate::theme::text_caption())
                                        .text_color(c(TEXT_PRIMARY))
                                        .child("执行中"),
                                )
                            })
                            .when_some(
                                (!is_failed && !is_running).then_some(diff_stats).flatten(),
                                |d, (added, removed)| {
                                    d.child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .font_family("JetBrains Mono")
                                            .text_size(crate::theme::text_caption())
                                            .when(added > 0, |s| {
                                                s.child(
                                                    div()
                                                        .text_color(c(ACCENT_GREEN))
                                                        .child(format!("+{added}")),
                                                )
                                            })
                                            .when(removed > 0, |s| {
                                                s.child(
                                                    div()
                                                        .text_color(c(ACCENT_RED))
                                                        .child(format!("-{removed}")),
                                                )
                                            }),
                                    )
                                },
                            )
                            .when(
                                !is_failed && !is_running && diff_stats.is_none() && out_lines > 0,
                                |d| {
                                    d.child(
                                        div()
                                            .font_family("JetBrains Mono")
                                            .text_size(crate::theme::text_caption())
                                            .text_color(c(TEXT_MUTED))
                                            .child(format!("{out_lines} 行")),
                                    )
                                },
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
                    ),
            )
            .when(expanded, |d| {
                let extra_locs = tc.locations.len() > 1;
                d.child(
                    div()
                        .ml_2()
                        .pl_2p5()
                        .py_1()
                        .border_l_1()
                        .border_color(c(BORDER_STRONG))
                        .flex()
                        .flex_col()
                        .gap_1p5()
                        .when_some(tc.diff_preview.as_ref(), |inner, diff| {
                            inner.child(render_diff_block_limited(diff, 200))
                        })
                        .when(extra_locs, |inner| {
                            inner.child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .gap_1()
                                    .children(tc.locations.iter().enumerate().map(|(li, loc)| {
                                        let path_click = match loc.line {
                                            Some(ln) => format!("{}:{ln}", loc.path),
                                            None => loc.path.clone(),
                                        };
                                        let display = compact_path_label(&loc.path, cwd);
                                        let label = match loc.line {
                                            Some(ln) => format!("{display}:{ln}"),
                                            None => display,
                                        };
                                        div()
                                            .id(SharedString::from(format!("loc-{key}-{li}")))
                                            .px_1p5()
                                            .py_0p5()
                                            .rounded_sm()
                                            .bg(c(BG_CARD))
                                            .border_1()
                                            .border_color(c(BORDER_SUBTLE))
                                            .cursor_pointer()
                                            .hover(|s| {
                                                s.bg(c(BG_HOVER)).text_color(c(TEXT_PRIMARY))
                                            })
                                            .text_size(crate::theme::text_caption())
                                            .text_color(c(TEXT_SECONDARY))
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.open_preview(
                                                    path_click.clone(),
                                                    false,
                                                    window,
                                                    cx,
                                                );
                                            }))
                                            .child(label)
                                    })),
                            )
                        })
                        .when_some(tc.raw_output.as_ref(), |inner, out| {
                            let clipped: String = out.chars().take(8000).collect();
                            let full_out = out.clone();
                            let copy_key_btn = copy_out_key.clone();
                            inner.child(
                                div()
                                    .rounded(px(crate::theme::RADIUS_MD))
                                    .overflow_hidden()
                                    .bg(c(crate::theme::EDITOR_BG))
                                    .border_1()
                                    .border_color(c(BORDER_SUBTLE))
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .px_2p5()
                                            .py_1()
                                            .bg(c(crate::theme::BG_CODE_HEADER))
                                            .border_b_1()
                                            .border_color(c(BORDER_SUBTLE))
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .child(
                                                div()
                                                    .font_family("JetBrains Mono")
                                                    .text_size(crate::theme::text_caption())
                                                    .text_color(c(TEXT_MUTED))
                                                    .child(format!(
                                                        "{} · {} 行",
                                                        tc.name, out_lines
                                                    )),
                                            )
                                            .child(
                                                crate::ui::ghost_pill_trigger(
                                                    SharedString::from(format!("copy-tool-{key}")),
                                                    false,
                                                )
                                                .h(px(22.0))
                                                .px_1p5()
                                                .rounded(px(crate::theme::RADIUS_SM))
                                                .text_size(crate::theme::text_caption())
                                                .text_color(if out_copied {
                                                    c(ACCENT_GREEN)
                                                } else {
                                                    c(TEXT_MUTED)
                                                })
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.copy_text_with_feedback(
                                                        copy_key_btn.clone(),
                                                        full_out.clone(),
                                                        None,
                                                        cx,
                                                    );
                                                }))
                                                .child(
                                                    icon(
                                                        if out_copied {
                                                            IconName::Check
                                                        } else {
                                                            IconName::Copy
                                                        },
                                                        12.0,
                                                    )
                                                    .text_color(if out_copied {
                                                        c(ACCENT_GREEN)
                                                    } else {
                                                        c(TEXT_MUTED)
                                                    }),
                                                )
                                                .child(if out_copied {
                                                    "已复制"
                                                } else {
                                                    "复制输出"
                                                }),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .id(SharedString::from(format!(
                                                "tool-out-scroll-{key}"
                                            )))
                                            .max_h(px(280.0))
                                            .overflow_y_scroll()
                                            .p_2()
                                            .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                                            .text_color(c(TEXT_SECONDARY))
                                            .child(
                                                TextView::html(
                                                    SharedString::from(format!("tool-out-{key}")),
                                                    plain_text_to_html(&clipped),
                                                )
                                                .selectable(true),
                                            ),
                                    ),
                            )
                        })
                        .when(tc.raw_output.is_none() && tc.diff_preview.is_none(), |inner| {
                            inner.child(
                                div()
                                    .text_size(crate::theme::text_caption())
                                    .text_color(c(TEXT_MUTED))
                                    .child(format!("{} · 状态: {}", tc.name, tc.status)),
                            )
                        }),
                )
            })
    }
}

pub fn render_diff_block(diff: &str) -> impl IntoElement {
    render_diff_block_limited(diff, 120)
}

fn render_diff_block_limited(diff: &str, max_lines: usize) -> impl IntoElement {
    div()
        .py_2()
        .rounded(px(crate::theme::RADIUS_MD))
        .overflow_hidden()
        .bg(c(crate::theme::EDITOR_BG))
        .border_1()
        .border_color(c(BORDER_SUBTLE))
        .font_family("JetBrains Mono")
        .flex()
        .flex_col()
        .children(diff.lines().take(max_lines).map(|line| {
            let (bg, fg, rail) = if line.starts_with('+') && !line.starts_with("+++") {
                (
                    c(crate::theme::DIFF_ADD_LINE_BG),
                    c(crate::theme::EDITOR_FG),
                    Some(c(crate::theme::DIFF_ADD_ACCENT)),
                )
            } else if line.starts_with('-') && !line.starts_with("---") {
                (
                    c(crate::theme::DIFF_DEL_LINE_BG),
                    c(crate::theme::EDITOR_FG),
                    Some(c(crate::theme::DIFF_DEL_ACCENT)),
                )
            } else if line.starts_with("@@") {
                (c(crate::theme::BG_CODE_HEADER), c(TEXT_MUTED), None)
            } else {
                (c(crate::theme::EDITOR_BG), c(TEXT_SECONDARY), None)
            };
            div()
                .relative()
                .px_3()
                .bg(bg)
                .when_some(rail, |d, rail_col| {
                    d.border_l(px(3.0)).border_color(rail_col).pl(px(9.0))
                })
                .text_size(crate::theme::text_caption())
                .line_height(crate::theme::lh_caption())
                .text_color(fg)
                .child(line.to_string())
        }))
}

fn count_diff_changes(diff: &str) -> (usize, usize) {
    let mut added = 0;
    let mut removed = 0;
    for line in diff.lines() {
        if line.starts_with('+') && !line.starts_with("+++") {
            added += 1;
        } else if line.starts_with('-') && !line.starts_with("---") {
            removed += 1;
        }
    }
    (added, removed)
}


pub(super) fn shorten_path(path: &str) -> String {
    if let Ok(home) = std::env::var("HOME")
        && let Some(rest) = path.strip_prefix(&home)
    {
        return format!("~{rest}");
    }
    // Also collapse POSIX/WSL home paths (`/home/<user>/...`, `/Users/<user>/...`) when
    // rendered from a Windows host where `$HOME` does not match the WSL path prefix.
    for prefix in ["/home/", "/Users/"] {
        if let Some(after) = path.strip_prefix(prefix)
            && let Some((_, rest)) = after.split_once('/')
        {
            return format!("~/{rest}");
        }
    }
    path.to_string()
}

fn compact_path_label(path: &str, cwd: &str) -> String {
    let base = cwd.trim_end_matches('/');
    if !base.is_empty()
        && let Some(rel) = path.strip_prefix(base)
        && let Some(trimmed) = rel.strip_prefix('/')
        && !trimmed.is_empty()
    {
        return trimmed.to_string();
    }
    shorten_path(path)
}

pub(super) fn human_tool_action(name: &str) -> &str {
    match name {
        "read_file" | "view_file" | "read" | "Read" => "读取",
        "edit_file" | "replace_file_content" | "multi_replace_file_content" | "edit" | "Edit" => {
            "编辑"
        }
        "write_file" | "write_to_file" | "write" | "Write" => "写入",
        "run_command" | "bash" | "shell" | "execute" | "Bash" => "命令",
        "grep_search" | "find_by_name" | "list_dir" | "glob" | "grep" | "search_web" => "搜索",
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::shorten_path;

    #[test]
    fn shorten_path_collapses_posix_home_even_from_other_host() {
        assert_eq!(
            shorten_path("/home/alice/.aio/worktrees/finance/feat-ui"),
            "~/.aio/worktrees/finance/feat-ui"
        );
        assert_eq!(
            shorten_path("/Users/bob/projects/demo"),
            "~/projects/demo"
        );
        assert_eq!(shorten_path("/opt/service/app"), "/opt/service/app");
    }
}

