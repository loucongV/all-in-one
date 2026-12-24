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
    BG_CANVAS, BORDER_SUBTLE, EDITOR_BG, IconName, TEXT_MUTED, TEXT_PRIMARY, c, icon, tip,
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
        crate::ui::segmented_item(
            SharedString::from(format!("{id_prefix}-{suffix}")),
            active,
        )
        .w(px(26.0))
        .h(px(22.0))
        .px_0()
        .tooltip(tip(tooltip_text))
        .on_click(cx.listener(move |this, _, _, cx| {
            handler(this, target, cx);
        }))
        .child(icon(ic, 13.0).text_color(if active {
            c(TEXT_PRIMARY)
        } else {
            c(TEXT_MUTED)
        }))
    };

    crate::ui::segmented_track()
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
    md_cache: &crate::views::markdown::MarkdownTextViewCache,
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
            let preview_key = format!("{id_prefix}-preview");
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
                            .text_size(crate::theme::text_caption())
                            .line_height(crate::theme::lh_caption())
                            .text_color(c(TEXT_MUTED))
                            .child("暂无内容，开始输入即可实时预览...")
                            .into_any_element()
                    } else {
                        let tv_state = md_cache.get_or_update(&preview_key, &preview_md, cx);
                        div()
                            .w_full()
                            .max_w(gpui::rems(crate::theme::PROSE_MAX_WIDTH_REMS))
                            .text_size(crate::theme::text_body())
                            .line_height(crate::theme::lh_body())
                            .text_color(c(crate::theme::TEXT_PRIMARY))
                            .child(
                                TextView::new(&tv_state)
                                    .style(crate::theme::markdown_prose_style())
                                    .selectable(true),
                            )
                            .into_any_element()
                    }),
            )
        })
        .into_any_element()
}
