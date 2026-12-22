use aio_agent::{AgentKind, ConfigKey, SelectOption};
use aio_workbench::{SessionViewSnapshot, WikiAiTaskKind};
use gpui::{
    Anchor, BoxShadow, Context, InteractiveElement, IntoElement, MouseButton, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, div, hsla, img, point,
    prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::Textarea;
use gpui_component::popover::Popover;
use gpui_component::{Disableable as _, Sizable as _};

use super::{AtMentionSuggestion, PendingContextRef, popover_shadow, single_line_preview};
use crate::app_view::{AioApp, DomainTab, is_ui_meta_command};
use crate::theme::{
    ACCENT_AMBER, ACCENT_BLUE, ACCENT_BLUE_BG, ACCENT_GREEN, ACCENT_GREEN_BG, BG_ACTIVE, BG_CARD,
    BG_HOVER, BG_PANEL, BORDER_STRONG, BORDER_SUBTLE, IconName, TEXT_MUTED, TEXT_PRIMARY,
    TEXT_SECONDARY, c, icon, tip,
};

impl AioApp {
    pub(super) fn render_composer_area(
        &self,
        snap: &SessionViewSnapshot,
        is_running: bool,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let provider = self.service.provider(snap.record.agent_kind);
        let supports_live_steer = provider.supports_live_steer();
        let defaults = provider.options();
        let full_access_mode = provider.full_access_mode();
        let mode_options =
            localized_options(&snap.config.available_modes, defaults.available_modes);
        let thought_options = localized_options(
            &snap.config.available_thought_levels,
            defaults.available_thought_levels,
        );
        let model_options = snap.config.available_models.clone();
        let mode_raw = snap
            .config
            .mode
            .clone()
            .or_else(|| snap.record.mode_id.clone())
            .unwrap_or_default();
        let mode_label = option_label(&mode_options, &mode_raw, "原生策略");

        let model_raw = snap
            .config
            .model
            .clone()
            .or_else(|| snap.record.model_id.clone());
        let model_label = model_raw
            .as_deref()
            .and_then(|val| {
                snap.config
                    .available_models
                    .iter()
                    .find(|o| o.value == val)
                    .map(|o| o.name.clone())
            })
            .or_else(|| model_raw.clone())
            .unwrap_or_else(|| "默认模型".to_string());

        let thought_raw = snap
            .config
            .thought_level
            .clone()
            .or_else(|| snap.record.thought_level.clone())
            .unwrap_or_default();
        let thought_label = option_label(&thought_options, &thought_raw, "原生强度");

        let draft = self.composer.read(cx).value().to_string();
        let is_wiki_domain = self.domain == DomainTab::Vault;
        let wiki_mode = if is_wiki_domain {
            self.wiki_composer_mode
        } else {
            None
        };
        let wiki_raw_count = if is_wiki_domain {
            self.vault.read(cx).raw_doc_count()
        } else {
            0
        };
        let has_draft = !draft.trim().is_empty()
            || !self.pending_images.is_empty()
            || !self.pending_code_refs.is_empty()
            || !self.pending_vault_refs.is_empty()
            || !self.pending_context_refs.is_empty()
            || wiki_mode.is_some();

        let slash_suggestions = self.current_slash_suggestions(cx);
        let slash_active_idx = self.slash_selection.clamped(slash_suggestions.len());
        let at_suggestions = if slash_suggestions.is_empty() {
            self.current_at_mentions(cx)
        } else {
            Vec::new()
        };
        let at_active_idx = self.slash_selection.clamped(at_suggestions.len());

        let weak_plus = cx.entity().downgrade();
        let weak_agent = cx.entity().downgrade();
        let weak_mode = cx.entity().downgrade();
        let weak_model = cx.entity().downgrade();
        let weak_thought = cx.entity().downgrade();
        let cur_agent = snap.record.agent_kind;
        let has_history_for_summary = !snap.timeline.is_empty();
        let agent_settings = self.service.agent_settings();
        let agent_choices: Vec<(AgentKind, bool)> = AgentKind::ALL
            .into_iter()
            .map(|k| {
                let enabled = agent_settings.agents.get(&k).is_some_and(|cfg| cfg.enabled);
                (k, enabled)
            })
            .collect();
        let other_enabled_agent = agent_choices
            .iter()
            .find(|(k, en)| *en && *k != cur_agent)
            .map(|(k, _)| *k);
        let cur_mode_val = mode_raw.clone();
        let cur_model_val = model_raw.clone().unwrap_or_default();
        let cur_thought_val = thought_raw.clone();

                // Floating Codex-style rounded composer card + slash command popup above it
                div()
                    .w_full()
                    .when(compact, |d| d.px_3().pt_1p5().pb_3())
                    .when(!compact, |d| d.px_5().pt_2().pb_4())
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_2()
                    .when(!slash_suggestions.is_empty(), |d| {
                        d.child(
                            div()
                                .w_full()
                                .min_w_0()
                                .max_w(gpui::rems(56.0))
                                .max_h(px(268.0))
                                .id("composer-slash-popup")
                                .track_scroll(self.slash_selection.scroll_handle())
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
                                            &cmd_name, provider.commands(),
                                        );
                                        let desc = cmd.description.clone();
                                        div()
                                            .id(SharedString::from(format!(
                                                "slash-cmd-{cmd_name}"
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
                                                if *hovered && this.slash_selection.index() != i {
                                                    this.slash_selection.set_without_scroll(i);
                                                    cx.notify();
                                                }
                                            }))
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.apply_slash_command(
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
                                                            .text_xs()
                                                            .font_weight(gpui::FontWeight::MEDIUM)
                                                            .text_color(c(TEXT_PRIMARY))
                                                            .child(crate::app_view::command_text(&cmd_name)),
                                                    )
                                                    .child(
                                                        div()
                                                            .flex_1()
                                                            .min_w_0()
                                                            .truncate()
                                                            .text_xs()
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
                                                                .text_size(crate::theme::fs(10.0))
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
                                                            .text_size(crate::theme::fs(10.0))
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
                                )),
                        )
                    })
                    .when(!at_suggestions.is_empty(), |d| {
                        d.child(
                            div()
                                .w_full()
                                .min_w_0()
                                .max_w(gpui::rems(56.0))
                                .max_h(px(300.0))
                                .id("composer-at-popup")
                                .track_scroll(self.slash_selection.scroll_handle())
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
                                                        Some("本机加密凭据".to_owned())
                                                    } else {
                                                        Some(sub)
                                                    },
                                                    Some(badge),
                                                )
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
                                        .id(SharedString::from(format!("at-mention-{i}")))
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
                                            if *hovered && this.slash_selection.index() != i {
                                                this.slash_selection.set_without_scroll(i);
                                                cx.notify();
                                            }
                                        }))
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.apply_at_mention(&item_click, window, cx);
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
                                                        .text_xs()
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
                                                            .text_size(crate::theme::fs(11.0))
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
                                                            .text_size(crate::theme::fs(10.0))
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
                                                            .text_size(crate::theme::fs(10.0))
                                                            .text_color(c(TEXT_SECONDARY))
                                                            .child("Enter"),
                                                    )
                                                }),
                                        )
                                })),
                        )
                    })
                    .when(!snap.queued_prompts.is_empty(), |d| {
                        let queued_sid = snap.record.id.clone();
                        let queued_count = snap.queued_prompts.len();
                        let queued_items = snap.queued_prompts.clone();
                        d.child(
                            div()
                                .w_full()
                                .min_w_0()
                                .max_w(gpui::rems(56.0))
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
                                                .text_size(crate::theme::fs(11.0))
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
                                                    .id("queued-steer-now")
                                                    .px_2()
                                                    .py_0p5()
                                                    .rounded_sm()
                                                    .cursor_pointer()
                                                    .bg(c(crate::theme::ACCENT_BLUE_BG))
                                                    .text_size(crate::theme::fs(11.0))
                                                    .text_color(c(ACCENT_BLUE))
                                                    .tooltip(tip("立即插话到当前执行轮次 (Alt+M)"))
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        if let Some(outcome) = this
                                                            .service
                                                            .steer_next_queued_prompt(&steer_sid)
                                                        {
                                                            if outcome
                                                                == aio_workbench::PromptDispatchOutcome::Steered
                                                            {
                                                                this.show_toast(
                                                                    "已立即插话到当前执行轮次",
                                                                    cx,
                                                                );
                                                            }
                                                            this.scroll_timeline_to_bottom(cx);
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
                                                    .id("queued-flush-now")
                                                    .px_2()
                                                    .py_0p5()
                                                    .rounded_sm()
                                                    .cursor_pointer()
                                                    .bg(c(crate::theme::ACCENT_BLUE_BG))
                                                    .text_size(crate::theme::fs(11.0))
                                                    .text_color(c(ACCENT_BLUE))
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.service
                                                            .flush_next_queued_prompt(&flush_sid);
                                                        cx.notify();
                                                    }))
                                                    .child("立即发送"),
                                            )
                                        }),
                                )
                                .children(queued_items.into_iter().enumerate().map(|(qi, item)| {
                                    let rm_sid = queued_sid.clone();
                                    let rm_id = item.id.clone();
                                    let preview = single_line_preview(&item.text, 120);
                                    let img_suffix = if item.image_paths.is_empty() {
                                        String::new()
                                    } else {
                                        format!(" · {} 张图片", item.image_paths.len())
                                    };
                                    div()
                                        .w_full()
                                        .min_w_0()
                                        .px_2()
                                        .py_1()
                                        .rounded_md()
                                        .bg(c(BG_CARD))
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap_2()
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .truncate()
                                                .text_size(crate::theme::fs(12.0))
                                                .text_color(c(TEXT_SECONDARY))
                                                .child(format!("{preview}{img_suffix}")),
                                        )
                                        .child(
                                            div()
                                                .id(SharedString::from(format!(
                                                    "rm-queued-prompt-{qi}"
                                                )))
                                                .flex_shrink_0()
                                                .w(px(18.0))
                                                .h(px(18.0))
                                                .rounded_sm()
                                                .cursor_pointer()
                                                .hover(|s| s.bg(c(BG_HOVER)))
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .tooltip(tip("取消排队"))
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.service
                                                        .remove_queued_prompt(&rm_sid, &rm_id);
                                                    cx.notify();
                                                }))
                                                .child(
                                                    icon(IconName::X, 11.0)
                                                        .text_color(c(TEXT_MUTED)),
                                                ),
                                        )
                                })),
                        )
                    })
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .max_w(gpui::rems(56.0))
                            .rounded_2xl()
                            .bg(c(BG_PANEL))
                            .border_1()
                            .border_color(c(BORDER_STRONG))
                            .shadow(vec![BoxShadow {
                                color: hsla(0.0, 0.0, 0.0, 0.32),
                                offset: point(px(0.0), px(6.0)),
                                blur_radius: px(18.0),
                                spread_radius: px(0.0),
                                inset: false,
                            }])
                            .px_4()
                            .pt_3()
                            .pb_2p5()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .when(!self.pending_context_refs.is_empty(), |d| {
                                let show_clear_all = self.pending_context_refs.len() > 1;
                                d.child(
                                    div()
                                        .w_full()
                                        .flex()
                                        .flex_wrap()
                                        .items_center()
                                        .gap_1p5()
                                        .children(self.pending_context_refs.iter().enumerate().map(
                                            |(idx, ctx_ref)| {
                                                let (chip_icon, bg_col, border_col, hover_col, ic_col, tip_text) =
                                                    match ctx_ref {
                                                        PendingContextRef::Host(_) => (
                                                            IconName::Server,
                                                            ACCENT_GREEN_BG,
                                                            0x1E4B32,
                                                            ACCENT_GREEN,
                                                            ACCENT_GREEN,
                                                            "发送时自动将主机 IP、端口、账号与认证凭据提供给 AI，聊天记录脱敏显示",
                                                        ),
                                                        PendingContextRef::Database(_) => (
                                                            IconName::Database,
                                                            ACCENT_BLUE_BG,
                                                            0x264470,
                                                            ACCENT_BLUE,
                                                            ACCENT_BLUE,
                                                            "发送时自动将数据库连接信息与凭据提供给 AI，聊天记录脱敏显示",
                                                        ),
                                                    };
                                                let label = ctx_ref.chip_label();
                                                div()
                                                    .id(SharedString::from(format!(
                                                        "pending-ctx-ref-{idx}"
                                                    )))
                                                    .h(px(26.0))
                                                    .pl_2()
                                                    .pr_1()
                                                    .rounded_md()
                                                    .bg(c(bg_col))
                                                    .border_1()
                                                    .border_color(c(border_col))
                                                    .hover(move |s| s.border_color(c(hover_col)))
                                                    .tooltip(tip(tip_text))
                                                    .flex()
                                                    .items_center()
                                                    .gap_1p5()
                                                    .child(
                                                        icon(chip_icon, 12.0)
                                                            .text_color(c(ic_col)),
                                                    )
                                                    .child(
                                                        div()
                                                            .max_w(px(240.0))
                                                            .truncate()
                                                            .text_size(crate::theme::fs(11.0))
                                                            .font_weight(gpui::FontWeight::MEDIUM)
                                                            .text_color(c(TEXT_PRIMARY))
                                                            .child(label),
                                                    )
                                                    .child(
                                                        div()
                                                            .id(SharedString::from(format!(
                                                                "rm-pending-ctx-ref-{idx}"
                                                            )))
                                                            .w(px(16.0))
                                                            .h(px(16.0))
                                                            .rounded_sm()
                                                            .cursor_pointer()
                                                            .hover(|s| s.bg(c(BG_HOVER)))
                                                            .flex()
                                                            .items_center()
                                                            .justify_center()
                                                            .on_mouse_down(
                                                                MouseButton::Left,
                                                                |_, _, cx| cx.stop_propagation(),
                                                            )
                                                            .on_click(cx.listener(
                                                                move |this, _, _, cx| {
                                                                    this.remove_pending_context_ref(
                                                                        idx, cx,
                                                                    );
                                                                },
                                                            ))
                                                            .child(
                                                                icon(IconName::X, 10.5)
                                                                    .text_color(c(TEXT_SECONDARY)),
                                                            ),
                                                    )
                                            },
                                        ))
                                        .when(show_clear_all, |row| {
                                            row.child(
                                                div()
                                                    .id("clear-all-pending-ctx-refs")
                                                    .px_1p5()
                                                    .py_0p5()
                                                    .rounded_sm()
                                                    .cursor_pointer()
                                                    .hover(|s| s.bg(c(BG_HOVER)))
                                                    .text_size(crate::theme::fs(10.5))
                                                    .text_color(c(TEXT_MUTED))
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.clear_pending_context_refs(cx);
                                                    }))
                                                    .child("清空"),
                                            )
                                        }),
                                )
                            })
                            .when(!self.pending_vault_refs.is_empty(), |d| {
                                let show_clear_all = self.pending_vault_refs.len() > 1;
                                d.child(
                                    div()
                                        .w_full()
                                        .flex()
                                        .flex_wrap()
                                        .items_center()
                                        .gap_1p5()
                                        .children(self.pending_vault_refs.iter().enumerate().map(
                                            |(idx, entry)| {
                                                let label =
                                                    aio_workbench::format_vault_ref_badge(entry);
                                                div()
                                                    .id(SharedString::from(format!(
                                                        "pending-vault-ref-{idx}"
                                                    )))
                                                    .h(px(26.0))
                                                    .pl_2()
                                                    .pr_1()
                                                    .rounded_md()
                                                    .bg(c(crate::theme::ACCENT_AMBER_BG))
                                                    .border_1()
                                                    .border_color(c(0x4A3A18))
                                                    .hover(|s| s.border_color(c(ACCENT_AMBER)))
                                                    .tooltip(tip(
                                                        "发送时自动将完整凭证提供给 AI，聊天记录中脱敏显示",
                                                    ))
                                                    .flex()
                                                    .items_center()
                                                    .gap_1p5()
                                                    .child(
                                                        icon(IconName::Lock, 12.0)
                                                            .text_color(c(ACCENT_AMBER)),
                                                    )
                                                    .child(
                                                        div()
                                                            .max_w(px(220.0))
                                                            .truncate()
                                                            .text_size(crate::theme::fs(11.0))
                                                            .font_weight(gpui::FontWeight::MEDIUM)
                                                            .text_color(c(TEXT_PRIMARY))
                                                            .child(label),
                                                    )
                                                    .child(
                                                        div()
                                                            .id(SharedString::from(format!(
                                                                "rm-pending-vault-ref-{idx}"
                                                            )))
                                                            .w(px(16.0))
                                                            .h(px(16.0))
                                                            .rounded_sm()
                                                            .cursor_pointer()
                                                            .hover(|s| s.bg(c(BG_HOVER)))
                                                            .flex()
                                                            .items_center()
                                                            .justify_center()
                                                            .on_mouse_down(
                                                                MouseButton::Left,
                                                                |_, _, cx| cx.stop_propagation(),
                                                            )
                                                            .on_click(cx.listener(
                                                                move |this, _, _, cx| {
                                                                    this.remove_pending_vault_ref(
                                                                        idx, cx,
                                                                    );
                                                                },
                                                            ))
                                                            .child(
                                                                icon(IconName::X, 10.5)
                                                                    .text_color(c(TEXT_SECONDARY)),
                                                            ),
                                                    )
                                            },
                                        ))
                                        .when(show_clear_all, |row| {
                                            row.child(
                                                div()
                                                    .id("clear-all-pending-vault-refs")
                                                    .px_1p5()
                                                    .py_0p5()
                                                    .rounded_sm()
                                                    .cursor_pointer()
                                                    .hover(|s| s.bg(c(BG_HOVER)))
                                                    .text_size(crate::theme::fs(10.5))
                                                    .text_color(c(TEXT_MUTED))
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.clear_pending_vault_refs(cx);
                                                    }))
                                                    .child("清空"),
                                            )
                                        }),
                                )
                            })
                            .when(!self.pending_code_refs.is_empty(), |d| {
                                let show_clear_all = self.pending_code_refs.len() > 1;
                                d.child(
                                    div()
                                        .w_full()
                                        .flex()
                                        .flex_wrap()
                                        .items_center()
                                        .gap_1p5()
                                        .children(self.pending_code_refs.iter().enumerate().map(
                                            |(idx, snippet)| {
                                                let label = snippet.chip_label();
                                                let preview = snippet.tooltip_preview();
                                                div()
                                                    .id(SharedString::from(format!(
                                                        "pending-code-ref-{idx}"
                                                    )))
                                                    .h(px(26.0))
                                                    .pl_2()
                                                    .pr_1()
                                                    .rounded_md()
                                                    .bg(c(ACCENT_BLUE_BG))
                                                    .border_1()
                                                    .border_color(c(BORDER_STRONG))
                                                    .hover(|s| s.border_color(c(ACCENT_BLUE)))
                                                    .tooltip(move |window, cx| {
                                                        gpui_component::tooltip::Tooltip::new(
                                                            preview.clone(),
                                                        )
                                                        .build(window, cx)
                                                    })
                                                    .flex()
                                                    .items_center()
                                                    .gap_1p5()
                                                    .child(
                                                        icon(IconName::FileCode, 12.0)
                                                            .text_color(c(ACCENT_BLUE)),
                                                    )
                                                    .child(
                                                        div()
                                                            .max_w(px(200.0))
                                                            .truncate()
                                                            .text_size(crate::theme::fs(11.0))
                                                            .font_weight(gpui::FontWeight::MEDIUM)
                                                            .text_color(c(TEXT_PRIMARY))
                                                            .child(label),
                                                    )
                                                    .child(
                                                        div()
                                                            .id(SharedString::from(format!(
                                                                "rm-pending-code-ref-{idx}"
                                                            )))
                                                            .w(px(16.0))
                                                            .h(px(16.0))
                                                            .rounded_sm()
                                                            .cursor_pointer()
                                                            .hover(|s| s.bg(c(BG_HOVER)))
                                                            .flex()
                                                            .items_center()
                                                            .justify_center()
                                                            .on_mouse_down(
                                                                MouseButton::Left,
                                                                |_, _, cx| cx.stop_propagation(),
                                                            )
                                                            .on_click(cx.listener(
                                                                move |this, _, _, cx| {
                                                                    this.remove_pending_code_ref(
                                                                        idx, cx,
                                                                    );
                                                                },
                                                            ))
                                                            .child(
                                                                icon(IconName::X, 10.5)
                                                                    .text_color(c(TEXT_SECONDARY)),
                                                            ),
                                                    )
                                            },
                                        ))
                                        .when(show_clear_all, |row| {
                                            row.child(
                                                div()
                                                    .id("clear-all-pending-code-refs")
                                                    .px_1p5()
                                                    .py_0p5()
                                                    .rounded_sm()
                                                    .cursor_pointer()
                                                    .hover(|s| s.bg(c(BG_HOVER)))
                                                    .text_size(crate::theme::fs(10.5))
                                                    .text_color(c(TEXT_MUTED))
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.clear_pending_code_refs(cx);
                                                    }))
                                                    .child("清空"),
                                            )
                                        }),
                                )
                            })
                            .when(!self.pending_images.is_empty(), |d| {
                                d.child(
                                    div()
                                        .w_full()
                                        .flex()
                                        .flex_wrap()
                                        .items_center()
                                        .gap_2()
                                        .children(self.pending_images.iter().enumerate().map(
                                            |(idx, path)| {
                                                let click_p = path.clone();
                                                let host_path =
                                                    self.resolve_attachment_host_path(path);
                                                let fname = host_path
                                                    .file_name()
                                                    .and_then(|n| n.to_str())
                                                    .unwrap_or("image")
                                                    .to_string();
                                                div()
                                                    .id(SharedString::from(format!(
                                                        "pending-img-{idx}"
                                                    )))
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
                                                    .on_click(cx.listener(
                                                        move |this, _, _, cx| {
                                                            this.open_image_preview(
                                                                click_p.clone(),
                                                                cx,
                                                            );
                                                        },
                                                    ))
                                                    .child(
                                                        img(host_path)
                                                            .w(px(30.0))
                                                            .h(px(30.0))
                                                            .rounded_md(),
                                                    )
                                                    .child(
                                                        div()
                                                            .max_w(px(140.0))
                                                            .truncate()
                                                            .text_size(crate::theme::fs(11.0))
                                                            .text_color(c(TEXT_SECONDARY))
                                                            .child(fname),
                                                    )
                                                    .child(
                                                        div()
                                                            .id(SharedString::from(format!(
                                                                "rm-pending-img-{idx}"
                                                            )))
                                                            .w(px(18.0))
                                                            .h(px(18.0))
                                                            .rounded_sm()
                                                            .cursor_pointer()
                                                            .hover(|s| s.bg(c(BG_HOVER)))
                                                            .flex()
                                                            .items_center()
                                                            .justify_center()
                                                            .on_mouse_down(
                                                                MouseButton::Left,
                                                                |_, _, cx| cx.stop_propagation(),
                                                            )
                                                            .on_click(cx.listener(
                                                                move |this, _, _, cx| {
                                                                    this.remove_pending_image(
                                                                        idx, cx,
                                                                    );
                                                                },
                                                            ))
                                                            .child(
                                                                icon(IconName::X, 11.0)
                                                                    .text_color(c(TEXT_MUTED)),
                                                            ),
                                                    )
                                            },
                                        )),
                                )
                            })
                            .child(
                                // Borderless multi-line input area
                                div()
                                    .w_full()
                                    .min_h(px(44.0))
                                    .child(Textarea::new(&self.composer).appearance(false)),
                            )
                            .when(is_wiki_domain, |card| {
                                let ingest_active = wiki_mode == Some(WikiAiTaskKind::Ingest);
                                let lint_active = wiki_mode == Some(WikiAiTaskKind::Lint);
                                let ingest_label = if wiki_raw_count > 0 {
                                    format!("整理收件箱 ({wiki_raw_count})")
                                } else {
                                    "整理收件箱".to_owned()
                                };
                                let pill_chip = |id: &'static str,
                                                 ic: IconName,
                                                 label: String,
                                                 active: bool,
                                                 tooltip_text: &'static str,
                                                 kind: WikiAiTaskKind| {
                                    div()
                                        .id(id)
                                        .h(px(26.0))
                                        .px_2p5()
                                        .rounded_full()
                                        .cursor_pointer()
                                        .border_1()
                                        .bg(if active {
                                            c(ACCENT_BLUE_BG)
                                        } else {
                                            c(BG_CARD)
                                        })
                                        .border_color(if active {
                                            c(0x264470)
                                        } else {
                                            c(BORDER_SUBTLE)
                                        })
                                        .when(!active, |d| {
                                            d.hover(|s| {
                                                s.bg(c(BG_HOVER)).border_color(c(BORDER_STRONG))
                                            })
                                        })
                                        .tooltip(tip(tooltip_text))
                                        .flex()
                                        .items_center()
                                        .gap_1p5()
                                        .text_xs()
                                        .font_weight(if active {
                                            gpui::FontWeight::MEDIUM
                                        } else {
                                            gpui::FontWeight::NORMAL
                                        })
                                        .text_color(if active {
                                            c(0x97C4FF)
                                        } else {
                                            c(TEXT_SECONDARY)
                                        })
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.toggle_wiki_composer_mode(kind, window, cx);
                                        }))
                                        .child(icon(ic, 12.0).text_color(if active {
                                            c(ACCENT_BLUE)
                                        } else {
                                            c(TEXT_MUTED)
                                        }))
                                        .child(label)
                                };
                                card.child(
                                    div()
                                        .w_full()
                                        .flex()
                                        .flex_wrap()
                                        .items_center()
                                        .gap_1p5()
                                        .child(pill_chip(
                                            "wiki-mode-pill-ingest",
                                            IconName::Sparkles,
                                            ingest_label,
                                            ingest_active,
                                            "选中后按 Enter 或发送按钮，自动编译 raw/ 原始素材进 Wiki（可附带补充要求）",
                                            WikiAiTaskKind::Ingest,
                                        ))
                                        .child(pill_chip(
                                            "wiki-mode-pill-lint",
                                            IconName::ShieldCheck,
                                            "知识库体检".to_owned(),
                                            lint_active,
                                            "选中后按 Enter 或发送按钮，检查矛盾、过期、重复、孤儿页与断链",
                                            WikiAiTaskKind::Lint,
                                        )),
                                )
                            })
                            .child(
                                // Compact integrated composer toolbar with upward Popover pickers
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_2()
                                    .child(
                                        // Left: '+' actions Popover (image / clipboard / @file / slash) + upward Mode Popover
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_1p5()
                                            .child(
                                                Popover::new("composer-plus-popover")
                                                    .anchor(Anchor::BottomLeft)
                                                    .appearance(false)
                                                    .trigger(
                                                        Button::new("composer-plus-trigger")
                                                            .ghost()
                                                            .xsmall()
                                                            .compact()
                                                            .tooltip("添加图片、引用主机/数据库/文件/凭据或命令")
                                                            .child(
                                                                icon(IconName::Plus, 14.0)
                                                                    .text_color(c(TEXT_SECONDARY)),
                                                            ),
                                                    )
                                                    .content(move |_, _, cx| {
                                                        let pop = cx.entity();
                                                        let app = weak_plus.clone();
                                                        let pop_img = pop.clone();
                                                        let app_img = app.clone();
                                                        let pop_paste = pop.clone();
                                                        let app_paste = app.clone();
                                                        let pop_host = pop.clone();
                                                        let app_host = app.clone();
                                                        let pop_db = pop.clone();
                                                        let app_db = app.clone();
                                                        let pop_secret = pop.clone();
                                                        let app_secret = app.clone();
                                                        let pop_at = pop.clone();
                                                        let app_at = app.clone();
                                                        let pop_vault = pop.clone();
                                                        let app_vault = app.clone();
                                                        let pop_slash = pop;
                                                        let app_slash = app;
                                                        div()
                                                            .w(px(276.0))
                                                            .p_2()
                                                            .rounded_xl()
                                                            .bg(c(BG_CARD))
                                                            .border_1()
                                                            .border_color(c(BORDER_STRONG))
                                                            .shadow(popover_shadow())
                                                            .flex()
                                                            .flex_col()
                                                            .gap_1()
                                                            .child(
                                                                div()
                                                                    .id("plus-attach-img")
                                                                    .px_3()
                                                                    .py_2()
                                                                    .rounded_lg()
                                                                    .cursor_pointer()
                                                                    .hover(|s| s.bg(c(BG_HOVER)))
                                                                    .flex()
                                                                    .items_center()
                                                                    .justify_between()
                                                                    .gap_4()
                                                                    .on_click(move |_, window, cx| {
                                                                        pop_img.update(cx, |st, cx| {
                                                                            st.dismiss(window, cx);
                                                                        });
                                                                        let _ = app_img.update(
                                                                            cx,
                                                                            |a, cx| {
                                                                                a.open_attach_image_modal(cx);
                                                                            },
                                                                        );
                                                                    })
                                                                    .child(
                                                                        div()
                                                                            .flex()
                                                                            .items_center()
                                                                            .gap_2p5()
                                                                            .text_xs()
                                                                            .text_color(c(TEXT_PRIMARY))
                                                                            .child(
                                                                                icon(IconName::Image, 13.5)
                                                                                    .text_color(c(TEXT_SECONDARY)),
                                                                            )
                                                                            .child("添加图片附件"),
                                                                    ),
                                                            )
                                                            .child(
                                                                div()
                                                                    .id("plus-paste-img")
                                                                    .px_3()
                                                                    .py_2()
                                                                    .rounded_lg()
                                                                    .cursor_pointer()
                                                                    .hover(|s| s.bg(c(BG_HOVER)))
                                                                    .flex()
                                                                    .items_center()
                                                                    .justify_between()
                                                                    .gap_4()
                                                                    .on_click(move |_, window, cx| {
                                                                        pop_paste.update(cx, |st, cx| {
                                                                            st.dismiss(window, cx);
                                                                        });
                                                                        let _ = app_paste.update(
                                                                            cx,
                                                                            |a, cx| {
                                                                                if !a.paste_clipboard_image(cx) {
                                                                                    a.show_toast("剪贴板中未检测到图片", cx);
                                                                                }
                                                                            },
                                                                        );
                                                                    })
                                                                    .child(
                                                                        div()
                                                                            .flex()
                                                                            .items_center()
                                                                            .gap_2p5()
                                                                            .text_xs()
                                                                            .text_color(c(TEXT_PRIMARY))
                                                                            .child(
                                                                                icon(IconName::ClipboardPaste, 13.5)
                                                                                    .text_color(c(TEXT_SECONDARY)),
                                                                            )
                                                                            .child("粘贴剪贴板图片"),
                                                                    )
                                                                    .child(
                                                                        div()
                                                                            .flex_shrink_0()
                                                                            .text_size(crate::theme::fs(10.5))
                                                                            .text_color(c(TEXT_MUTED))
                                                                            .child("Ctrl+V"),
                                                                    ),
                                                            )
                                                            .child(div().h(px(1.0)).mx_1().bg(c(BORDER_SUBTLE)))
                                                            .child(
                                                                div()
                                                                    .id("plus-at-host")
                                                                    .px_3()
                                                                    .py_2()
                                                                    .rounded_lg()
                                                                    .cursor_pointer()
                                                                    .hover(|s| s.bg(c(BG_HOVER)))
                                                                    .flex()
                                                                    .items_center()
                                                                    .justify_between()
                                                                    .gap_4()
                                                                    .on_click(move |_, window, cx| {
                                                                        pop_host.update(cx, |st, cx| {
                                                                            st.dismiss(window, cx);
                                                                        });
                                                                        let _ = app_host.update(
                                                                            cx,
                                                                            |a, cx| {
                                                                                a.insert_at_trigger("@主机", window, cx);
                                                                            },
                                                                        );
                                                                    })
                                                                    .child(
                                                                        div()
                                                                            .flex()
                                                                            .items_center()
                                                                            .gap_2p5()
                                                                            .text_xs()
                                                                            .text_color(c(TEXT_PRIMARY))
                                                                            .child(
                                                                                icon(IconName::Server, 13.5)
                                                                                    .text_color(c(ACCENT_GREEN)),
                                                                            )
                                                                            .child("引用 SSH 主机"),
                                                                    )
                                                                    .child(
                                                                        div()
                                                                            .flex_shrink_0()
                                                                            .text_size(crate::theme::fs(10.5))
                                                                            .text_color(c(TEXT_MUTED))
                                                                            .child("@主机"),
                                                                    ),
                                                            )
                                                            .child(
                                                                div()
                                                                    .id("plus-at-db")
                                                                    .px_3()
                                                                    .py_2()
                                                                    .rounded_lg()
                                                                    .cursor_pointer()
                                                                    .hover(|s| s.bg(c(BG_HOVER)))
                                                                    .flex()
                                                                    .items_center()
                                                                    .justify_between()
                                                                    .gap_4()
                                                                    .on_click(move |_, window, cx| {
                                                                        pop_db.update(cx, |st, cx| {
                                                                            st.dismiss(window, cx);
                                                                        });
                                                                        let _ = app_db.update(
                                                                            cx,
                                                                            |a, cx| {
                                                                                a.insert_at_trigger("@数据库", window, cx);
                                                                            },
                                                                        );
                                                                    })
                                                                    .child(
                                                                        div()
                                                                            .flex()
                                                                            .items_center()
                                                                            .gap_2p5()
                                                                            .text_xs()
                                                                            .text_color(c(TEXT_PRIMARY))
                                                                            .child(
                                                                                icon(IconName::Database, 13.5)
                                                                                    .text_color(c(ACCENT_BLUE)),
                                                                            )
                                                                            .child("引用数据库"),
                                                                    )
                                                                    .child(
                                                                        div()
                                                                            .flex_shrink_0()
                                                                            .text_size(crate::theme::fs(10.5))
                                                                            .text_color(c(TEXT_MUTED))
                                                                            .child("@数据库"),
                                                                    ),
                                                            )
                                                            .child(
                                                                div()
                                                                    .id("plus-at-secret")
                                                                    .px_3()
                                                                    .py_2()
                                                                    .rounded_lg()
                                                                    .cursor_pointer()
                                                                    .hover(|s| s.bg(c(BG_HOVER)))
                                                                    .flex()
                                                                    .items_center()
                                                                    .justify_between()
                                                                    .gap_4()
                                                                    .on_click(move |_, window, cx| {
                                                                        pop_secret.update(cx, |st, cx| {
                                                                            st.dismiss(window, cx);
                                                                        });
                                                                        let _ = app_secret.update(
                                                                            cx,
                                                                            |a, cx| {
                                                                                a.insert_at_trigger("@凭据", window, cx);
                                                                            },
                                                                        );
                                                                    })
                                                                    .child(
                                                                        div()
                                                                            .flex()
                                                                            .items_center()
                                                                            .gap_2p5()
                                                                            .text_xs()
                                                                            .text_color(c(TEXT_PRIMARY))
                                                                            .child(
                                                                                icon(IconName::Lock, 13.5)
                                                                                    .text_color(c(ACCENT_AMBER)),
                                                                            )
                                                                            .child("引用加密凭据"),
                                                                    )
                                                                    .child(
                                                                        div()
                                                                            .flex_shrink_0()
                                                                            .text_size(crate::theme::fs(10.5))
                                                                            .text_color(c(TEXT_MUTED))
                                                                            .child("@凭据"),
                                                                    ),
                                                            )
                                                            .child(
                                                                div()
                                                                    .id("plus-at-file")
                                                                    .px_3()
                                                                    .py_2()
                                                                    .rounded_lg()
                                                                    .cursor_pointer()
                                                                    .hover(|s| s.bg(c(BG_HOVER)))
                                                                    .flex()
                                                                    .items_center()
                                                                    .justify_between()
                                                                    .gap_4()
                                                                    .on_click(move |_, window, cx| {
                                                                        pop_at.update(cx, |st, cx| {
                                                                            st.dismiss(window, cx);
                                                                        });
                                                                        let _ = app_at.update(
                                                                            cx,
                                                                            |a, cx| {
                                                                                a.insert_at_trigger("@", window, cx);
                                                                            },
                                                                        );
                                                                    })
                                                                    .child(
                                                                        div()
                                                                            .flex()
                                                                            .items_center()
                                                                            .gap_2p5()
                                                                            .text_xs()
                                                                            .text_color(c(TEXT_PRIMARY))
                                                                            .child(
                                                                                icon(IconName::AtSign, 13.5)
                                                                                    .text_color(c(TEXT_SECONDARY)),
                                                                            )
                                                                            .child("引用项目文件"),
                                                                    )
                                                                    .child(
                                                                        div()
                                                                            .flex_shrink_0()
                                                                            .text_size(crate::theme::fs(10.5))
                                                                            .text_color(c(TEXT_MUTED))
                                                                            .child("@"),
                                                                    ),
                                                            )
                                                            .child(
                                                                div()
                                                                    .id("plus-vault-ref")
                                                                    .px_3()
                                                                    .py_2()
                                                                    .rounded_lg()
                                                                    .cursor_pointer()
                                                                    .hover(|s| s.bg(c(BG_HOVER)))
                                                                    .flex()
                                                                    .items_center()
                                                                    .justify_between()
                                                                    .gap_4()
                                                                    .on_click(move |_, window, cx| {
                                                                        pop_vault.update(cx, |st, cx| {
                                                                            st.dismiss(window, cx);
                                                                        });
                                                                        let _ = app_vault.update(
                                                                            cx,
                                                                            |a, cx| {
                                                                                a.open_vault_picker(window, cx);
                                                                            },
                                                                        );
                                                                    })
                                                                    .child(
                                                                        div()
                                                                            .flex()
                                                                            .items_center()
                                                                            .gap_2p5()
                                                                            .text_xs()
                                                                            .text_color(c(TEXT_PRIMARY))
                                                                            .child(
                                                                                icon(IconName::KeyRound, 13.5)
                                                                                    .text_color(c(TEXT_SECONDARY)),
                                                                            )
                                                                            .child("管理加密凭据"),
                                                                    )
                                                                    .child(
                                                                        div()
                                                                            .flex_shrink_0()
                                                                            .text_size(crate::theme::fs(10.5))
                                                                            .text_color(c(TEXT_MUTED))
                                                                            .child("Ctrl+Shift+K"),
                                                                    ),
                                                            )
                                                            .child(div().h(px(1.0)).mx_1().bg(c(BORDER_SUBTLE)))
                                                            .child(
                                                                div()
                                                                    .id("plus-slash-cmd")
                                                                    .px_3()
                                                                    .py_2()
                                                                    .rounded_lg()
                                                                    .cursor_pointer()
                                                                    .hover(|s| s.bg(c(BG_HOVER)))
                                                                    .flex()
                                                                    .items_center()
                                                                    .justify_between()
                                                                    .gap_4()
                                                                    .on_click(move |_, window, cx| {
                                                                        pop_slash.update(cx, |st, cx| {
                                                                            st.dismiss(window, cx);
                                                                        });
                                                                        let _ = app_slash.update(
                                                                            cx,
                                                                            |a, cx| {
                                                                                a.composer.update(cx, |st, cx| {
                                                                                    let cur = st.value().to_string();
                                                                                    if cur.trim().is_empty() {
                                                                                        st.set_value("/", window, cx);
                                                                                    }
                                                                                    st.focus(window, cx);
                                                                                });
                                                                                cx.notify();
                                                                            },
                                                                        );
                                                                    })
                                                                    .child(
                                                                        div()
                                                                            .flex()
                                                                            .items_center()
                                                                            .gap_2p5()
                                                                            .text_xs()
                                                                            .text_color(c(TEXT_PRIMARY))
                                                                            .child(
                                                                                icon(IconName::Terminal, 13.5)
                                                                                    .text_color(c(TEXT_SECONDARY)),
                                                                            )
                                                                            .child("斜杠命令"),
                                                                    )
                                                                    .child(
                                                                        div()
                                                                            .flex_shrink_0()
                                                                            .text_size(crate::theme::fs(10.5))
                                                                            .text_color(c(TEXT_MUTED))
                                                                            .child("/"),
                                                                    ),
                                                            )
                                                    }),
                                            )
                                            .child(
                                                Popover::new("composer-agent-popover")
                                                    .anchor(Anchor::BottomLeft)
                                                    .appearance(false)
                                                    .trigger(
                                                        Button::new("composer-agent-trigger")
                                                            .ghost()
                                                            .xsmall()
                                                            .compact()
                                                            .disabled(is_running)
                                                            .tooltip(if is_running {
                                                                "当前轮次执行中，完成后可原地切换 Agent"
                                                            } else {
                                                                "原地切换执行 Agent（同 Worktree 自动继承上下文）"
                                                            })
                                                            .child(
                                                                div()
                                                                    .px_1p5()
                                                                    .flex()
                                                                    .items_center()
                                                                    .gap_1()
                                                                    .child(crate::theme::agent_icon(
                                                                        cur_agent, 12.5,
                                                                    ))
                                                                    .child(
                                                                        div()
                                                                            .text_xs()
                                                                            .text_color(c(
                                                                                TEXT_PRIMARY,
                                                                            ))
                                                                            .child(cur_agent.name()),
                                                                    )
                                                                    .child(
                                                                        icon(
                                                                            IconName::ChevronDown,
                                                                            11.0,
                                                                        )
                                                                        .text_color(c(TEXT_MUTED)),
                                                                    ),
                                                            ),
                                                    )
                                                    .content(move |_, _, cx| {
                                                        let pop = cx.entity();
                                                        let app = weak_agent.clone();
                                                        let choices = agent_choices.clone();
                                                        let pop_sum = pop.clone();
                                                        let app_sum = app.clone();
                                                        div()
                                                            .w(px(284.0))
                                                            .p_2()
                                                            .rounded_xl()
                                                            .bg(c(BG_CARD))
                                                            .border_1()
                                                            .border_color(c(BORDER_STRONG))
                                                            .shadow(popover_shadow())
                                                            .flex()
                                                            .flex_col()
                                                            .gap_1()
                                                            .child(
                                                                div()
                                                                    .px_2p5()
                                                                    .pt_1()
                                                                    .pb_0p5()
                                                                    .flex()
                                                                    .flex_col()
                                                                    .gap_0p5()
                                                                    .child(
                                                                        div()
                                                                            .text_xs()
                                                                            .font_weight(
                                                                                gpui::FontWeight::SEMIBOLD,
                                                                            )
                                                                            .text_color(c(
                                                                                TEXT_PRIMARY,
                                                                            ))
                                                                            .child("原地切换执行 Agent"),
                                                                    )
                                                                    .child(
                                                                        div()
                                                                            .text_size(
                                                                                crate::theme::fs(
                                                                                    10.5,
                                                                                ),
                                                                            )
                                                                            .text_color(c(
                                                                                TEXT_MUTED,
                                                                            ))
                                                                            .child(
                                                                                "共享同一 Worktree，下条消息自动增量继承上下文",
                                                                            ),
                                                                    ),
                                                            )
                                                            .children(choices.into_iter().map(
                                                                move |(kind, enabled)| {
                                                                    let selected =
                                                                        kind == cur_agent;
                                                                    let pop_c = pop.clone();
                                                                    let app_c = app.clone();
                                                                    div()
                                                                        .id(SharedString::from(
                                                                            format!(
                                                                                "composer-agent-opt-{}",
                                                                                kind.id()
                                                                            ),
                                                                        ))
                                                                        .px_3()
                                                                        .py_2()
                                                                        .rounded_lg()
                                                                        .cursor_pointer()
                                                                        .bg(if selected {
                                                                            c(BG_ACTIVE)
                                                                        } else {
                                                                            c(BG_CARD)
                                                                        })
                                                                        .hover(|s| {
                                                                            s.bg(c(BG_HOVER))
                                                                        })
                                                                        .flex()
                                                                        .items_center()
                                                                        .justify_between()
                                                                        .gap_3()
                                                                        .on_click(
                                                                            move |_, window, cx| {
                                                                                pop_c.update(
                                                                                    cx,
                                                                                    |st, cx| {
                                                                                        st.dismiss(
                                                                                            window,
                                                                                            cx,
                                                                                        );
                                                                                    },
                                                                                );
                                                                                let _ = app_c
                                                                                    .update(
                                                                                        cx,
                                                                                        |a, cx| {
                                                                                            if enabled
                                                                                            {
                                                                                                a.switch_active_session_agent(
                                                                                                    kind,
                                                                                                    window,
                                                                                                    cx,
                                                                                                );
                                                                                            } else {
                                                                                                a.open_settings(
                                                                                                    window,
                                                                                                    cx,
                                                                                                );
                                                                                            }
                                                                                        },
                                                                                    );
                                                                            },
                                                                        )
                                                                        .child(
                                                                            div()
                                                                                .flex()
                                                                                .items_center()
                                                                                .gap_2()
                                                                                .child(
                                                                                    crate::theme::agent_icon(
                                                                                        kind, 14.0,
                                                                                    ),
                                                                                )
                                                                                .child(
                                                                                    div()
                                                                                        .text_xs()
                                                                                        .font_weight(
                                                                                            gpui::FontWeight::MEDIUM,
                                                                                        )
                                                                                        .text_color(
                                                                                            if enabled
                                                                                            {
                                                                                                c(TEXT_PRIMARY)
                                                                                            } else {
                                                                                                c(TEXT_MUTED)
                                                                                            },
                                                                                        )
                                                                                        .child(
                                                                                            kind.name(),
                                                                                        ),
                                                                                ),
                                                                        )
                                                                        .child(if selected {
                                                                            icon(
                                                                                IconName::Check,
                                                                                13.0,
                                                                            )
                                                                            .text_color(c(
                                                                                ACCENT_BLUE,
                                                                            ))
                                                                            .into_any_element()
                                                                        } else if !enabled {
                                                                            div()
                                                                                .text_size(
                                                                                    crate::theme::fs(
                                                                                        10.5,
                                                                                    ),
                                                                                )
                                                                                .text_color(c(
                                                                                    TEXT_MUTED,
                                                                                ))
                                                                                .child("未启用")
                                                                                .into_any_element()
                                                                        } else {
                                                                            div()
                                                                                .text_size(
                                                                                    crate::theme::fs(
                                                                                        10.5,
                                                                                    ),
                                                                                )
                                                                                .text_color(c(
                                                                                    TEXT_MUTED,
                                                                                ))
                                                                                .child("切换")
                                                                                .into_any_element()
                                                                        })
                                                                },
                                                            ))
                                                            .when_some(
                                                                has_history_for_summary
                                                                    .then_some(other_enabled_agent)
                                                                    .flatten(),
                                                                |col, next_kind| {
                                                                    col.child(
                                                                        div()
                                                                            .h(px(1.0))
                                                                            .mx_1()
                                                                            .bg(c(BORDER_SUBTLE)),
                                                                    )
                                                                    .child(
                                                                        div()
                                                                            .id("composer-agent-handoff-memo")
                                                                            .px_3()
                                                                            .py_2()
                                                                            .rounded_lg()
                                                                            .cursor_pointer()
                                                                            .hover(|s| {
                                                                                s.bg(c(BG_HOVER))
                                                                            })
                                                                            .flex()
                                                                            .items_center()
                                                                            .gap_2()
                                                                            .on_click(
                                                                                move |_,
                                                                                      window,
                                                                                      cx| {
                                                                                    pop_sum.update(
                                                                                        cx,
                                                                                        |st, cx| {
                                                                                            st.dismiss(
                                                                                                window,
                                                                                                cx,
                                                                                            );
                                                                                        },
                                                                                    );
                                                                                    let _ = app_sum
                                                                                        .update(
                                                                                            cx,
                                                                                            |a, cx| {
                                                                                                a.request_handoff_summary(
                                                                                                    next_kind,
                                                                                                    cx,
                                                                                                );
                                                                                            },
                                                                                        );
                                                                                },
                                                                            )
                                                                            .child(
                                                                                icon(
                                                                                    IconName::FileText,
                                                                                    13.0,
                                                                                )
                                                                                .text_color(c(
                                                                                    ACCENT_BLUE,
                                                                                )),
                                                                            )
                                                                            .child(
                                                                                div()
                                                                                    .text_xs()
                                                                                    .text_color(c(
                                                                                        TEXT_SECONDARY,
                                                                                    ))
                                                                                    .child(format!(
                                                                                        "先让 {} 写交接总结",
                                                                                        cur_agent.name()
                                                                                    )),
                                                                            ),
                                                                    )
                                                                },
                                                            )
                                                    }),
                                            )
                                            .child(
                                                Popover::new("composer-mode-popover")
                                                    .anchor(Anchor::BottomLeft)
                                                    .appearance(false)
                                                    .trigger(
                                                        Button::new("composer-mode-trigger")
                                                            .ghost()
                                                            .xsmall()
                                                            .compact()
                                                            .tooltip("选择执行权限模式")
                                                            .child(
                                                                div()
                                                                    .px_1p5()
                                                                    .flex()
                                                                    .items_center()
                                                                    .gap_1()
                                                                    .text_xs()
                                                                    .text_color(
                                                                        if Some(cur_mode_val.as_str()) == full_access_mode {
                                                                            c(ACCENT_AMBER)
                                                                        } else {
                                                                            c(TEXT_SECONDARY)
                                                                        },
                                                                    )
                                                                    .child(mode_label)
                                                                    .child(
                                                                        icon(
                                                                            IconName::ChevronDown,
                                                                            11.0,
                                                                        )
                                                                        .text_color(c(TEXT_MUTED)),
                                                                    ),
                                                            ),
                                                    )
                                                    .content(move |_, _, cx| {
                                                        let pop = cx.entity();
                                                        let app = weak_mode.clone();
                                                        let cur = cur_mode_val.clone();
                                                        div()
                                                            .w(px(292.0))
                                                            .p_1p5()
                                                            .rounded_xl()
                                                            .bg(c(BG_CARD))
                                                            .border_1()
                                                            .border_color(c(BORDER_STRONG))
                                                            .shadow(popover_shadow())
                                                            .flex()
                                                            .flex_col()
                                                            .gap_0p5()
                                                            .child(
                                                                div()
                                                                    .px_2p5()
                                                                    .py_1p5()
                                                                    .text_size(crate::theme::fs(11.0))
                                                                    .text_color(c(TEXT_MUTED))
                                                                    .child("执行权限模式"),
                                                            )
                                                            .children(
                                                                mode_options.iter().map(
                                                                    move |opt| {
                                                                        let selected =
                                                                            opt.value == cur;
                                                                        let is_danger =
                                                                            Some(opt.value.as_str()) == full_access_mode;
                                                                        let title =
                                                                            opt.name.clone();
                                                                        let desc = opt.description.clone().unwrap_or_default();
                                                                        let val = opt.value.clone();
                                                                        let pop_c = pop.clone();
                                                                        let app_c = app.clone();
                                                                        div()
                                                                            .id(SharedString::from(
                                                                                format!(
                                                                                    "mode-opt-{val}"
                                                                                ),
                                                                            ))
                                                                            .px_2p5()
                                                                            .py_2()
                                                                            .rounded_lg()
                                                                            .cursor_pointer()
                                                                            .bg(if selected {
                                                                                c(BG_ACTIVE)
                                                                            } else {
                                                                                c(BG_CARD)
                                                                            })
                                                                            .hover(|s| {
                                                                                s.bg(c(BG_HOVER))
                                                                            })
                                                                            .flex()
                                                                            .items_center()
                                                                            .justify_between()
                                                                            .gap_2()
                                                                            .on_click(
                                                                                move |_, window, cx| {
                                                                                    let v =
                                                                                        val.clone();
                                                                                    pop_c.update(
                                                                                        cx,
                                                                                        |st, cx| {
                                                                                            st.dismiss(
                                                                                                window,
                                                                                                cx,
                                                                                            );
                                                                                        },
                                                                                    );
                                                                                    let _ = app_c
                                                                                        .update(
                                                                                            cx,
                                                                                            |a, cx| {
                                                                                                a.set_config(
                                                                                                    ConfigKey::Mode,
                                                                                                    v,
                                                                                                    cx,
                                                                                                );
                                                                                            },
                                                                                        );
                                                                                },
                                                                            )
                                                                            .child(
                                                                                div()
                                                                                    .flex_1()
                                                                                    .min_w_0()
                                                                                    .flex()
                                                                                    .flex_col()
                                                                                    .gap_0p5()
                                                                                    .child(
                                                                                        div()
                                                                                            .text_xs()
                                                                                            .font_weight(
                                                                                                gpui::FontWeight::MEDIUM,
                                                                                            )
                                                                                            .text_color(
                                                                                                if is_danger {
                                                                                                    c(ACCENT_AMBER)
                                                                                                } else {
                                                                                                    c(TEXT_PRIMARY)
                                                                                                },
                                                                                            )
                                                                                            .child(title),
                                                                                    )
                                                                                    .child(
                                                                                        div()
                                                                                            .text_size(crate::theme::fs(11.0))
                                                                                            .text_color(c(TEXT_MUTED))
                                                                                            .child(desc),
                                                                                    ),
                                                                            )
                                                                            .when(selected, |d| {
                                                                                d.child(
                                                                                    icon(
                                                                                        IconName::Check,
                                                                                        13.0,
                                                                                    )
                                                                                    .text_color(c(
                                                                                        TEXT_PRIMARY,
                                                                                    )),
                                                                                )
                                                                            })
                                                                    },
                                                                ),
                                                            )
                                                    }),
                                            ),
                                    )
                                    .child(
                                        // Right: upward Model Popover + Thought Level Popover + circular Send/Stop
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_1p5()
                                            .child(
                                                Popover::new("composer-model-popover")
                                                    .anchor(Anchor::BottomRight)
                                                    .appearance(false)
                                                    .trigger(
                                                        Button::new("composer-model-trigger")
                                                            .ghost()
                                                            .xsmall()
                                                            .compact()
                                                            .tooltip("选择模型")
                                                            .child(
                                                                div()
                                                                    .max_w(px(180.0))
                                                                    .px_1p5()
                                                                    .flex()
                                                                    .items_center()
                                                                    .gap_1()
                                                                    .text_xs()
                                                                    .text_color(c(TEXT_PRIMARY))
                                                                    .child(
                                                                        div()
                                                                            .truncate()
                                                                            .child(model_label),
                                                                    )
                                                                    .child(
                                                                        icon(
                                                                            IconName::ChevronDown,
                                                                            11.0,
                                                                        )
                                                                        .text_color(c(TEXT_MUTED)),
                                                                    ),
                                                            ),
                                                    )
                                                    .content(move |_, _, cx| {
                                                        let pop = cx.entity();
                                                        let app = weak_model.clone();
                                                        let cur = cur_model_val.clone();
                                                        div()
                                                            .w(px(276.0))
                                                            .max_h(px(300.0))
                                                            .id("model-popover-scroll")
                                                            .overflow_y_scroll()
                                                            .p_1p5()
                                                            .rounded_xl()
                                                            .bg(c(BG_CARD))
                                                            .border_1()
                                                            .border_color(c(BORDER_STRONG))
                                                            .shadow(popover_shadow())
                                                            .flex()
                                                            .flex_col()
                                                            .gap_0p5()
                                                            .child(
                                                                div()
                                                                    .px_2p5()
                                                                    .py_1p5()
                                                                    .text_size(crate::theme::fs(11.0))
                                                                    .text_color(c(TEXT_MUTED))
                                                                    .child("选择模型"),
                                                            )
                                                            .when(model_options.is_empty(), |d| {
                                                                d.child(
                                                                    div()
                                                                        .px_2p5()
                                                                        .py_2()
                                                                        .text_xs()
                                                                        .text_color(c(TEXT_MUTED))
                                                                        .child("正在获取可用模型..."),
                                                                )
                                                            })
                                                            .children(
                                                                model_options.iter().map(
                                                                    move |opt| {
                                                                        let selected =
                                                                            opt.value == cur;
                                                                        let val = opt.value.clone();
                                                                        let name = opt.name.clone();
                                                                        let sub = opt
                                                                            .description
                                                                            .clone()
                                                                            .filter(|s| !s.is_empty())
                                                                            .or_else(|| {
                                                                                (opt.value
                                                                                    != opt.name)
                                                                                    .then(|| {
                                                                                        opt.value
                                                                                            .clone()
                                                                                    })
                                                                            });
                                                                        let pop_c = pop.clone();
                                                                        let app_c = app.clone();
                                                                        div()
                                                                            .id(SharedString::from(
                                                                                format!(
                                                                                    "model-opt-{val}"
                                                                                ),
                                                                            ))
                                                                            .px_2p5()
                                                                            .py_1p5()
                                                                            .rounded_lg()
                                                                            .cursor_pointer()
                                                                            .bg(if selected {
                                                                                c(BG_ACTIVE)
                                                                            } else {
                                                                                c(BG_CARD)
                                                                            })
                                                                            .hover(|s| {
                                                                                s.bg(c(BG_HOVER))
                                                                            })
                                                                            .flex()
                                                                            .items_center()
                                                                            .justify_between()
                                                                            .gap_2()
                                                                            .on_click(
                                                                                move |_, window, cx| {
                                                                                    let v =
                                                                                        val.clone();
                                                                                    pop_c.update(
                                                                                        cx,
                                                                                        |st, cx| {
                                                                                            st.dismiss(
                                                                                                window,
                                                                                                cx,
                                                                                            );
                                                                                        },
                                                                                    );
                                                                                    let _ = app_c
                                                                                        .update(
                                                                                            cx,
                                                                                            |a, cx| {
                                                                                                a.set_config(
                                                                                                    ConfigKey::Model,
                                                                                                    v,
                                                                                                    cx,
                                                                                                );
                                                                                            },
                                                                                        );
                                                                                },
                                                                            )
                                                                            .child(
                                                                                div()
                                                                                    .flex_1()
                                                                                    .min_w_0()
                                                                                    .flex()
                                                                                    .flex_col()
                                                                                    .gap_0p5()
                                                                                    .child(
                                                                                        div()
                                                                                            .text_xs()
                                                                                            .font_weight(
                                                                                                gpui::FontWeight::MEDIUM,
                                                                                            )
                                                                                            .text_color(
                                                                                                c(TEXT_PRIMARY),
                                                                                            )
                                                                                            .truncate()
                                                                                            .child(name),
                                                                                    )
                                                                                    .when_some(
                                                                                        sub,
                                                                                        |d, s| {
                                                                                            d.child(
                                                                                                div()
                                                                                                    .text_size(crate::theme::fs(10.0))
                                                                                                    .text_color(c(TEXT_MUTED))
                                                                                                    .truncate()
                                                                                                    .child(s),
                                                                                            )
                                                                                        },
                                                                                    ),
                                                                            )
                                                                            .when(selected, |d| {
                                                                                d.child(
                                                                                    icon(
                                                                                        IconName::Check,
                                                                                        13.0,
                                                                                    )
                                                                                    .text_color(c(
                                                                                        TEXT_PRIMARY,
                                                                                    )),
                                                                                )
                                                                            })
                                                                    },
                                                                ),
                                                            )
                                                    }),
                                            )
                                            .child(
                                                Popover::new("composer-thought-popover")
                                                    .anchor(Anchor::BottomRight)
                                                    .appearance(false)
                                                    .trigger(
                                                        Button::new("composer-thought-trigger")
                                                            .ghost()
                                                            .xsmall()
                                                            .compact()
                                                            .tooltip("选择思考深度")
                                                            .child(
                                                                div()
                                                                    .px_1p5()
                                                                    .flex()
                                                                    .items_center()
                                                                    .gap_0p5()
                                                                    .text_xs()
                                                                    .text_color(c(TEXT_MUTED))
                                                                    .child(thought_label),
                                                            ),
                                                    )
                                                    .content(move |_, _, cx| {
                                                        let pop = cx.entity();
                                                        let app = weak_thought.clone();
                                                        let cur = cur_thought_val.clone();
                                                        div()
                                                            .w(px(196.0))
                                                            .p_1p5()
                                                            .rounded_xl()
                                                            .bg(c(BG_CARD))
                                                            .border_1()
                                                            .border_color(c(BORDER_STRONG))
                                                            .shadow(popover_shadow())
                                                            .flex()
                                                            .flex_col()
                                                            .gap_0p5()
                                                            .child(
                                                                div()
                                                                    .px_2p5()
                                                                    .py_1p5()
                                                                    .text_size(crate::theme::fs(11.0))
                                                                    .text_color(c(TEXT_MUTED))
                                                                    .child("思考深度"),
                                                            )
                                                            .children(
                                                                thought_options
                                                                    .iter()
                                                                    .map(move |opt| {
                                                                        let selected =
                                                                            opt.value == cur;
                                                                        let val = opt.value.clone();
                                                                        let title =
                                                                            opt.name.clone();
                                                                        let desc = opt.description.clone().unwrap_or_default();
                                                                        let pop_c = pop.clone();
                                                                        let app_c = app.clone();
                                                                        div()
                                                                            .id(SharedString::from(
                                                                                format!(
                                                                                    "thought-opt-{val}"
                                                                                ),
                                                                            ))
                                                                            .px_2p5()
                                                                            .py_1p5()
                                                                            .rounded_lg()
                                                                            .cursor_pointer()
                                                                            .bg(if selected {
                                                                                c(BG_ACTIVE)
                                                                            } else {
                                                                                c(BG_CARD)
                                                                            })
                                                                            .hover(|s| {
                                                                                s.bg(c(BG_HOVER))
                                                                            })
                                                                            .flex()
                                                                            .items_center()
                                                                            .justify_between()
                                                                            .gap_2()
                                                                            .on_click(
                                                                                move |_, window, cx| {
                                                                                    let v =
                                                                                        val.clone();
                                                                                    pop_c.update(
                                                                                        cx,
                                                                                        |st, cx| {
                                                                                            st.dismiss(
                                                                                                window,
                                                                                                cx,
                                                                                            );
                                                                                        },
                                                                                    );
                                                                                    let _ = app_c
                                                                                        .update(
                                                                                            cx,
                                                                                            |a, cx| {
                                                                                                a.set_config(
                                                                                                    ConfigKey::ThoughtLevel,
                                                                                                    v,
                                                                                                    cx,
                                                                                                );
                                                                                            },
                                                                                        );
                                                                                },
                                                                            )
                                                                            .child(
                                                                                div()
                                                                                    .flex()
                                                                                    .flex_col()
                                                                                    .gap_0p5()
                                                                                    .child(
                                                                                        div()
                                                                                            .text_xs()
                                                                                            .font_weight(
                                                                                                gpui::FontWeight::MEDIUM,
                                                                                            )
                                                                                            .text_color(
                                                                                                c(TEXT_PRIMARY),
                                                                                            )
                                                                                            .child(title),
                                                                                    )
                                                                                    .child(
                                                                                        div()
                                                                                            .text_size(crate::theme::fs(10.0))
                                                                                            .text_color(c(TEXT_MUTED))
                                                                                            .child(desc),
                                                                                    ),
                                                                            )
                                                                            .when(selected, |d| {
                                                                                d.child(
                                                                                    icon(
                                                                                        IconName::Check,
                                                                                        13.0,
                                                                                    )
                                                                                    .text_color(c(
                                                                                        TEXT_PRIMARY,
                                                                                    )),
                                                                                )
                                                                            })
                                                                    }),
                                                            )
                                                    }),
                                            )
                                            .when(is_running && has_draft && supports_live_steer, |d| {
                                                d.child(
                                                    Button::new("steer-prompt-btn")
                                                        .primary()
                                                        .small()
                                                        .ml_1()
                                                        .h(px(30.))
                                                        .px_2p5()
                                                        .rounded(px(15.))
                                                        .tooltip("立即插话到当前执行轮次 (Alt+M · Enter 加入队列)")
                                                        .label("插话")
                                                        .on_click(cx.listener(|this, _, window, cx| {
                                                            this.submit_steer_prompt(window, cx);
                                                        })),
                                                )
                                            })
                                            .child(if is_running {
                                                Button::new("cancel-turn-btn")
                                                    .danger()
                                                    .small()
                                                    .ml_1()
                                                    .size(px(30.))
                                                    .rounded(px(15.))
                                                    .tooltip("中断当前生成")
                                                    .icon(IconName::Square)
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.cancel_current_turn(cx);
                                                    }))
                                            } else {
                                                Button::new("send-prompt-btn")
                                                    .small()
                                                    .primary()
                                                    .ml_1()
                                                    .size(px(30.))
                                                    .rounded(px(15.))
                                                    .disabled(!has_draft)
                                                    .tooltip("发送消息 (Enter · Shift+Enter 换行)")
                                                    .icon(IconName::ArrowUp)
                                                    .on_click(cx.listener(|this, _, window, cx| {
                                                        this.submit_prompt(window, cx);
                                                    }))
                                            }),
                                    ),
                            ),
                    )
    }
}

fn localized_options(available: &[SelectOption], labels: Vec<SelectOption>) -> Vec<SelectOption> {
    if available.is_empty() {
        return labels;
    }
    available
        .iter()
        .map(|option| {
            labels
                .iter()
                .find(|label| label.value == option.value)
                .unwrap_or(option)
                .clone()
        })
        .collect()
}

fn option_label(options: &[SelectOption], value: &str, native: &str) -> String {
    options
        .iter()
        .find(|o| o.value == value)
        .map(|o| o.name.clone())
        .unwrap_or_else(|| if value.is_empty() { native } else { value }.to_owned())
}

