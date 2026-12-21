//! Editor-stage Diff viewer supporting IDEA-style Side-by-Side (default) and Unified views.

use aio_code::{DiffLineKind, GitFileKind, SideBySideCell, SideBySideRow, UnifiedDiffRow};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    Context, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, px,
};

use super::{ActiveDiffView, DiffSource, DiffViewMode};
use crate::theme::{
    ACCENT_AMBER, ACCENT_BLUE, ACCENT_BLUE_BG, ACCENT_GREEN, ACCENT_RED, ACCENT_RED_BG, BG_CARD,
    BG_CHROME, BG_HOVER, BORDER_STRONG, BORDER_SUBTLE, EDITOR_BG, IconName, TEXT_MUTED,
    TEXT_PRIMARY, TEXT_SECONDARY, c, fs, icon, tip,
};
use crate::views::code::{CodeWorkbenchView, EditorPane};

const DIFF_ADD_LINE_BG: u32 = 0x13261C;
const DIFF_DEL_LINE_BG: u32 = 0x2B171B;
const DIFF_EMPTY_SLOT_BG: u32 = 0x14161A;
const DIFF_HUNK_BG: u32 = 0x182130;

impl CodeWorkbenchView {
    pub(crate) fn render_git_diff_view(
        &self,
        active: &ActiveDiffView,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let mode = self.git.diff_mode;
        let source_badge = match &active.source {
            DiffSource::WorkingTree { kind } => format!("工作区 · {}", kind.label()),
            DiffSource::Stash { stash_ref } => format!("Stash · {stash_ref}"),
            DiffSource::Commit { short_hash, .. } => format!("Commit · {short_hash}"),
        };
        let multi_repo = self.git.repos.len() > 1;
        let display_path = if multi_repo {
            format!("{} / {}", active.repo_name, active.rel_path)
        } else {
            active.rel_path.clone()
        };
        let is_deleted = matches!(
            active.source,
            DiffSource::WorkingTree {
                kind: GitFileKind::Deleted
            }
        );
        let open_path = self
            .git
            .repo_by_root(&active.repo_root)
            .map(|r| r.host_file_path(&active.rel_path))
            .unwrap_or_else(|| active.repo_root.join(&active.rel_path));
        let rollback_entry = matches!(active.source, DiffSource::WorkingTree { .. })
            .then(|| self.git.find_change(&active.repo_root, &active.rel_path).cloned())
            .flatten();
        let rollback_repo = active.repo_root.clone();

        div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .h_full()
            .bg(c(EDITOR_BG))
            .flex()
            .flex_col()
            .overflow_hidden()
            // Diff header bar
            .child(
                div()
                    .h(px(34.0))
                    .w_full()
                    .flex_shrink_0()
                    .bg(c(BG_CHROME))
                    .border_b_1()
                    .border_color(c(BORDER_SUBTLE))
                    .px_2p5()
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
                            .gap_2()
                            .child(icon(IconName::FileDiff, 13.5).text_color(c(ACCENT_BLUE)))
                            .child(
                                div()
                                    .truncate()
                                    .text_size(fs(12.0))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(c(TEXT_PRIMARY))
                                    .child(display_path),
                            )
                            .child(
                                div()
                                    .px_1p5()
                                    .py_0p5()
                                    .rounded_sm()
                                    .bg(c(BG_CARD))
                                    .border_1()
                                    .border_color(c(BORDER_SUBTLE))
                                    .flex_shrink_0()
                                    .text_size(fs(10.5))
                                    .text_color(c(TEXT_SECONDARY))
                                    .child(source_badge),
                            )
                            .when(!active.loading && active.error.is_none(), |d| {
                                d.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_1()
                                        .flex_shrink_0()
                                        .text_size(fs(11.0))
                                        .child(
                                            div()
                                                .text_color(c(ACCENT_GREEN))
                                                .child(format!("+{}", active.diff.additions)),
                                        )
                                        .child(
                                            div()
                                                .text_color(c(ACCENT_RED))
                                                .child(format!("-{}", active.diff.deletions)),
                                        ),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .flex_shrink_0()
                            // Side-by-Side / Unified segmented toggle
                            .child(
                                div()
                                    .rounded_md()
                                    .bg(c(BG_CARD))
                                    .border_1()
                                    .border_color(c(BORDER_STRONG))
                                    .p_0p5()
                                    .flex()
                                    .items_center()
                                    .gap_0p5()
                                    .child(self.render_diff_mode_btn(
                                        "code-diff-mode-sbs",
                                        "并排",
                                        mode == DiffViewMode::SideBySide,
                                        DiffViewMode::SideBySide,
                                        cx,
                                    ))
                                    .child(self.render_diff_mode_btn(
                                        "code-diff-mode-uni",
                                        "统一",
                                        mode == DiffViewMode::Unified,
                                        DiffViewMode::Unified,
                                        cx,
                                    )),
                            )
                            .when(!is_deleted, |d| {
                                d.child(
                                    div()
                                        .id("code-diff-open-source")
                                        .h(px(24.0))
                                        .px_2()
                                        .rounded_md()
                                        .bg(c(BG_CARD))
                                        .border_1()
                                        .border_color(c(BORDER_STRONG))
                                        .cursor_pointer()
                                        .hover(|s| s.bg(c(BG_HOVER)))
                                        .flex()
                                        .items_center()
                                        .gap_1()
                                        .text_size(fs(11.0))
                                        .text_color(c(TEXT_SECONDARY))
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.git.active_diff = None;
                                            this.open_file(
                                                open_path.clone(),
                                                EditorPane::Primary,
                                                None,
                                                true,
                                                window,
                                                cx,
                                            );
                                        }))
                                        .child(
                                            icon(IconName::FileCode, 11.5)
                                                .text_color(c(TEXT_SECONDARY)),
                                        )
                                        .child("源文件"),
                                )
                            })
                            .when_some(rollback_entry, |d, entry| {
                                d.child(
                                    div()
                                        .id("code-diff-rollback-btn")
                                        .h(px(24.0))
                                        .px_2()
                                        .rounded_md()
                                        .bg(c(ACCENT_RED_BG))
                                        .border_1()
                                        .border_color(c(ACCENT_RED))
                                        .cursor_pointer()
                                        .hover(|s| s.opacity(0.9))
                                        .flex()
                                        .items_center()
                                        .gap_1()
                                        .text_size(fs(11.0))
                                        .text_color(c(ACCENT_RED))
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.git_rollback_entries(
                                                rollback_repo.clone(),
                                                vec![entry.clone()],
                                                window,
                                                cx,
                                            );
                                        }))
                                        .child(icon(IconName::Undo2, 11.5).text_color(c(ACCENT_RED)))
                                        .child("回滚"),
                                )
                            })
                            .child(
                                div()
                                    .id("code-diff-close-btn")
                                    .w(px(24.0))
                                    .h(px(24.0))
                                    .rounded_md()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(c(BG_HOVER)))
                                    .tooltip(tip("关闭 Diff 视图 (Esc)"))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.close_diff_view(cx);
                                    }))
                                    .child(icon(IconName::X, 13.0).text_color(c(TEXT_SECONDARY))),
                            ),
                    ),
            )
            // Diff body
            .child(if active.loading {
                div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(fs(12.5))
                    .text_color(c(TEXT_MUTED))
                    .child("正在加载 Diff...")
                    .into_any_element()
            } else if let Some(ref err) = active.error {
                div()
                    .flex_1()
                    .p_6()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap_2()
                    .child(icon(IconName::TriangleAlert, 20.0).text_color(c(ACCENT_AMBER)))
                    .child(
                        div()
                            .text_size(fs(12.5))
                            .text_color(c(TEXT_SECONDARY))
                            .child(err.clone()),
                    )
                    .into_any_element()
            } else if active.diff.is_binary {
                div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(fs(12.5))
                    .text_color(c(TEXT_MUTED))
                    .child("二进制文件，暂不支持文本 Diff 对比")
                    .into_any_element()
            } else if active.diff.is_empty() {
                div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(fs(12.5))
                    .text_color(c(TEXT_MUTED))
                    .child("文件内容无文本差异")
                    .into_any_element()
            } else {
                match mode {
                    DiffViewMode::SideBySide => {
                        render_side_by_side_body(&active.diff.side_by_side).into_any_element()
                    }
                    DiffViewMode::Unified => {
                        render_unified_body(&active.diff.unified).into_any_element()
                    }
                }
            })
    }

    fn render_diff_mode_btn(
        &self,
        id: &'static str,
        label: &'static str,
        active: bool,
        mode: DiffViewMode,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        div()
            .id(id)
            .h(px(20.0))
            .px_2()
            .rounded_sm()
            .cursor_pointer()
            .bg(if active { c(ACCENT_BLUE_BG) } else { c(BG_CARD) })
            .flex()
            .items_center()
            .text_size(fs(11.0))
            .text_color(if active {
                c(ACCENT_BLUE)
            } else {
                c(TEXT_SECONDARY)
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                this.set_diff_view_mode(mode, cx);
            }))
            .child(label)
    }
}

fn render_side_by_side_body(rows: &[SideBySideRow]) -> impl IntoElement {
    div()
        .id("code-git-diff-sbs-scroll")
        .flex_1()
        .min_h_0()
        .w_full()
        .overflow_y_scroll()
        .font_family("JetBrains Mono")
        .text_size(fs(12.0))
        .child(
            div()
                .w_full()
                .flex()
                .flex_col()
                .children(rows.iter().enumerate().map(|(ix, row)| match row {
                    SideBySideRow::HunkHeader(hdr) => div()
                        .id(SharedString::from(format!("diff-sbs-h-{ix}")))
                        .w_full()
                        .px_3()
                        .py_0p5()
                        .bg(c(DIFF_HUNK_BG))
                        .border_y_1()
                        .border_color(c(BORDER_SUBTLE))
                        .text_size(fs(11.0))
                        .text_color(c(ACCENT_BLUE))
                        .child(hdr.clone())
                        .into_any_element(),
                    SideBySideRow::Pair { left, right } => div()
                        .id(SharedString::from(format!("diff-sbs-r-{ix}")))
                        .w_full()
                        .flex()
                        .items_stretch()
                        .child(render_sbs_cell(left.as_ref()))
                        .child(div().w(px(1.0)).flex_shrink_0().bg(c(BORDER_SUBTLE)))
                        .child(render_sbs_cell(right.as_ref()))
                        .into_any_element(),
                })),
        )
}

fn render_sbs_cell(cell: Option<&SideBySideCell>) -> impl IntoElement {
    let (bg, gutter_color, text_color, line_no, text) = match cell {
        Some(c_cell) => {
            let (bg, gc, tc) = match c_cell.kind {
                DiffLineKind::Added => (DIFF_ADD_LINE_BG, ACCENT_GREEN, TEXT_PRIMARY),
                DiffLineKind::Deleted => (DIFF_DEL_LINE_BG, ACCENT_RED, TEXT_PRIMARY),
                DiffLineKind::Context => (EDITOR_BG, TEXT_MUTED, TEXT_SECONDARY),
                DiffLineKind::Header => (DIFF_HUNK_BG, ACCENT_BLUE, ACCENT_BLUE),
            };
            (
                bg,
                gc,
                tc,
                c_cell.line_no.map(|n| n.to_string()).unwrap_or_default(),
                c_cell.text.clone(),
            )
        }
        None => (
            DIFF_EMPTY_SLOT_BG,
            TEXT_MUTED,
            TEXT_MUTED,
            String::new(),
            String::new(),
        ),
    };

    div()
        .flex_1()
        .min_w_0()
        .min_h(px(20.0))
        .bg(c(bg))
        .flex()
        .items_start()
        .child(
            div()
                .w(px(44.0))
                .flex_shrink_0()
                .px_1p5()
                .py(px(1.5))
                .text_right()
                .text_size(fs(11.0))
                .text_color(c(gutter_color))
                .child(line_no),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .px_2()
                .py(px(1.5))
                .text_color(c(text_color))
                .whitespace_nowrap()
                .overflow_x_hidden()
                .child(text),
        )
}

fn render_unified_body(rows: &[UnifiedDiffRow]) -> impl IntoElement {
    div()
        .id("code-git-diff-uni-scroll")
        .flex_1()
        .min_h_0()
        .w_full()
        .overflow_scroll()
        .font_family("JetBrains Mono")
        .text_size(fs(12.0))
        .child(
            div()
                .w_full()
                .flex()
                .flex_col()
                .children(rows.iter().enumerate().map(|(ix, row)| {
                    if row.kind == DiffLineKind::Header {
                        return div()
                            .id(SharedString::from(format!("diff-uni-h-{ix}")))
                            .w_full()
                            .px_3()
                            .py_0p5()
                            .bg(c(DIFF_HUNK_BG))
                            .border_y_1()
                            .border_color(c(BORDER_SUBTLE))
                            .text_size(fs(11.0))
                            .text_color(c(ACCENT_BLUE))
                            .child(row.text.clone())
                            .into_any_element();
                    }
                    let (bg, sign, sign_color, text_color) = match row.kind {
                        DiffLineKind::Added => (DIFF_ADD_LINE_BG, "+", ACCENT_GREEN, TEXT_PRIMARY),
                        DiffLineKind::Deleted => (DIFF_DEL_LINE_BG, "-", ACCENT_RED, TEXT_PRIMARY),
                        DiffLineKind::Context => (EDITOR_BG, " ", TEXT_MUTED, TEXT_SECONDARY),
                        DiffLineKind::Header => (DIFF_HUNK_BG, "@", ACCENT_BLUE, ACCENT_BLUE),
                    };
                    div()
                        .id(SharedString::from(format!("diff-uni-r-{ix}")))
                        .w_full()
                        .min_h(px(20.0))
                        .bg(c(bg))
                        .flex()
                        .items_start()
                        .child(
                            div()
                                .w(px(44.0))
                                .flex_shrink_0()
                                .px_1p5()
                                .py(px(1.5))
                                .text_right()
                                .text_size(fs(11.0))
                                .text_color(c(TEXT_MUTED))
                                .child(
                                    row.old_line.map(|n| n.to_string()).unwrap_or_default(),
                                ),
                        )
                        .child(
                            div()
                                .w(px(44.0))
                                .flex_shrink_0()
                                .px_1p5()
                                .py(px(1.5))
                                .text_right()
                                .text_size(fs(11.0))
                                .text_color(c(TEXT_MUTED))
                                .child(
                                    row.new_line.map(|n| n.to_string()).unwrap_or_default(),
                                ),
                        )
                        .child(
                            div()
                                .w(px(18.0))
                                .flex_shrink_0()
                                .py(px(1.5))
                                .text_center()
                                .font_weight(gpui::FontWeight::BOLD)
                                .text_color(c(sign_color))
                                .child(sign),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .pr_3()
                                .py(px(1.5))
                                .text_color(c(text_color))
                                .whitespace_nowrap()
                                .child(row.text.clone()),
                        )
                        .into_any_element()
                })),
        )
}
