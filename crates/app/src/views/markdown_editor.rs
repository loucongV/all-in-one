//! Borderless, edge-to-edge Markdown Code Editor powered by `gpui-component`'s `EditorState`
//! (same Islands Dark engine as the Code Workbench: line numbers, Markdown syntax highlighting,
//! code folding, soft wrap, and native `Ctrl+F` search/replace), paired with a compact header
//! mode switcher (`Edit` / `Split` / `Preview`) and live `TextView::markdown` preview.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, Context, Entity, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, px,
};
use gpui_base::input::{InputHighlighterFactory, TabSize};
use gpui_component::input::{Editor, EditorState};
use gpui_component::text::TextView;

use crate::theme::{
    ACCENT_BLUE, BG_ACTIVE, BG_CANVAS, BG_CHROME, BG_HOVER, BORDER_SUBTLE, EDITOR_BG, IconName,
    TEXT_MUTED, c, icon, tip,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MarkdownEditorMode {
    #[default]
    Edit,
    Split,
    Preview,
}

/// Builds a full `EditorState` configured for Markdown editing with OpenIDEA syntax highlighting,
/// line numbers, code folding, soft wrap, and native `Ctrl+F` search/replace.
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

/// Compact 3-way view-mode switcher (`编辑` / `分屏` / `预览`) meant to sit inline inside
/// a document's top `38px` sub-toolbar.
pub fn render_markdown_mode_switcher<V: 'static>(
    id_prefix: &'static str,
    mode: MarkdownEditorMode,
    on_mode_change: impl Fn(&mut V, MarkdownEditorMode, &mut Context<V>) + Clone + 'static,
    cx: &mut Context<V>,
) -> AnyElement {
    let mode_btn = |suffix: &'static str,
                    ic: IconName,
                    tooltip_text: &'static str,
                    target: MarkdownEditorMode| {
        let active = mode == target;
        let handler = on_mode_change.clone();
        div()
            .id(SharedString::from(format!("{id_prefix}-{suffix}")))
            .w(px(24.0))
            .h(px(22.0))
            .rounded_sm()
            .cursor_pointer()
            .bg(if active { c(BG_ACTIVE) } else { c(BG_CHROME) })
            .hover(|s| s.bg(if active { c(BG_ACTIVE) } else { c(BG_HOVER) }))
            .tooltip(tip(tooltip_text))
            .flex()
            .items_center()
            .justify_center()
            .on_click(cx.listener(move |this, _, _, cx| {
                handler(this, target, cx);
            }))
            .child(icon(ic, 12.5).text_color(if active {
                c(ACCENT_BLUE)
            } else {
                c(TEXT_MUTED)
            }))
    };

    div()
        .p(px(2.0))
        .rounded_md()
        .bg(c(BG_CHROME))
        .border_1()
        .border_color(c(BORDER_SUBTLE))
        .flex()
        .items_center()
        .gap(px(2.0))
        .child(mode_btn(
            "mode-edit",
            IconName::Pencil,
            "纯代码编辑视图",
            MarkdownEditorMode::Edit,
        ))
        .child(mode_btn(
            "mode-split",
            IconName::Columns2,
            "左编辑 / 右实时预览",
            MarkdownEditorMode::Split,
        ))
        .child(mode_btn(
            "mode-preview",
            IconName::Eye,
            "纯 Markdown 预览视图",
            MarkdownEditorMode::Preview,
        ))
        .into_any_element()
}

/// Full-bleed, borderless Islands Dark Markdown code editor + optional live Markdown preview.
pub fn render_markdown_code_canvas<V: 'static>(
    id_prefix: &'static str,
    state: &Entity<EditorState>,
    mode: MarkdownEditorMode,
    cx: &mut Context<V>,
) -> AnyElement {
    let preview_md = if mode == MarkdownEditorMode::Edit {
        String::new()
    } else {
        state.read(cx).value().to_string()
    };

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
                    .min_h_0()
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
            let normalized = crate::views::markdown::normalize_cjk_markdown_emphasis(&preview_md);
            d.child(
                div()
                    .id(SharedString::from(format!("{id_prefix}-preview-scroll")))
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .overflow_y_scroll()
                    .bg(c(BG_CANVAS))
                    .px_6()
                    .py_5()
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
        })
        .into_any_element()
}
