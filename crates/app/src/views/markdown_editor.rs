//! Reusable integrated Markdown Code-Editor with inline formatting toolbar:
//! powered by `gpui-component`'s full `EditorState` (same engine as the Code tab) with
//! OpenIDEA Markdown syntax highlighting, soft wrap, code folding, line numbers, native
//! `Ctrl+F` search/replace, formatting toolbar, and live `TextView::markdown` preview.

use std::ops::Range;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, Context, Entity, Focusable as _, FontWeight, InteractiveElement, IntoElement,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, Window, div, px,
};
use gpui_base::input::{InputHighlighterFactory, TabSize};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Editor, EditorState};
use gpui_component::menu::PopupMenuItem;
use gpui_component::text::TextView;

use crate::theme::{
    ACCENT_BLUE, BG_ACTIVE, BG_CANVAS, BG_CHROME, BG_HOVER, BORDER_SUBTLE, EDITOR_BG, IconName,
    TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, c, fs, icon, matched_dropdown_menu, tip,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MarkdownEditorMode {
    #[default]
    Edit,
    Split,
    Preview,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarkdownFormatAction {
    /// `0` strips heading prefix; `1..=3` applies `# ` / `## ` / `### `.
    Heading(u8),
    Bold,
    Italic,
    Strikethrough,
    InlineCode,
    BulletList,
    OrderedList,
    TaskList,
    Quote,
    Link,
    Table,
    CodeBlock,
}

/// Computes an atomic UTF-8 byte edit `(replace_range, replacement, new_selection)` for a
/// Markdown formatting action so `Ctrl+Z` undoes it in a single step.
pub fn compute_markdown_edit(
    text: &str,
    selection: Range<usize>,
    action: MarkdownFormatAction,
) -> (Range<usize>, String, Range<usize>) {
    let len = text.len();
    let start = clamp_char_boundary(text, selection.start.min(len));
    let end = clamp_char_boundary(text, selection.end.min(len).max(start));
    let selected = &text[start..end];

    match action {
        MarkdownFormatAction::Bold => wrap_inline(start..end, selected, "**", "**", "加粗文本"),
        MarkdownFormatAction::Italic => wrap_inline(start..end, selected, "*", "*", "斜体文本"),
        MarkdownFormatAction::Strikethrough => {
            wrap_inline(start..end, selected, "~~", "~~", "删除文本")
        }
        MarkdownFormatAction::InlineCode => wrap_inline(start..end, selected, "`", "`", "code"),
        MarkdownFormatAction::Link => {
            if selected.is_empty() {
                let replacement = "[链接文字](https://)".to_owned();
                let sel_start = start + 1;
                let sel_end = sel_start + "链接文字".len();
                (start..end, replacement, sel_start..sel_end)
            } else {
                let replacement = format!("[{selected}](https://)");
                let url_start = start + 1 + selected.len() + 2;
                let url_end = url_start + "https://".len();
                (start..end, replacement, url_start..url_end)
            }
        }
        MarkdownFormatAction::CodeBlock => {
            let need_leading_nl = start > 0 && !text[..start].ends_with('\n');
            let prefix = if need_leading_nl { "\n```\n" } else { "```\n" };
            let body = if selected.is_empty() { "代码" } else { selected };
            let replacement = format!("{prefix}{body}\n```\n");
            let sel_start = start + prefix.len();
            let sel_end = sel_start + body.len();
            (start..end, replacement, sel_start..sel_end)
        }
        MarkdownFormatAction::Table => {
            let need_leading_nl = start > 0 && !text[..start].ends_with('\n');
            let prefix = if need_leading_nl { "\n" } else { "" };
            let table = "| 列 1 | 列 2 |\n| --- | --- |\n| 内容 | 内容 |\n";
            let replacement = format!("{prefix}{table}");
            let cursor = start + replacement.len();
            (start..end, replacement, cursor..cursor)
        }
        MarkdownFormatAction::Heading(level) => {
            let (line_start, line_end) = expand_to_full_lines(text, start, end);
            let block = &text[line_start..line_end];
            let heading_prefix = match level {
                1 => "# ",
                2 => "## ",
                3 => "### ",
                _ => "",
            };
            let updated: Vec<String> = block
                .split('\n')
                .map(|line| {
                    let stripped = strip_heading_prefix(line);
                    format!("{heading_prefix}{stripped}")
                })
                .collect();
            let replacement = updated.join("\n");
            let cursor = line_start + replacement.len();
            (line_start..line_end, replacement, cursor..cursor)
        }
        MarkdownFormatAction::BulletList => {
            prefix_lines(text, start, end, |_| "- ".to_owned())
        }
        MarkdownFormatAction::OrderedList => {
            prefix_lines(text, start, end, |idx| format!("{}. ", idx + 1))
        }
        MarkdownFormatAction::TaskList => {
            prefix_lines(text, start, end, |_| "- [ ] ".to_owned())
        }
        MarkdownFormatAction::Quote => prefix_lines(text, start, end, |_| "> ".to_owned()),
    }
}

/// Creates a Markdown-configured code `EditorState` with syntax highlighting, soft wrap,
/// folding, line numbers, and native `Ctrl+F` search/replace.
pub fn new_markdown_editor_state(
    placeholder: &'static str,
    highlighter_factory: InputHighlighterFactory,
    window: &mut Window,
    cx: &mut Context<EditorState>,
) -> EditorState {
    let mut state = EditorState::new(window, cx)
        .placeholder(placeholder)
        .line_number(true)
        .folding(true)
        .searchable(true)
        .soft_wrap(true)
        .indent_guides(true)
        .tab_size(TabSize {
            tab_size: 2,
            hard_tabs: false,
        });
    state.set_highlighter_factory(highlighter_factory, cx);
    state.set_highlighter("markdown", cx);
    state
}

/// Applies a Markdown formatting action directly to an `EditorState` and restores focus.
pub fn apply_markdown_action(
    state: &Entity<EditorState>,
    action: MarkdownFormatAction,
    window: &mut Window,
    cx: &mut App,
) {
    state.update(cx, |st, cx| {
        let current = st.value().to_string();
        let sel = st.selected_range();
        let (range, replacement, new_sel) = compute_markdown_edit(&current, sel, action);
        st.set_selected_range(range, cx);
        st.replace(replacement, window, cx);
        st.set_selected_range(new_sel, cx);
        st.focus(window, cx);
    });
}

/// Renders an integrated bordered Markdown code editor with an inline formatting toolbar
/// and Edit / Split / Preview mode switching.
#[allow(clippy::too_many_arguments)]
pub fn render_markdown_toolbar_editor<V: 'static>(
    id_prefix: &'static str,
    state: &Entity<EditorState>,
    mode: MarkdownEditorMode,
    min_height_px: f32,
    on_mode_change: impl Fn(&mut V, MarkdownEditorMode, &mut Context<V>) + Copy + 'static,
    window: &Window,
    cx: &mut Context<V>,
) -> AnyElement {
    let focused = state.read(cx).focus_handle(cx).is_focused(window);
    let preview_md = if mode != MarkdownEditorMode::Edit {
        state.read(cx).value().to_string()
    } else {
        String::new()
    };

    let state_heading = state.clone();
    let heading_dropdown = matched_dropdown_menu(
        Button::new(SharedString::from(format!("{id_prefix}-md-heading")))
            .ghost()
            .h(px(26.0))
            .px_2()
            .rounded_md()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .text_size(fs(12.0))
                    .text_color(c(TEXT_SECONDARY))
                    .child("正文")
                    .child(icon(IconName::ChevronDown, 11.0).text_color(c(TEXT_MUTED))),
            ),
        false,
        132.0,
        move |menu, _, _| {
            let items: [(&str, u8); 4] = [
                ("正文", 0),
                ("一级标题 H1", 1),
                ("二级标题 H2", 2),
                ("三级标题 H3", 3),
            ];
            let mut m = menu;
            for (lbl, lvl) in items {
                let st = state_heading.clone();
                m = m.item(PopupMenuItem::new(lbl).on_click(move |_, window, cx| {
                    apply_markdown_action(&st, MarkdownFormatAction::Heading(lvl), window, cx);
                }));
            }
            m
        },
    );

    let fmt_text_btn = |suffix: &'static str,
                        label: &'static str,
                        tooltip_text: &'static str,
                        bold: bool,
                        italic: bool,
                        strike: bool,
                        action: MarkdownFormatAction| {
        let st = state.clone();
        div()
            .id(SharedString::from(format!("{id_prefix}-{suffix}")))
            .h(px(26.0))
            .min_w(px(26.0))
            .px_1p5()
            .rounded_md()
            .cursor_pointer()
            .hover(|s| s.bg(c(BG_HOVER)).text_color(c(TEXT_PRIMARY)))
            .tooltip(tip(tooltip_text))
            .flex()
            .items_center()
            .justify_center()
            .text_size(fs(12.0))
            .when(bold, |d| d.font_weight(FontWeight::BOLD))
            .when(italic, |d| d.italic())
            .when(strike, |d| d.line_through())
            .text_color(c(TEXT_SECONDARY))
            .on_click(move |_, window, cx| {
                apply_markdown_action(&st, action, window, cx);
            })
            .child(label)
    };

    let fmt_icon_btn =
        |suffix: &'static str, ic: IconName, tooltip_text: &'static str, action: MarkdownFormatAction| {
            let st = state.clone();
            div()
                .id(SharedString::from(format!("{id_prefix}-{suffix}")))
                .w(px(26.0))
                .h(px(26.0))
                .rounded_md()
                .cursor_pointer()
                .hover(|s| s.bg(c(BG_HOVER)))
                .tooltip(tip(tooltip_text))
                .flex()
                .items_center()
                .justify_center()
                .on_click(move |_, window, cx| {
                    apply_markdown_action(&st, action, window, cx);
                })
                .child(icon(ic, 13.0).text_color(c(TEXT_SECONDARY)))
        };

    let mode_btn = |suffix: &'static str,
                    ic: IconName,
                    tooltip_text: &'static str,
                    target: MarkdownEditorMode| {
        let active = mode == target;
        div()
            .id(SharedString::from(format!("{id_prefix}-{suffix}")))
            .w(px(26.0))
            .h(px(26.0))
            .rounded_md()
            .cursor_pointer()
            .bg(if active { c(BG_ACTIVE) } else { c(BG_CANVAS) })
            .hover(|s| s.bg(if active { c(BG_ACTIVE) } else { c(BG_HOVER) }))
            .tooltip(tip(tooltip_text))
            .flex()
            .items_center()
            .justify_center()
            .on_click(cx.listener(move |this, _, _, cx| {
                on_mode_change(this, target, cx);
            }))
            .child(icon(ic, 13.0).text_color(if active {
                c(ACCENT_BLUE)
            } else {
                c(TEXT_MUTED)
            }))
    };

    div()
        .flex_1()
        .min_h(px(min_height_px))
        .w_full()
        .rounded(px(8.0))
        .bg(c(BG_CANVAS))
        .border_1()
        .border_color(if focused {
            c(ACCENT_BLUE)
        } else {
            c(BORDER_SUBTLE)
        })
        .overflow_hidden()
        .flex()
        .flex_col()
        .child(
            // Integrated 38px formatting toolbar
            div()
                .h(px(38.0))
                .px_2p5()
                .bg(c(BG_CHROME))
                .border_b_1()
                .border_color(c(BORDER_SUBTLE))
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_0p5()
                        .child(heading_dropdown)
                        .child(toolbar_sep())
                        .child(fmt_text_btn(
                            "b",
                            "B",
                            "加粗 (**文本**)",
                            true,
                            false,
                            false,
                            MarkdownFormatAction::Bold,
                        ))
                        .child(fmt_text_btn(
                            "i",
                            "I",
                            "斜体 (*文本*)",
                            false,
                            true,
                            false,
                            MarkdownFormatAction::Italic,
                        ))
                        .child(fmt_text_btn(
                            "s",
                            "S",
                            "删除线 (~~文本~~)",
                            false,
                            false,
                            true,
                            MarkdownFormatAction::Strikethrough,
                        ))
                        .child(fmt_text_btn(
                            "code",
                            "<>",
                            "行内代码 (`code`)",
                            false,
                            false,
                            false,
                            MarkdownFormatAction::InlineCode,
                        ))
                        .child(toolbar_sep())
                        .child(fmt_text_btn(
                            "ul",
                            "•",
                            "无序列表 (- )",
                            true,
                            false,
                            false,
                            MarkdownFormatAction::BulletList,
                        ))
                        .child(fmt_text_btn(
                            "ol",
                            "1.",
                            "有序列表 (1. )",
                            false,
                            false,
                            false,
                            MarkdownFormatAction::OrderedList,
                        ))
                        .child(fmt_icon_btn(
                            "task",
                            IconName::Check,
                            "任务清单 (- [ ] )",
                            MarkdownFormatAction::TaskList,
                        ))
                        .child(fmt_text_btn(
                            "quote",
                            "”",
                            "引用 (> )",
                            true,
                            false,
                            false,
                            MarkdownFormatAction::Quote,
                        ))
                        .child(toolbar_sep())
                        .child(fmt_icon_btn(
                            "link",
                            IconName::Link2,
                            "插入链接",
                            MarkdownFormatAction::Link,
                        ))
                        .child(fmt_icon_btn(
                            "table",
                            IconName::Table,
                            "插入 Markdown 表格",
                            MarkdownFormatAction::Table,
                        ))
                        .child(fmt_icon_btn(
                            "fence",
                            IconName::Code,
                            "插入代码块",
                            MarkdownFormatAction::CodeBlock,
                        )),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .gap_0p5()
                        .child(mode_btn(
                            "mode-edit",
                            IconName::PenLine,
                            "纯编辑模式",
                            MarkdownEditorMode::Edit,
                        ))
                        .child(mode_btn(
                            "mode-split",
                            IconName::Columns2,
                            "左右分栏（实时富文本预览）",
                            MarkdownEditorMode::Split,
                        ))
                        .child(mode_btn(
                            "mode-preview",
                            IconName::Eye,
                            "富文本预览模式",
                            MarkdownEditorMode::Preview,
                        )),
                ),
        )
        .child(
            // Editor / Split / Preview body fills 100% of remaining frame height dynamically
            div()
                .flex_1()
                .min_h_0()
                .w_full()
                .flex()
                .overflow_hidden()
                .when(mode != MarkdownEditorMode::Preview, |d| {
                    d.child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .bg(c(EDITOR_BG))
                            .overflow_hidden()
                            .when(mode == MarkdownEditorMode::Split, |left| {
                                left.border_r_1().border_color(c(BORDER_SUBTLE))
                            })
                            .child(
                                Editor::new(state)
                                    .h(gpui::relative(1.0))
                                    .size_full()
                                    .appearance(false)
                                    .bordered(false),
                            ),
                    )
                })
                .when(mode != MarkdownEditorMode::Edit, |d| {
                    let normalized =
                        crate::views::markdown::normalize_cjk_markdown_emphasis(&preview_md);
                    d.child(
                        div()
                            .id(SharedString::from(format!("{id_prefix}-preview-scroll")))
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .overflow_y_scroll()
                            .p_4()
                            .child(if preview_md.trim().is_empty() {
                                div()
                                    .text_xs()
                                    .text_color(c(TEXT_MUTED))
                                    .child("暂无内容，开始输入即可实时预览...")
                                    .into_any_element()
                            } else {
                                TextView::markdown(
                                    SharedString::from(format!("{id_prefix}-preview")),
                                    normalized,
                                )
                                .selectable(true)
                                .into_any_element()
                            }),
                    )
                }),
        )
        .into_any_element()
}

fn toolbar_sep() -> impl IntoElement {
    div()
        .w(px(1.0))
        .h(px(14.0))
        .mx_1()
        .flex_shrink_0()
        .bg(c(BORDER_SUBTLE))
}

fn clamp_char_boundary(s: &str, mut idx: usize) -> usize {
    idx = idx.min(s.len());
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

fn wrap_inline(
    range: Range<usize>,
    selected: &str,
    left: &str,
    right: &str,
    placeholder: &str,
) -> (Range<usize>, String, Range<usize>) {
    let inner = if selected.is_empty() {
        placeholder
    } else {
        selected
    };
    let replacement = format!("{left}{inner}{right}");
    let sel_start = range.start + left.len();
    let sel_end = sel_start + inner.len();
    (range, replacement, sel_start..sel_end)
}

fn expand_to_full_lines(text: &str, start: usize, end: usize) -> (usize, usize) {
    let line_start = text[..start].rfind('\n').map_or(0, |p| p + 1);
    let line_end = text[end..].find('\n').map_or(text.len(), |p| end + p);
    (line_start, line_end)
}

fn strip_heading_prefix(line: &str) -> &str {
    let trimmed = line.trim_start_matches('#');
    if trimmed.len() < line.len() && trimmed.starts_with(' ') {
        trimmed.trim_start_matches(' ')
    } else {
        line
    }
}

fn prefix_lines(
    text: &str,
    start: usize,
    end: usize,
    prefix_fn: impl Fn(usize) -> String,
) -> (Range<usize>, String, Range<usize>) {
    let (line_start, line_end) = expand_to_full_lines(text, start, end);
    let block = &text[line_start..line_end];
    let updated: Vec<String> = block
        .split('\n')
        .enumerate()
        .map(|(i, line)| format!("{}{line}", prefix_fn(i)))
        .collect();
    let replacement = updated.join("\n");
    let cursor = line_start + replacement.len();
    (line_start..line_end, replacement, cursor..cursor)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wraps_selected_text_and_inserts_placeholders_when_empty() {
        let (r, rep, sel) = compute_markdown_edit("hello world", 6..11, MarkdownFormatAction::Bold);
        assert_eq!(r, 6..11);
        assert_eq!(rep, "**world**");
        assert_eq!(sel, 8..13);

        let (r2, rep2, sel2) = compute_markdown_edit("", 0..0, MarkdownFormatAction::InlineCode);
        assert_eq!(r2, 0..0);
        assert_eq!(rep2, "`code`");
        assert_eq!(sel2, 1..5);
    }

    #[test]
    fn applies_headings_and_ordered_lists_across_lines() {
        let (r, rep, _) = compute_markdown_edit(
            "## 旧标题\n正文",
            0..4,
            MarkdownFormatAction::Heading(1),
        );
        assert_eq!(r, 0.."## 旧标题".len());
        assert_eq!(rep, "# 旧标题");

        let (r2, rep2, _) = compute_markdown_edit(
            "第一步\n第二步",
            0.."第一步\n第二步".len(),
            MarkdownFormatAction::OrderedList,
        );
        assert_eq!(r2, 0.."第一步\n第二步".len());
        assert_eq!(rep2, "1. 第一步\n2. 第二步");
    }
}
