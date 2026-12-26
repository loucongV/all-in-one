use std::path::PathBuf;

use aio_workbench::SessionViewSnapshot;
use gpui::{
    AnyElement, AppContext as _, Context, InteractiveElement, IntoElement, MouseButton, ObjectFit,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, StyledImage as _, div, img,
    prelude::FluentBuilder as _, px,
};

use super::super::mentions::PendingContextRef;
use super::super::single_line_preview;
use super::super::timeline::TimelineSlot;
use crate::app_view::AioApp;
use crate::theme::{
    ACCENT_AMBER, ACCENT_AMBER_BG, ACCENT_AMBER_BORDER, ACCENT_BLUE, ACCENT_BLUE_BG, ACCENT_GREEN,
    ACCENT_GREEN_BG, ACCENT_RED, ACCENT_RED_BG, BG_CARD, BG_FLOAT, BG_HOVER, BG_INPUT, BG_PANEL,
    BORDER_FLOAT, BORDER_STRONG, BORDER_SUBTLE, IconName, RADIUS_LG, RADIUS_MD, RADIUS_SM,
    TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, c, icon, text_micro, tip,
};
use crate::ui::{control_inset_shadow, count_pill, popover_shadow, surface_card};

fn truncate_preview_text(raw: &str, max_chars: usize) -> String {
    let trimmed = raw.trim();
    if trimmed.chars().count() <= max_chars {
        return trimmed.to_owned();
    }
    let mut out: String = trimmed.chars().take(max_chars).collect();
    out.push('…');
    out
}

/// Rich floating preview card shown when hovering a queued prompt row so the user can inspect
/// the full multiline prompt text, referenced vault secrets, and attached image thumbnails
/// without recalling the prompt back into the composer.
struct QueuedPromptPreviewTooltip {
    text: String,
    vault_refs: Vec<String>,
    image_host_paths: Vec<PathBuf>,
}

impl gpui::Render for QueuedPromptPreviewTooltip {
    fn render(&mut self, _window: &mut gpui::Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let total_images = self.image_host_paths.len();
        let display_text = truncate_preview_text(&self.text, 600);

        div()
            .w(px(380.0))
            .max_w(px(420.0))
            .p_3()
            .rounded(px(RADIUS_LG))
            .bg(c(BG_FLOAT))
            .border_1()
            .border_color(c(BORDER_FLOAT))
            .shadow(popover_shadow())
            .flex()
            .flex_col()
            .gap_2()
            .when(!self.vault_refs.is_empty(), |col| {
                col.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_1()
                        .children(self.vault_refs.iter().map(|vref| {
                            div()
                                .h(px(20.0))
                                .px_2()
                                .rounded_full()
                                .bg(c(ACCENT_AMBER_BG))
                                .border_1()
                                .border_color(c(ACCENT_AMBER_BORDER))
                                .flex()
                                .items_center()
                                .gap_1()
                                .text_size(text_micro())
                                .text_color(c(ACCENT_AMBER))
                                .child(icon(IconName::Lock, 10.5))
                                .child(vref.clone())
                        })),
                )
            })
            .when(!display_text.is_empty(), |col| {
                col.child(
                    div()
                        .w_full()
                        .text_size(crate::theme::text_caption())
                        .line_height(crate::theme::lh_caption())
                        .text_color(c(TEXT_PRIMARY))
                        .whitespace_normal()
                        .child(display_text),
                )
            })
            .when(total_images > 0, |col| {
                col.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_1p5()
                        .children(self.image_host_paths.iter().take(4).map(|path| {
                            div()
                                .h(px(64.0))
                                .rounded(px(RADIUS_SM))
                                .bg(c(BG_PANEL))
                                .border_1()
                                .border_color(c(BORDER_SUBTLE))
                                .p_0p5()
                                .overflow_hidden()
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(
                                    img(path.clone())
                                        .h_full()
                                        .max_w(px(120.0))
                                        .object_fit(ObjectFit::Contain)
                                        .rounded(px(RADIUS_SM - 1.0)),
                                )
                        }))
                        .when(total_images > 4, |row| {
                            row.child(
                                div()
                                    .h(px(24.0))
                                    .px_2()
                                    .rounded(px(RADIUS_SM))
                                    .bg(c(BG_INPUT))
                                    .border_1()
                                    .border_color(c(BORDER_SUBTLE))
                                    .flex()
                                    .items_center()
                                    .text_size(text_micro())
                                    .text_color(c(TEXT_MUTED))
                                    .child(format!("+{}", total_images - 4)),
                            )
                        }),
                )
            })
            .child(
                div()
                    .pt_1p5()
                    .border_t_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .text_size(text_micro())
                    .text_color(c(TEXT_MUTED))
                    .child("点击撤回至输入框编辑")
                    .when(total_images > 0, |row| row.child("点击图片标签可放大查看")),
            )
    }
}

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
        .h(px(24.0))
        .pl_2()
        .pr_1()
        .rounded(px(crate::theme::RADIUS_SM))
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
        .child(icon(spec.icon_name, 11.5).text_color(c(spec.icon_color)))
        .child(
            div()
                .max_w(px(spec.max_width))
                .truncate()
                .font_family("JetBrains Mono")
                .text_size(crate::theme::text_caption())
                .text_color(c(TEXT_SECONDARY))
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
                .rounded_full()
                .cursor_pointer()
                .hover(|s| s.bg(c(BG_HOVER)).text_color(c(TEXT_PRIMARY)))
                .flex()
                .items_center()
                .justify_center()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(on_remove))
                .child(icon(IconName::X, 10.5).text_color(c(TEXT_MUTED))),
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
        surface_card()
            .min_w_0()
            .max_w(gpui::rems(crate::theme::PROSE_MAX_WIDTH_REMS))
            .p_2p5()
            .gap_2()
            .child(
                div()
                    .px_0p5()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .size(px(6.0))
                                    .rounded_full()
                                    .bg(c(ACCENT_BLUE)),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(text_micro())
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(c(TEXT_SECONDARY))
                                    .child("待发送队列"),
                            )
                            .child(count_pill(queued_count, false))
                            .when(is_running, |row| {
                                row.child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(text_micro())
                                        .text_color(c(TEXT_MUTED))
                                        .child("当前轮次完成后自动发送"),
                                )
                            }),
                    )
                    .when(is_running && supports_live_steer, |hdr| {
                        let steer_sid = queued_sid.clone();
                        hdr.child(
                            div()
                                .id(SharedString::from(format!("{prefix}-queued-steer-now")))
                                .flex_shrink_0()
                                .h(px(24.0))
                                .px_2p5()
                                .rounded(px(RADIUS_MD))
                                .cursor_pointer()
                                .bg(c(BG_INPUT))
                                .border_1()
                                .border_color(c(BORDER_SUBTLE))
                                .shadow(control_inset_shadow())
                                .hover(|s| {
                                    s.bg(c(BG_HOVER))
                                        .border_color(c(BORDER_STRONG))
                                        .text_color(c(TEXT_PRIMARY))
                                })
                                .flex()
                                .items_center()
                                .gap_1()
                                .text_size(text_micro())
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(c(TEXT_PRIMARY))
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
                                .child(icon(IconName::Zap, 11.5).text_color(c(ACCENT_BLUE)))
                                .child("立即插话"),
                        )
                    })
                    .when(!is_running, |hdr| {
                        let flush_sid = queued_sid.clone();
                        hdr.child(
                            div()
                                .id(SharedString::from(format!("{prefix}-queued-flush-now")))
                                .flex_shrink_0()
                                .h(px(24.0))
                                .px_2p5()
                                .rounded(px(RADIUS_MD))
                                .cursor_pointer()
                                .bg(c(BG_INPUT))
                                .border_1()
                                .border_color(c(BORDER_SUBTLE))
                                .shadow(control_inset_shadow())
                                .hover(|s| {
                                    s.bg(c(BG_HOVER))
                                        .border_color(c(BORDER_STRONG))
                                        .text_color(c(TEXT_PRIMARY))
                                })
                                .flex()
                                .items_center()
                                .gap_1()
                                .text_size(text_micro())
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(c(TEXT_PRIMARY))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.service.flush_next_queued_prompt(&flush_sid);
                                    cx.notify();
                                }))
                                .child(icon(IconName::Send, 11.5).text_color(c(ACCENT_BLUE)))
                                .child("立即发送"),
                        )
                    }),
            )
            .child(
                div()
                    .id(SharedString::from(format!("{prefix}-queued-prompts-scroll")))
                    .w_full()
                    .max_h(px(156.0))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .children(snap.queued_prompts.iter().enumerate().map(|(qi, item)| {
                        let edit_sid = queued_sid.clone();
                        let edit_id = item.id.clone();
                        let edit_btn_sid = queued_sid.clone();
                        let edit_btn_id = item.id.clone();
                        let rm_sid = queued_sid.clone();
                        let rm_id = item.id.clone();
                        let preview = single_line_preview(&item.text, 120);
                        let img_count = item.image_paths.len();
                        let first_img_path = item.image_paths.first().cloned();
                        let tip_text: String = if item.text.chars().count() > 600 {
                            let truncated: String = item.text.chars().take(600).collect();
                            format!("{truncated}…")
                        } else {
                            item.text.clone()
                        };
                        let tip_vault_refs = item.vault_refs.clone();
                        let slot_env = self.env_for(slot);
                        let tip_images: Vec<PathBuf> = item
                            .image_paths
                            .iter()
                            .take(4)
                            .map(|p| slot_env.to_host_path(p))
                            .collect();
                        div()
                            .id(SharedString::from(format!("{prefix}-queued-prompt-row-{qi}")))
                            .w_full()
                            .min_w_0()
                            .min_h(px(30.0))
                            .pl_2p5()
                            .pr_1p5()
                            .py_1()
                            .rounded(px(RADIUS_MD))
                            .bg(c(BG_INPUT))
                            .border_1()
                            .border_color(c(BORDER_SUBTLE))
                            .shadow(control_inset_shadow())
                            .hover(|s| s.bg(c(BG_HOVER)).border_color(c(BORDER_STRONG)))
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .tooltip(move |_window, cx| {
                                let text = tip_text.clone();
                                let vault_refs = tip_vault_refs.clone();
                                let image_host_paths = tip_images.clone();
                                cx.new(|_| QueuedPromptPreviewTooltip {
                                    text,
                                    vault_refs,
                                    image_host_paths,
                                })
                                .into()
                            })
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.recall_queued_prompt_for_edit(
                                    slot,
                                    &edit_sid,
                                    &edit_id,
                                    window,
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
                                    .when(queued_count > 1, |row| {
                                        row.child(
                                            div()
                                                .flex_shrink_0()
                                                .text_size(text_micro())
                                                .font_weight(gpui::FontWeight::MEDIUM)
                                                .text_color(c(TEXT_MUTED))
                                                .child(format!("#{}", qi + 1)),
                                        )
                                    })
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(crate::theme::text_caption())
                                            .text_color(c(TEXT_PRIMARY))
                                            .child(if preview.is_empty() && img_count > 0 {
                                                "图片消息".to_owned()
                                            } else {
                                                preview
                                            }),
                                    )
                                    .when_some(first_img_path, |row, img_path| {
                                        row.child(
                                            div()
                                                .id(SharedString::from(format!(
                                                    "{prefix}-queued-img-badge-{qi}"
                                                )))
                                                .flex_shrink_0()
                                                .h(px(18.0))
                                                .px_1p5()
                                                .rounded_full()
                                                .bg(c(BG_CARD))
                                                .border_1()
                                                .border_color(c(BORDER_SUBTLE))
                                                .cursor_pointer()
                                                .hover(|s| {
                                                    s.border_color(c(ACCENT_BLUE))
                                                        .text_color(c(TEXT_PRIMARY))
                                                })
                                                .flex()
                                                .items_center()
                                                .gap_1()
                                                .text_size(text_micro())
                                                .text_color(c(TEXT_MUTED))
                                                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                    cx.stop_propagation()
                                                })
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.open_image_preview_for(slot, img_path.clone(), cx);
                                                }))
                                                .child(icon(IconName::Image, 10.5))
                                                .child(format!("{img_count} 张图片")),
                                        )
                                    }),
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
                                            .rounded(px(RADIUS_SM))
                                            .cursor_pointer()
                                            .text_color(c(TEXT_MUTED))
                                            .hover(|s| s.bg(c(BG_PANEL)).text_color(c(TEXT_PRIMARY)))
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
                                            .child(icon(IconName::Pencil, 12.0)),
                                    )
                                    .child(
                                        div()
                                            .id(SharedString::from(format!(
                                                "{prefix}-rm-queued-prompt-{qi}"
                                            )))
                                            .w(px(22.0))
                                            .h(px(22.0))
                                            .rounded(px(RADIUS_SM))
                                            .cursor_pointer()
                                            .text_color(c(TEXT_MUTED))
                                            .hover(|s| {
                                                s.bg(c(ACCENT_RED_BG)).text_color(c(ACCENT_RED))
                                            })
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
                                            .child(icon(IconName::X, 12.0)),
                                    ),
                            )
                    })),
            )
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
                        let (icon_name, bg_color, border_color, hover_border, icon_color) =
                            match ctx_ref {
                                PendingContextRef::Session(_) => (
                                    IconName::MessagesSquare,
                                    crate::theme::ACCENT_PURPLE_BG,
                                    crate::theme::ACCENT_PURPLE_BORDER,
                                    crate::theme::ACCENT_PURPLE,
                                    crate::theme::ACCENT_PURPLE,
                                ),
                                PendingContextRef::Host(_) => (
                                    IconName::Server,
                                    ACCENT_GREEN_BG,
                                    crate::theme::ACCENT_GREEN_BORDER,
                                    ACCENT_GREEN,
                                    ACCENT_GREEN,
                                ),
                                PendingContextRef::Database(_) => (
                                    IconName::Database,
                                    ACCENT_BLUE_BG,
                                    crate::theme::ACCENT_BLUE_BORDER,
                                    ACCENT_BLUE,
                                    ACCENT_BLUE,
                                ),
                                PendingContextRef::Terminal(_) => (
                                    IconName::Terminal,
                                    ACCENT_BLUE_BG,
                                    crate::theme::ACCENT_BLUE_BORDER,
                                    ACCENT_BLUE,
                                    ACCENT_BLUE,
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
                                tooltip: ctx_ref.tooltip_text(),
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
            let slot_env = self.env_for(slot);
            rows.push(
                div()
                    .w_full()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .children(pending_imgs.iter().enumerate().map(|(idx, path)| {
                        let click_p = path.clone();
                        let host_path = slot_env.to_host_path(path);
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
                                this.open_image_preview_for(slot, click_p.clone(), cx);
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
