use aio_workbench::SessionViewSnapshot;
use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, MouseButton, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, img, prelude::FluentBuilder as _, px,
};

use super::super::mentions::PendingContextRef;
use super::super::single_line_preview;
use super::super::timeline::TimelineSlot;
use crate::app_view::AioApp;
use crate::theme::{
    ACCENT_AMBER, ACCENT_AMBER_BG, ACCENT_BLUE, ACCENT_BLUE_BG, ACCENT_GREEN, ACCENT_GREEN_BG,
    BG_CARD, BG_HOVER, BG_PANEL, BORDER_STRONG, BORDER_SUBTLE, IconName, TEXT_MUTED, TEXT_PRIMARY,
    TEXT_SECONDARY, c, icon, tip,
};

struct PendingRefChipSpec {
    id_prefix: String,
    idx: usize,
    icon_name: IconName,
    icon_color: u32,
    bg_color: u32,
    border_color: u32,
    hover_border_color: u32,
    max_width: f32,
    label: String,
    tooltip: String,
}

fn render_pending_ref_chip(
    spec: PendingRefChipSpec,
    on_remove: impl Fn(&mut AioApp, &gpui::ClickEvent, &mut gpui::Window, &mut Context<AioApp>)
        + 'static,
    cx: &mut Context<AioApp>,
) -> gpui::Stateful<gpui::Div> {
    let tooltip_text = spec.tooltip;
    let hover_border = spec.hover_border_color;
    div()
        .id(SharedString::from(format!(
            "{}-{}",
            spec.id_prefix, spec.idx
        )))
        .h(px(26.0))
        .pl_2()
        .pr_1()
        .rounded_md()
        .bg(c(spec.bg_color))
        .border_1()
        .border_color(c(spec.border_color))
        .hover(move |s| s.border_color(c(hover_border)))
        .tooltip(move |window, cx| {
            gpui_component::tooltip::Tooltip::new(tooltip_text.clone()).build(window, cx)
        })
        .flex()
        .items_center()
        .gap_1p5()
        .child(icon(spec.icon_name, 12.0).text_color(c(spec.icon_color)))
        .child(
            div()
                .max_w(px(spec.max_width))
                .truncate()
                .text_size(crate::theme::text_caption())
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(c(TEXT_PRIMARY))
                .child(spec.label),
        )
        .child(
            div()
                .id(SharedString::from(format!(
                    "rm-{}-{}",
                    spec.id_prefix, spec.idx
                )))
                .w(px(16.0))
                .h(px(16.0))
                .rounded_sm()
                .cursor_pointer()
                .hover(|s| s.bg(c(BG_HOVER)))
                .flex()
                .items_center()
                .justify_center()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(on_remove))
                .child(icon(IconName::X, 10.5).text_color(c(TEXT_SECONDARY))),
        )
}

fn render_clear_all_link(
    id: impl Into<SharedString>,
    on_clear: impl Fn(&mut AioApp, &gpui::ClickEvent, &mut gpui::Window, &mut Context<AioApp>)
        + 'static,
    cx: &mut Context<AioApp>,
) -> impl IntoElement {
    div()
        .id(id.into())
        .px_1p5()
        .py_0p5()
        .rounded_sm()
        .cursor_pointer()
        .hover(|s| s.bg(c(BG_HOVER)))
        .text_size(crate::theme::text_caption())
        .text_color(c(TEXT_MUTED))
        .on_click(cx.listener(on_clear))
        .child("清空")
}

impl AioApp {
    pub(super) fn render_queued_prompts_bar(
        &self,
        slot: TimelineSlot,
        snap: &SessionViewSnapshot,
        is_running: bool,
        supports_live_steer: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let prefix = slot.id_prefix();
        let queued_sid = snap.record.id.clone();
        let queued_count = snap.queued_prompts.len();
        div()
            .w_full()
            .min_w_0()
            .max_w(gpui::rems(crate::theme::PROSE_MAX_WIDTH_REMS))
            .rounded_xl()
            .bg(c(BG_PANEL))
            .border_1()
            .border_color(c(BORDER_SUBTLE))
            .px_3()
            .py_2()
            .flex()
            .flex_col()
            .gap_1p5()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .text_size(crate::theme::text_caption())
                            .text_color(c(TEXT_MUTED))
                            .child(
                                div()
                                    .w(px(6.0))
                                    .h(px(6.0))
                                    .rounded_full()
                                    .bg(c(ACCENT_BLUE)),
                            )
                            .child(format!(
                                "待发送队列 · {queued_count} 条{}",
                                if is_running {
                                    "（当前轮次完成后自动发送）"
                                } else {
                                    ""
                                }
                            )),
                    )
                    .when(is_running && supports_live_steer, |hdr| {
                        let steer_sid = queued_sid.clone();
                        hdr.child(
                            div()
                                .id(SharedString::from(format!("{prefix}-queued-steer-now")))
                                .px_2()
                                .py_0p5()
                                .rounded_sm()
                                .cursor_pointer()
                                .bg(c(ACCENT_BLUE_BG))
                                .text_size(crate::theme::text_caption())
                                .text_color(c(ACCENT_BLUE))
                                .tooltip(tip("立即插话到当前执行轮次 (Alt+M)"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(outcome) =
                                        this.service.steer_next_queued_prompt(&steer_sid)
                                    {
                                        if outcome
                                            == aio_workbench::PromptDispatchOutcome::Steered
                                        {
                                            this.show_toast("已立即插话到当前执行轮次", cx);
                                        }
                                        this.scroll_timeline_to_bottom_for(slot, cx);
                                    }
                                    cx.notify();
                                }))
                                .child("立即插话"),
                        )
                    })
                    .when(!is_running, |hdr| {
                        let flush_sid = queued_sid.clone();
                        hdr.child(
                            div()
                                .id(SharedString::from(format!("{prefix}-queued-flush-now")))
                                .px_2()
                                .py_0p5()
                                .rounded_sm()
                                .cursor_pointer()
                                .bg(c(ACCENT_BLUE_BG))
                                .text_size(crate::theme::text_caption())
                                .text_color(c(ACCENT_BLUE))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.service.flush_next_queued_prompt(&flush_sid);
                                    cx.notify();
                                }))
                                .child("立即发送"),
                        )
                    }),
            )
            .children(snap.queued_prompts.iter().enumerate().map(|(qi, item)| {
                let edit_sid = queued_sid.clone();
                let edit_id = item.id.clone();
                let edit_btn_sid = queued_sid.clone();
                let edit_btn_id = item.id.clone();
                let rm_sid = queued_sid.clone();
                let rm_id = item.id.clone();
                let preview = single_line_preview(&item.text, 120);
                let img_suffix = if item.image_paths.is_empty() {
                    String::new()
                } else {
                    format!(" · {} 张图片", item.image_paths.len())
                };
                div()
                    .id(SharedString::from(format!("{prefix}-queued-prompt-row-{qi}")))
                    .w_full()
                    .min_w_0()
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .bg(c(BG_CARD))
                    .hover(|s| s.bg(c(BG_HOVER)))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .tooltip(tip("点击撤回至输入框编辑"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.recall_queued_prompt_for_edit(slot, &edit_sid, &edit_id, window, cx);
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(crate::theme::text_caption())
                            .text_color(c(TEXT_SECONDARY))
                            .child(format!("{preview}{img_suffix}")),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap_0p5()
                            .child(
                                div()
                                    .id(SharedString::from(format!(
                                        "{prefix}-edit-queued-prompt-{qi}"
                                    )))
                                    .w(px(22.0))
                                    .h(px(22.0))
                                    .rounded_sm()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(c(BG_PANEL)))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .tooltip(tip("撤回至输入框编辑"))
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation()
                                    })
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.recall_queued_prompt_for_edit(
                                            slot,
                                            &edit_btn_sid,
                                            &edit_btn_id,
                                            window,
                                            cx,
                                        );
                                    }))
                                    .child(icon(IconName::Pencil, 12.0).text_color(c(TEXT_MUTED))),
                            )
                            .child(
                                div()
                                    .id(SharedString::from(format!(
                                        "{prefix}-rm-queued-prompt-{qi}"
                                    )))
                                    .w(px(22.0))
                                    .h(px(22.0))
                                    .rounded_sm()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(c(BG_PANEL)))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .tooltip(tip("取消排队"))
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation()
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.service.remove_queued_prompt(&rm_sid, &rm_id);
                                        cx.notify();
                                    }))
                                    .child(icon(IconName::X, 12.0).text_color(c(TEXT_MUTED))),
                            ),
                    )
            }))
    }

    pub(super) fn render_pending_attachment_rows(
        &self,
        slot: TimelineSlot,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let prefix = slot.id_prefix();
        let mut rows: Vec<AnyElement> = Vec::new();
        let pending_ctx = self.pending_context_refs_for(slot);
        let pending_vault = self.pending_vault_refs_for(slot);
        let pending_code = self.pending_code_refs_for(slot);
        let pending_imgs = self.pending_images_for(slot);

        if !pending_ctx.is_empty() {
            let show_clear_all = pending_ctx.len() > 1;
            rows.push(
                div()
                    .w_full()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_1p5()
                    .children(pending_ctx.iter().enumerate().map(|(idx, ctx_ref)| {
                        let (icon_name, bg_color, border_color, hover_border, icon_color, tip_text) =
                            match ctx_ref {
                                PendingContextRef::Session(_) => (
                                    IconName::MessagesSquare,
                                    crate::theme::ACCENT_PURPLE_BG,
                                    crate::theme::ACCENT_PURPLE_BORDER,
                                    crate::theme::ACCENT_PURPLE,
                                    crate::theme::ACCENT_PURPLE,
                                    "发送时自动带入该历史会话上下文（超长会话将自动 AI 提炼并缓存）",
                                ),
                                PendingContextRef::Host(_) => (
                                    IconName::Server,
                                    ACCENT_GREEN_BG,
                                    crate::theme::ACCENT_GREEN_BORDER,
                                    ACCENT_GREEN,
                                    ACCENT_GREEN,
                                    "发送时自动将主机 IP、端口、账号与认证凭据提供给 AI，聊天记录脱敏显示",
                                ),
                                PendingContextRef::Database(_) => (
                                    IconName::Database,
                                    ACCENT_BLUE_BG,
                                    crate::theme::ACCENT_BLUE_BORDER,
                                    ACCENT_BLUE,
                                    ACCENT_BLUE,
                                    "发送时自动将数据库连接信息与凭据提供给 AI，聊天记录脱敏显示",
                                ),
                            };
                        render_pending_ref_chip(
                            PendingRefChipSpec {
                                id_prefix: format!("{prefix}-pending-ctx-ref"),
                                idx,
                                icon_name,
                                icon_color,
                                bg_color,
                                border_color,
                                hover_border_color: hover_border,
                                max_width: 240.0,
                                label: ctx_ref.chip_label(),
                                tooltip: tip_text.to_owned(),
                            },
                            move |this, _, _, cx| this.remove_pending_context_ref_for(slot, idx, cx),
                            cx,
                        )
                    }))
                    .when(show_clear_all, |row| {
                        row.child(render_clear_all_link(
                            format!("{prefix}-clear-all-pending-ctx-refs"),
                            move |this, _, _, cx| this.clear_pending_context_refs_for(slot, cx),
                            cx,
                        ))
                    })
                    .into_any_element(),
            );
        }

        if !pending_vault.is_empty() {
            let show_clear_all = pending_vault.len() > 1;
            rows.push(
                div()
                    .w_full()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_1p5()
                    .children(pending_vault.iter().enumerate().map(|(idx, entry)| {
                        let is_encrypted = entry.kind == aio_workbench::VaultEntryKind::Secret;
                        let (bg_color, border_color, hover_border, icon_name, icon_color, tip_text) =
                            if is_encrypted {
                                (
                                    ACCENT_AMBER_BG,
                                    crate::theme::ACCENT_AMBER_BORDER,
                                    ACCENT_AMBER,
                                    IconName::Lock,
                                    ACCENT_AMBER,
                                    "发送时自动将完整凭证提供给 AI，聊天记录中脱敏显示",
                                )
                            } else {
                                (
                                    ACCENT_BLUE_BG,
                                    crate::theme::ACCENT_BLUE_BORDER,
                                    ACCENT_BLUE,
                                    IconName::Terminal,
                                    ACCENT_BLUE,
                                    "发送时自动将常用片段内容提供给 AI",
                                )
                            };
                        render_pending_ref_chip(
                            PendingRefChipSpec {
                                id_prefix: format!("{prefix}-pending-vault-ref"),
                                idx,
                                icon_name,
                                icon_color,
                                bg_color,
                                border_color,
                                hover_border_color: hover_border,
                                max_width: 220.0,
                                label: aio_workbench::format_vault_ref_badge(entry),
                                tooltip: tip_text.to_owned(),
                            },
                            move |this, _, _, cx| this.remove_pending_vault_ref_for(slot, idx, cx),
                            cx,
                        )
                    }))
                    .when(show_clear_all, |row| {
                        row.child(render_clear_all_link(
                            format!("{prefix}-clear-all-pending-vault-refs"),
                            move |this, _, _, cx| this.clear_pending_vault_refs_for(slot, cx),
                            cx,
                        ))
                    })
                    .into_any_element(),
            );
        }

        if !pending_code.is_empty() {
            let show_clear_all = pending_code.len() > 1;
            rows.push(
                div()
                    .w_full()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_1p5()
                    .children(pending_code.iter().enumerate().map(|(idx, snippet)| {
                        render_pending_ref_chip(
                            PendingRefChipSpec {
                                id_prefix: format!("{prefix}-pending-code-ref"),
                                idx,
                                icon_name: IconName::FileCode,
                                icon_color: ACCENT_BLUE,
                                bg_color: ACCENT_BLUE_BG,
                                border_color: BORDER_STRONG,
                                hover_border_color: ACCENT_BLUE,
                                max_width: 200.0,
                                label: snippet.chip_label(),
                                tooltip: snippet.tooltip_preview(),
                            },
                            move |this, _, _, cx| this.remove_pending_code_ref(idx, cx),
                            cx,
                        )
                    }))
                    .when(show_clear_all, |row| {
                        row.child(render_clear_all_link(
                            format!("{prefix}-clear-all-pending-code-refs"),
                            |this, _, _, cx| this.clear_pending_code_refs(cx),
                            cx,
                        ))
                    })
                    .into_any_element(),
            );
        }

        if !pending_imgs.is_empty() {
            rows.push(
                div()
                    .w_full()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .children(pending_imgs.iter().enumerate().map(|(idx, path)| {
                        let click_p = path.clone();
                        let host_path = self.resolve_attachment_host_path_for(slot, path);
                        let fname = host_path
                            .file_name()
                            .and_then(|n| n.to_str())
                            .unwrap_or("image")
                            .to_string();
                        div()
                            .id(SharedString::from(format!("{prefix}-pending-img-{idx}")))
                            .h(px(40.0))
                            .pl_1()
                            .pr_2()
                            .rounded_lg()
                            .bg(c(BG_CARD))
                            .border_1()
                            .border_color(c(BORDER_SUBTLE))
                            .cursor_pointer()
                            .hover(|s| s.border_color(c(ACCENT_BLUE)))
                            .tooltip(tip("点击预览图片"))
                            .flex()
                            .items_center()
                            .gap_2()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.open_image_preview(click_p.clone(), cx);
                            }))
                            .child(img(host_path).w(px(30.0)).h(px(30.0)).rounded_md())
                            .child(
                                div()
                                    .max_w(px(140.0))
                                    .truncate()
                                    .text_size(crate::theme::text_caption())
                                    .text_color(c(TEXT_SECONDARY))
                                    .child(fname),
                            )
                            .child(
                                div()
                                    .id(SharedString::from(format!("{prefix}-rm-pending-img-{idx}")))
                                    .w(px(18.0))
                                    .h(px(18.0))
                                    .rounded_sm()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(c(BG_HOVER)))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation()
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.remove_pending_image_for(slot, idx, cx);
                                    }))
                                    .child(icon(IconName::X, 11.0).text_color(c(TEXT_MUTED))),
                            )
                    }))
                    .into_any_element(),
            );
        }

        rows
    }
}
