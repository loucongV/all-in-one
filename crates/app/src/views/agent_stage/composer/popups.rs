use aio_agent::{AgentCommand, SlashCommandInfo};
use gpui::{
    Context, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder as _, px,
};

use super::super::mentions::AtMentionSuggestion;
use super::super::popover_shadow;
use super::super::timeline::TimelineSlot;
use crate::app_view::{AioApp, is_ui_meta_command};
use crate::theme::{
    ACCENT_AMBER, ACCENT_BLUE, ACCENT_GREEN, BG_ACTIVE, BG_CARD, BG_PANEL, BORDER_STRONG,
    BORDER_SUBTLE, IconName, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, c, icon,
};

impl AioApp {
    pub(super) fn render_slash_suggestions_popup(
        &self,
        slot: TimelineSlot,
        slash_suggestions: Vec<SlashCommandInfo>,
        slash_active_idx: usize,
        provider_commands: &'static [AgentCommand],
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let prefix = slot.id_prefix();
                            div()
                                .w_full()
                                .min_w_0()
                                .max_w(gpui::rems(crate::theme::PROSE_MAX_WIDTH_REMS))
                                .max_h(px(268.0))
                                .id(SharedString::from(format!("{prefix}-composer-slash-popup")))
                                .track_scroll(self.slash_selection_for(slot).scroll_handle())
                                .overflow_y_scroll()
                                .rounded_xl()
                                .bg(c(BG_PANEL))
                                .border_1()
                                .border_color(c(BORDER_STRONG))
                                .shadow(popover_shadow())
                                .p_1p5()
                                .flex()
                                .flex_col()
                                .gap_0p5()
                                .children(slash_suggestions.into_iter().enumerate().map(
                                    |(i, cmd)| {
                                        let is_selected = i == slash_active_idx;
                                        let cmd_name = cmd.name.clone();
                                        let cmd_name_click = cmd.name.clone();
                                        let is_meta = is_ui_meta_command(&cmd_name);
                                        let symbol = crate::views::commands::command_icon(
                                            &cmd_name, provider_commands,
                                        );
                                        let desc = cmd.description.clone();
                                        div()
                                            .id(SharedString::from(format!(
                                                "{prefix}-slash-cmd-{cmd_name}"
                                            )))
                                            .h(px(34.0))
                                            .flex_shrink_0()
                                            .px_3()
                                            .rounded_lg()
                                            .cursor_pointer()
                                            .bg(if is_selected {
                                                c(BG_ACTIVE)
                                            } else {
                                                c(BG_PANEL)
                                            })
                                            .hover(|s| s.bg(c(BG_CARD)))
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .gap_3()
                                            .on_hover(cx.listener(move |this, hovered, _, cx| {
                                                if *hovered
                                                    && this.slash_selection_for(slot).index() != i
                                                {
                                                    this.slash_selection_for_mut(slot)
                                                        .set_without_scroll(i);
                                                    cx.notify();
                                                }
                                            }))
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.apply_slash_command_for(
                                                    slot,
                                                    &cmd_name_click,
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
                                                    .gap_2p5()
                                                    .child(
                                                        icon(symbol, 14.0).text_color(
                                                            if is_selected {
                                                                c(TEXT_PRIMARY)
                                                            } else {
                                                                c(TEXT_MUTED)
                                                            },
                                                        ),
                                                    )
                                                    .child(
                                                        div()
                                                            .flex_shrink_0()
                                                            .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                                                            .font_weight(gpui::FontWeight::MEDIUM)
                                                            .text_color(c(TEXT_PRIMARY))
                                                            .child(crate::app_view::command_text(&cmd_name)),
                                                    )
                                                    .child(
                                                        div()
                                                            .flex_1()
                                                            .min_w_0()
                                                            .truncate()
                                                            .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                                                            .text_color(if is_selected {
                                                                c(TEXT_SECONDARY)
                                                            } else {
                                                                c(TEXT_MUTED)
                                                            })
                                                            .child(desc),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .flex_shrink_0()
                                                    .flex()
                                                    .items_center()
                                                    .gap_1p5()
                                                    .when(is_meta, |d| {
                                                        d.child(
                                                            div()
                                                                .px_1p5()
                                                                .py_0p5()
                                                                .rounded_sm()
                                                                .bg(c(BG_CARD))
                                                                .text_size(crate::theme::text_caption())
                                                                .text_color(c(TEXT_MUTED))
                                                                .child("面板"),
                                                        )
                                                    })
                                                    .child(if is_selected {
                                                        div()
                                                            .px_1p5()
                                                            .py_0p5()
                                                            .rounded_sm()
                                                            .bg(c(BG_PANEL))
                                                            .border_1()
                                                            .border_color(c(BORDER_SUBTLE))
                                                            .text_size(crate::theme::text_micro())
                                                            .text_color(c(TEXT_SECONDARY))
                                                            .child("Enter")
                                                            .into_any_element()
                                                    } else {
                                                        icon(IconName::ChevronRight, 12.0)
                                                            .text_color(c(TEXT_MUTED))
                                                            .into_any_element()
                                                    }),
                                            )
                                    },
                                ))
    }

    pub(super) fn render_at_mentions_popup(
        &self,
        slot: TimelineSlot,
        at_suggestions: Vec<AtMentionSuggestion>,
        at_active_idx: usize,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let prefix = slot.id_prefix();
        let slot_project_id = self.project_id_for(slot);
                            div()
                                .w_full()
                                .min_w_0()
                                .max_w(gpui::rems(crate::theme::PROSE_MAX_WIDTH_REMS))
                                .max_h(px(300.0))
                                .id(SharedString::from(format!("{prefix}-composer-at-popup")))
                                .track_scroll(self.slash_selection_for(slot).scroll_handle())
                                .overflow_y_scroll()
                                .rounded_xl()
                                .bg(c(BG_PANEL))
                                .border_1()
                                .border_color(c(BORDER_STRONG))
                                .shadow(popover_shadow())
                                .p_2()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .children(at_suggestions.into_iter().enumerate().map(|(i, item)| {
                                    let is_selected = i == at_active_idx;
                                    let item_click = item.clone();
                                    let (row_icon, icon_col, primary_label, secondary_label, badge_text) =
                                        match &item {
                                            AtMentionSuggestion::Session(sess) => {
                                                let cross_project = slot_project_id
                                                    .as_deref()
                                                    != Some(sess.project_id.as_str());
                                                let mut meta = vec![format!("{} 轮", sess.turn_count)];
                                                if let Some(branch) = &sess.worktree_branch {
                                                    meta.push(branch.clone());
                                                }
                                                let badge = if cross_project
                                                    && !sess.project_name.is_empty()
                                                {
                                                    format!("会话·{}", sess.project_name)
                                                } else {
                                                    "会话".to_owned()
                                                };
                                                (
                                                    IconName::MessagesSquare,
                                                    crate::theme::ACCENT_PURPLE,
                                                    sess.title.clone(),
                                                    Some(meta.join(" · ")),
                                                    Some(badge),
                                                )
                                            }
                                            AtMentionSuggestion::Host(h) => (
                                                IconName::Server,
                                                ACCENT_GREEN,
                                                h.name.clone(),
                                                Some(h.endpoint()),
                                                Some("主机".to_owned()),
                                            ),
                                            AtMentionSuggestion::Database(db) => (
                                                IconName::Database,
                                                ACCENT_BLUE,
                                                db.name.clone(),
                                                (!db.endpoint.is_empty())
                                                    .then(|| db.endpoint.clone()),
                                                Some(db.engine_label.clone()),
                                            ),
                                            AtMentionSuggestion::Secret(entry) => {
                                                let is_encrypted = entry.kind
                                                    == aio_workbench::VaultEntryKind::Secret;
                                                if is_encrypted {
                                                    let sub = [
                                                        entry.username.trim(),
                                                        entry.target.trim(),
                                                    ]
                                                    .into_iter()
                                                    .filter(|s| !s.is_empty())
                                                    .collect::<Vec<_>>()
                                                    .join(" · ");
                                                    let badge = entry
                                                        .env
                                                        .map(|e| format!("凭据·{}", e.label_zh()))
                                                        .unwrap_or_else(|| "凭据".to_owned());
                                                    (
                                                        IconName::Lock,
                                                        ACCENT_AMBER,
                                                        entry.title.clone(),
                                                        if sub.is_empty() {
                                                            Some("系统加密保管".to_owned())
                                                        } else {
                                                            Some(sub)
                                                        },
                                                        Some(badge),
                                                    )
                                                } else {
                                                    let preview = entry
                                                        .content
                                                        .lines()
                                                        .map(str::trim)
                                                        .find(|l| !l.is_empty())
                                                        .map(str::to_owned);
                                                    let badge = entry
                                                        .env
                                                        .map(|e| format!("片段·{}", e.label_zh()))
                                                        .unwrap_or_else(|| "片段".to_owned());
                                                    (
                                                        IconName::Terminal,
                                                        ACCENT_BLUE,
                                                        entry.title.clone(),
                                                        preview.or_else(|| Some("常用片段".to_owned())),
                                                        Some(badge),
                                                    )
                                                }
                                            }
                                            AtMentionSuggestion::File(rel) => {
                                                let (dir_part, file_part) = match rel.rsplit_once('/') {
                                                    Some((dir, f)) => {
                                                        (Some(dir.to_string()), f.to_string())
                                                    }
                                                    None => (None, rel.clone()),
                                                };
                                                (
                                                    IconName::FileText,
                                                    if is_selected {
                                                        TEXT_PRIMARY
                                                    } else {
                                                        TEXT_MUTED
                                                    },
                                                    file_part,
                                                    dir_part,
                                                    None,
                                                )
                                            }
                                        };
                                    div()
                                        .id(SharedString::from(format!("{prefix}-at-mention-{i}")))
                                        .h(px(36.0))
                                        .flex_shrink_0()
                                        .px_3()
                                        .rounded_lg()
                                        .cursor_pointer()
                                        .bg(if is_selected {
                                            c(BG_ACTIVE)
                                        } else {
                                            c(BG_PANEL)
                                        })
                                        .hover(|s| s.bg(c(BG_CARD)))
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap_3()
                                        .on_hover(cx.listener(move |this, hovered, _, cx| {
                                            if *hovered
                                                && this.slash_selection_for(slot).index() != i
                                            {
                                                this.slash_selection_for_mut(slot)
                                                    .set_without_scroll(i);
                                                cx.notify();
                                            }
                                        }))
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.apply_at_mention_for(slot, &item_click, window, cx);
                                        }))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .flex()
                                                .items_center()
                                                .gap_2p5()
                                                .child(
                                                    icon(row_icon, 13.5).text_color(c(icon_col)),
                                                )
                                                .child(
                                                    div()
                                                        .flex_shrink_0()
                                                        .max_w(px(220.0))
                                                        .truncate()
                                                        .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                                                        .font_weight(gpui::FontWeight::MEDIUM)
                                                        .text_color(c(TEXT_PRIMARY))
                                                        .child(primary_label),
                                                )
                                                .when_some(secondary_label, |d, sub| {
                                                    d.child(
                                                        div()
                                                            .flex_1()
                                                            .min_w_0()
                                                            .truncate()
                                                            .text_size(crate::theme::text_caption())
                                                            .text_color(c(TEXT_MUTED))
                                                            .child(sub),
                                                    )
                                                }),
                                        )
                                        .child(
                                            div()
                                                .flex_shrink_0()
                                                .flex()
                                                .items_center()
                                                .gap_1p5()
                                                .when_some(badge_text, |d, badge| {
                                                    d.child(
                                                        div()
                                                            .px_1p5()
                                                            .py_0p5()
                                                            .rounded_sm()
                                                            .bg(c(BG_CARD))
                                                            .border_1()
                                                            .border_color(c(BORDER_SUBTLE))
                                                            .text_size(crate::theme::text_micro())
                                                            .text_color(c(TEXT_SECONDARY))
                                                            .child(badge),
                                                    )
                                                })
                                                .when(is_selected, |d| {
                                                    d.child(
                                                        div()
                                                            .px_1p5()
                                                            .py_0p5()
                                                            .rounded_sm()
                                                            .bg(c(BG_PANEL))
                                                            .border_1()
                                                            .border_color(c(BORDER_SUBTLE))
                                                            .text_size(crate::theme::text_micro())
                                                            .text_color(c(TEXT_SECONDARY))
                                                            .child("Enter"),
                                                    )
                                                }),
                                        )
                                }))
    }
}
