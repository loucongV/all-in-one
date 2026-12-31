mod attachments;
pub(crate) mod controls;
mod popups;

use aio_agent::{AgentKind, ConfigKey, SelectOption, SlashCommandInfo};
use aio_workbench::{SessionStatus, SessionViewSnapshot, WikiAiTaskKind};
use gpui::{
    Anchor, Animation, AnimationExt as _, Context, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, div, prelude::FluentBuilder as _, px,
    relative,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::Textarea;
use gpui_component::{Disableable as _, Sizable as _};

use super::timeline::TimelineSlot;
use crate::app_view::AioApp;
use crate::theme::{
    ACCENT_AMBER, ACCENT_AMBER_BG, ACCENT_AMBER_BORDER, ACCENT_BLUE, ACCENT_BLUE_BG,
    ACCENT_BLUE_BORDER, ACCENT_BLUE_TEXT, ACCENT_GREEN, ACCENT_RED, BG_ACTIVE, BG_HOVER, BG_INPUT,
    BORDER_STRONG, BORDER_SUBTLE, IconName, RADIUS_MD, RADIUS_SM, TEXT_MUTED, TEXT_PRIMARY,
    TEXT_SECONDARY, c, format_pct_int, format_tokens, icon, status_color,
    text_micro, tip,
};
use crate::ui::{control_inset_shadow, count_pill, toolbar_group_divider};
use controls::{
    OptionPickerSpec, composer_card_shell, render_agent_switcher_popover,
    render_busy_split_submit_button, render_config_option_popover, render_plus_actions_popover,
    render_role_switcher_popover,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ComposerContext {
    Standard,
    Wiki {
        mode: Option<WikiAiTaskKind>,
        raw_count: usize,
    },
}

impl AioApp {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn render_composer_area(
        &self,
        slot: TimelineSlot,
        snap: &SessionViewSnapshot,
        is_running: bool,
        running_status_text: Option<String>,
        slash_suggestions: Vec<SlashCommandInfo>,
        composer_ctx: ComposerContext,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let prefix = slot.id_prefix();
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

        let input_entity = self.composer_input_for(slot);
        let has_text_draft = input_entity
            .read(cx)
            .text()
            .chunks()
            .any(|chunk| !chunk.trim().is_empty());
        let (is_wiki_domain, wiki_mode, wiki_raw_count) = match composer_ctx {
            ComposerContext::Standard => (false, None, 0),
            ComposerContext::Wiki { mode, raw_count } => (true, mode, raw_count),
        };
        let has_draft = has_text_draft
            || !self.pending_images_for(slot).is_empty()
            || !self.pending_code_refs_for(slot).is_empty()
            || !self.pending_vault_refs_for(slot).is_empty()
            || !self.pending_context_refs_for(slot).is_empty()
            || wiki_mode.is_some();

        let slash_sel = self.slash_selection_for(slot);
        let slash_active_idx = slash_sel.clamped(slash_suggestions.len());
        let at_suggestions = if slash_suggestions.is_empty() {
            self.current_at_mentions_for(slot, cx)
        } else {
            Vec::new()
        };
        let at_active_idx = slash_sel.clamped(at_suggestions.len());

        let weak_app = cx.entity().downgrade();
        let cur_agent = snap.record.agent_kind;
        let agent_choices: Vec<(AgentKind, bool)> = AgentKind::ALL
            .into_iter()
            .map(|k| (k, self.service.is_agent_enabled(k)))
            .collect();
        let cur_model_val = model_raw.unwrap_or_default();
        let mode_is_full_access = Some(mode_raw.as_str()) == full_access_mode;
        let show_role_switcher = slot == TimelineSlot::Main
            && !is_wiki_domain
            && !aio_workbench::is_internal_project_id(&snap.record.project_id);
        let available_roles = if show_role_switcher {
            self.service
                .list_roles_for_project(Some(&snap.record.project_id))
        } else {
            Vec::new()
        };
        let active_role = snap
            .record
            .role_id
            .as_deref()
            .and_then(|rid| available_roles.iter().find(|r| r.meta.id == rid))
            .cloned();

        div()
            .w_full()
            .when(compact, |d| d.px_3().pt_1p5().pb_3())
            .when(!compact, |d| d.px_6().pt_1p5().pb_4())
            .flex()
            .flex_col()
            .items_center()
            .gap_1p5()
            .when(!slash_suggestions.is_empty(), |d| {
                d.child(self.render_slash_suggestions_popup(
                    slot,
                    slash_suggestions,
                    slash_active_idx,
                    provider.commands(),
                    cx,
                ))
            })
            .when(!at_suggestions.is_empty(), |d| {
                d.child(self.render_at_mentions_popup(slot, at_suggestions, at_active_idx, cx))
            })
            .when_some(running_status_text, |d, status_text| {
                let is_waiting = snap.record.status == SessionStatus::WaitingPermission;
                let dot_color = status_color(snap.record.status);
                let (pill_bg, pill_border, label_color) = if is_waiting {
                    (ACCENT_AMBER_BG, ACCENT_AMBER_BORDER, ACCENT_AMBER)
                } else {
                    (ACCENT_BLUE_BG, ACCENT_BLUE_BORDER, ACCENT_BLUE_TEXT)
                };
                d.child(
                    div()
                        .w_full()
                        .min_w_0()
                        .max_w(gpui::rems(crate::theme::PROSE_MAX_WIDTH_REMS))
                        .px_0p5()
                        .flex()
                        .items_center()
                        .child(
                            div()
                                .max_w_full()
                                .min_w_0()
                                .h(px(24.0))
                                .px_2p5()
                                .rounded(px(RADIUS_MD))
                                .bg(c(pill_bg))
                                .border_1()
                                .border_color(c(pill_border))
                                .shadow(control_inset_shadow())
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .relative()
                                        .flex_shrink_0()
                                        .size(px(10.0))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .child(
                                            div()
                                                .absolute()
                                                .inset_0()
                                                .rounded_full()
                                                .bg(dot_color)
                                                .with_animation(
                                                    SharedString::from(format!(
                                                        "{prefix}-running-halo"
                                                    )),
                                                    Animation::new(
                                                        std::time::Duration::from_millis(1400),
                                                    )
                                                    .repeat()
                                                    .with_easing(|t| {
                                                        0.5 - 0.5
                                                            * (t * std::f32::consts::TAU).cos()
                                                    }),
                                                    |el, delta| el.opacity(0.14 + 0.28 * delta),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .size(px(5.5))
                                                .rounded_full()
                                                .bg(dot_color),
                                        ),
                                )
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(text_micro())
                                        .font_weight(gpui::FontWeight::MEDIUM)
                                        .text_color(c(label_color))
                                        .child(status_text),
                                ),
                        ),
                )
            })
            .when(!snap.queued_prompts.is_empty(), |d| {
                d.child(self.render_queued_prompts_bar(
                    slot,
                    snap,
                    is_running,
                    supports_live_steer,
                    cx,
                ))
            })
            .when(!is_wiki_domain, |d| {
                d.child(self.render_composer_telemetry_bar(slot, snap, &model_label, compact, cx))
            })
            .child(
                composer_card_shell()
                    .max_w(gpui::rems(crate::theme::PROSE_MAX_WIDTH_REMS))
                    .when(compact, |c| c.px_3().pt_2p5().pb_2())
                    .when(!compact, |c| c.px_4().pt_3().pb_2p5())
                    .children(self.render_pending_attachment_rows(slot, cx))
                    .child(
                        div()
                            .w_full()
                            .min_h(px(46.0))
                            .text_size(crate::theme::text_body())
                            .child(Textarea::new(input_entity).appearance(false)),
                    )
                    .when(is_wiki_domain, |card| {
                        card.child(self.render_wiki_mode_pills(wiki_mode, wiki_raw_count, cx))
                    })
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_1p5()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_1()
                                    .child(
                                        div()
                                            .min_w_0()
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .child(render_plus_actions_popover(
                                                slot,
                                                compact,
                                                weak_app.clone(),
                                            ))
                                            .child(render_agent_switcher_popover(
                                                slot,
                                                cur_agent,
                                                agent_choices,
                                                is_running,
                                                compact,
                                                weak_app.clone(),
                                            ))
                                            .when(show_role_switcher, |row| {
                                                row.child(render_role_switcher_popover(
                                                    slot,
                                                    active_role.as_ref(),
                                                    available_roles,
                                                    compact,
                                                    weak_app.clone(),
                                                ))
                                            })
                                            .child(render_config_option_popover(
                                                slot,
                                                ConfigKey::Mode,
                                                OptionPickerSpec {
                                                    popover_id: SharedString::from(format!(
                                                        "{prefix}-composer-mode-popover"
                                                    )),
                                                    trigger_id: SharedString::from(format!(
                                                        "{prefix}-composer-mode-trigger"
                                                    )),
                                                    option_id_prefix: SharedString::from(format!(
                                                        "{prefix}-mode-opt"
                                                    )),
                                                    anchor: Anchor::BottomLeft,
                                                    tooltip: "选择执行权限模式",
                                                    header: "执行权限模式",
                                                    current_value: mode_raw,
                                                    trigger_label: mode_label,
                                                    trigger_color: if mode_is_full_access {
                                                        ACCENT_AMBER
                                                    } else {
                                                        TEXT_SECONDARY
                                                    },
                                                    trigger_max_width: compact.then_some(92.0),
                                                    show_chevron: true,
                                                    compact,
                                                    panel_width: 296.0,
                                                    scrollable_id: None,
                                                    empty_placeholder: None,
                                                    danger_value: full_access_mode,
                                                    fallback_value_as_desc: false,
                                                    options: mode_options,
                                                },
                                                weak_app.clone(),
                                            )),
                                    )
                                    .child(
                                        div()
                                            .min_w_0()
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .child(render_config_option_popover(
                                                slot,
                                                ConfigKey::Model,
                                                OptionPickerSpec {
                                                    popover_id: SharedString::from(format!(
                                                        "{prefix}-composer-model-popover"
                                                    )),
                                                    trigger_id: SharedString::from(format!(
                                                        "{prefix}-composer-model-trigger"
                                                    )),
                                                    option_id_prefix: SharedString::from(format!(
                                                        "{prefix}-model-opt"
                                                    )),
                                                    anchor: Anchor::BottomRight,
                                                    tooltip: "选择模型",
                                                    header: "选择模型",
                                                    current_value: cur_model_val,
                                                    trigger_label: model_label,
                                                    trigger_color: TEXT_PRIMARY,
                                                    trigger_max_width: Some(if compact {
                                                        116.0
                                                    } else {
                                                        180.0
                                                    }),
                                                    show_chevron: true,
                                                    compact,
                                                    panel_width: 284.0,
                                                    scrollable_id: Some(SharedString::from(
                                                        format!("{prefix}-model-popover-scroll"),
                                                    )),
                                                    empty_placeholder: Some("正在获取可用模型..."),
                                                    danger_value: None,
                                                    fallback_value_as_desc: true,
                                                    options: model_options,
                                                },
                                                weak_app.clone(),
                                            ))
                                            // Claude Code has no reasoning-effort knob.
                                            .when(!thought_options.is_empty(), |d| {
                                                d.child(render_config_option_popover(
                                                    slot,
                                                    ConfigKey::ThoughtLevel,
                                                    OptionPickerSpec {
                                                        popover_id: SharedString::from(format!(
                                                            "{prefix}-composer-thought-popover"
                                                        )),
                                                        trigger_id: SharedString::from(format!(
                                                            "{prefix}-composer-thought-trigger"
                                                        )),
                                                        option_id_prefix: SharedString::from(format!(
                                                            "{prefix}-thought-opt"
                                                        )),
                                                        anchor: Anchor::BottomRight,
                                                        tooltip: "选择思考深度",
                                                        header: "思考深度",
                                                        current_value: thought_raw,
                                                        trigger_label: thought_label,
                                                        trigger_color: TEXT_SECONDARY,
                                                        trigger_max_width: compact.then_some(56.0),
                                                        show_chevron: false,
                                                        compact,
                                                        panel_width: 212.0,
                                                        scrollable_id: None,
                                                        empty_placeholder: None,
                                                        danger_value: None,
                                                        fallback_value_as_desc: false,
                                                        options: thought_options,
                                                    },
                                                    weak_app.clone(),
                                                ))
                                            }),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .when(is_running && has_draft, |d| {
                                        d.child(render_busy_split_submit_button(
                                            slot,
                                            self.busy_submit_delivery,
                                            supports_live_steer,
                                            compact,
                                            weak_app.clone(),
                                            cx,
                                        ))
                                    })
                                    .child(if is_running {
                                        let btn_sz = if compact { 28.0 } else { 30.0 };
                                        Button::new(SharedString::from(format!(
                                            "{prefix}-cancel-turn-btn"
                                        )))
                                        .danger()
                                        .small()
                                        .size(px(btn_sz))
                                        .rounded(px(crate::theme::RADIUS_MD))
                                        .tooltip("中断当前生成")
                                        .icon(IconName::Square)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.cancel_turn_for(slot, cx);
                                        }))
                                    } else {
                                        let btn = Button::new(SharedString::from(format!(
                                            "{prefix}-send-prompt-btn"
                                        )))
                                        .small()
                                        .primary()
                                        .h(px(if compact { 28.0 } else { 30.0 }))
                                        .rounded(px(crate::theme::RADIUS_MD))
                                        .disabled(!has_draft)
                                        .tooltip("发送消息 (Enter · Shift+Enter 换行)")
                                        .icon(IconName::ArrowUp)
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.submit_prompt_for(
                                                slot,
                                                aio_workbench::PromptDelivery::QueueIfBusy,
                                                window,
                                                cx,
                                            );
                                        }));
                                        if compact {
                                            btn.w(px(28.0)).px_0()
                                        } else {
                                            btn.px_3().label("发送")
                                        }
                                    }),
                            ),
                    ),
            )
    }

    fn render_wiki_mode_pills(
        &self,
        wiki_mode: Option<WikiAiTaskKind>,
        wiki_raw_count: usize,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let ingest_active = wiki_mode == Some(WikiAiTaskKind::Ingest);
        let lint_active = wiki_mode == Some(WikiAiTaskKind::Lint);
        let pill_chip = |id: &'static str,
                         ic: IconName,
                         label: &'static str,
                         badge_count: usize,
                         active: bool,
                         tooltip_text: &'static str,
                         kind: WikiAiTaskKind,
                         cx: &mut Context<Self>| {
            let icon_color = if active {
                ACCENT_BLUE
            } else if badge_count > 0 {
                ACCENT_AMBER
            } else {
                TEXT_MUTED
            };
            div()
                .id(id)
                .h(px(26.0))
                .px_2p5()
                .rounded(px(RADIUS_MD))
                .cursor_pointer()
                .border_1()
                .bg(if active { c(ACCENT_BLUE_BG) } else { c(BG_INPUT) })
                .border_color(if active {
                    c(ACCENT_BLUE_BORDER)
                } else {
                    c(BORDER_SUBTLE)
                })
                .shadow(control_inset_shadow())
                .when(!active, |d| {
                    d.hover(|s| {
                        s.bg(c(BG_HOVER))
                            .border_color(c(BORDER_STRONG))
                            .text_color(c(TEXT_PRIMARY))
                    })
                })
                .tooltip(tip(tooltip_text))
                .flex()
                .items_center()
                .gap_1p5()
                .text_size(crate::theme::text_caption())
                .font_weight(if active {
                    gpui::FontWeight::MEDIUM
                } else {
                    gpui::FontWeight::NORMAL
                })
                .text_color(if active {
                    c(ACCENT_BLUE_TEXT)
                } else {
                    c(TEXT_SECONDARY)
                })
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.toggle_wiki_composer_mode(kind, window, cx);
                }))
                .child(icon(ic, 12.5).flex_shrink_0().text_color(c(icon_color)))
                .child(label)
                .when(badge_count > 0, |d| {
                    d.child(count_pill(badge_count, active))
                })
        };
        div()
            .w_full()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_1p5()
            .child(pill_chip(
                "wiki-mode-pill-ingest",
                IconName::Sparkles,
                "整理收件箱",
                wiki_raw_count,
                ingest_active,
                "选中后按 Enter 或发送按钮，整理 raw/ 中的未归档素材到 wiki/ 专题页",
                WikiAiTaskKind::Ingest,
                cx,
            ))
            .child(pill_chip(
                "wiki-mode-pill-lint",
                IconName::ShieldCheck,
                "知识库体检",
                0,
                lint_active,
                "选中后按 Enter 或发送按钮，检查矛盾、过期、重复、孤儿页与断链",
                WikiAiTaskKind::Lint,
                cx,
            ))
    }

    /// Compact single-line telemetry bar rendered right above the Agent composer so context
    /// window usage and the active model's account quota are readable at a glance without
    /// visual clutter. Cumulative token counts and secondary quota groups live in hover tooltips.
    fn render_composer_telemetry_bar(
        &self,
        slot: TimelineSlot,
        snap: &SessionViewSnapshot,
        active_model: &str,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let prefix = slot.id_prefix();
        let ctx_used = snap.record.context_used;
        let ctx_size = snap.record.context_size;
        let in_tok = snap.record.total_input_tokens;
        let out_tok = snap.record.total_output_tokens;
        let cache_tok = snap.record.total_cached_tokens;
        let ctx_ratio = if ctx_size > 0 {
            (ctx_used as f64 / ctx_size as f64).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let ctx_bar_color = if ctx_ratio > 0.85 {
            ACCENT_RED
        } else if ctx_ratio > 0.7 {
            ACCENT_AMBER
        } else {
            ACCENT_BLUE
        };
        let ctx_pct_text = if ctx_size > 0 {
            format!("{}%", (ctx_ratio * 100.0).round() as u32)
        } else {
            "--".to_owned()
        };
        let ctx_detail_text = (!compact && ctx_size > 0).then(|| {
            format!("{} / {}", format_tokens(ctx_used), format_tokens(ctx_size))
        });

        let ctx_tooltip = {
            let mut parts = Vec::new();
            if ctx_size > 0 {
                parts.push(format!(
                    "上下文 {} / {} ({})",
                    format_tokens(ctx_used),
                    format_tokens(ctx_size),
                    ctx_pct_text
                ));
            }
            if in_tok > 0 || out_tok > 0 {
                let mut tok = format!(
                    "累计输入 {} · 输出 {}",
                    format_tokens(in_tok),
                    format_tokens(out_tok)
                );
                if cache_tok > 0 {
                    tok.push_str(&format!(" · 缓存 {}", format_tokens(cache_tok)));
                }
                parts.push(tok);
            }
            if parts.is_empty() {
                SharedString::from("当前会话上下文占用（点击查看用量详情）")
            } else {
                SharedString::from(parts.join("\n"))
            }
        };

        let (cur_kind, cur_project) = self.scope_for(slot);
        let quota_state = self
            .service
            .quota_state_for_scope(cur_kind, cur_project.as_deref());
        let has_speed = snap.generation_speed.tokens_per_sec.is_some();
        let has_right_quota = quota_state
            .snapshot
            .as_ref()
            .is_some_and(|q| !q.groups.is_empty())
            || quota_state.probing;

        div()
            .w_full()
            .min_w_0()
            .max_w(gpui::rems(crate::theme::PROSE_MAX_WIDTH_REMS))
            .px_0p5()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .text_size(text_micro())
            .child(
                // Left recessed capsule: context window usage & token meter
                div()
                    .id(SharedString::from(format!("{prefix}-telemetry-ctx")))
                    .min_w_0()
                    .h(px(24.0))
                    .px_2p5()
                    .rounded(px(RADIUS_MD))
                    .bg(c(BG_INPUT))
                    .border_1()
                    .border_color(c(BORDER_SUBTLE))
                    .shadow(control_inset_shadow())
                    .cursor_pointer()
                    .hover(|s| s.bg(c(BG_HOVER)).border_color(c(BORDER_STRONG)))
                    .flex()
                    .items_center()
                    .gap_2()
                    .tooltip(move |window, cx| {
                        gpui_component::tooltip::Tooltip::new(ctx_tooltip.clone()).build(window, cx)
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.open_usage_modal_for(slot, cx);
                    }))
                    .child(
                        div()
                            .w(px(32.0))
                            .h(px(4.0))
                            .flex_shrink_0()
                            .rounded_full()
                            .bg(c(BG_ACTIVE))
                            .overflow_hidden()
                            .child(
                                div()
                                    .h_full()
                                    .w(relative(ctx_ratio as f32))
                                    .rounded_full()
                                    .bg(c(ctx_bar_color)),
                            ),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(
                                div()
                                    .text_color(c(TEXT_MUTED))
                                    .whitespace_nowrap()
                                    .child("上下文"),
                            )
                            .child(
                                div()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(if ctx_ratio > 0.7 {
                                        c(ctx_bar_color)
                                    } else {
                                        c(TEXT_PRIMARY)
                                    })
                                    .whitespace_nowrap()
                                    .child(ctx_pct_text),
                            ),
                    )
                    .when_some(ctx_detail_text, |d, detail| {
                        d.child(div().w_px().h(px(10.0)).flex_shrink_0().bg(c(BORDER_SUBTLE)))
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_color(c(TEXT_MUTED))
                                    .child(detail),
                            )
                    }),
            )
            .when(has_speed || has_right_quota, |bar| {
                bar.child(
                    // Right recessed instrument capsule: generation speed | account quota
                    div()
                        .flex_shrink_0()
                        .h(px(24.0))
                        .p(px(2.0))
                        .rounded(px(RADIUS_MD))
                        .bg(c(BG_INPUT))
                        .border_1()
                        .border_color(c(BORDER_SUBTLE))
                        .shadow(control_inset_shadow())
                        .flex()
                        .items_center()
                        .gap(px(2.0))
                        .when_some(snap.generation_speed.tokens_per_sec, |row, tps| {
                            let is_live = matches!(
                                snap.record.status,
                                SessionStatus::Running | SessionStatus::WaitingPermission
                            );
                            let speed_tip = if snap.generation_speed.exact {
                                "本轮实际 Token 生成速度（含思考与输出，不含工具执行耗时）"
                            } else {
                                "实时流式估算速度（本轮结束后按实际 Token 校准）"
                            };
                            row.child(
                                div()
                                    .id(SharedString::from(format!("{prefix}-telemetry-speed")))
                                    .h(px(18.0))
                                    .px_1p5()
                                    .rounded(px(RADIUS_SM - 1.0))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(c(BG_HOVER)).text_color(c(TEXT_PRIMARY)))
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .tooltip(tip(speed_tip))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.open_usage_modal_for(slot, cx);
                                    }))
                                    .child(icon(IconName::Zap, 11.5).text_color(c(if is_live {
                                        ACCENT_BLUE
                                    } else {
                                        TEXT_MUTED
                                    })))
                                    .child(
                                        div()
                                            .font_weight(if is_live {
                                                gpui::FontWeight::MEDIUM
                                            } else {
                                                gpui::FontWeight::NORMAL
                                            })
                                            .text_color(c(if is_live {
                                                TEXT_PRIMARY
                                            } else {
                                                TEXT_SECONDARY
                                            }))
                                            .whitespace_nowrap()
                                            .child(crate::theme::format_tok_per_sec(tps)),
                                    ),
                            )
                            .when(has_right_quota, |r| r.child(toolbar_group_divider()))
                        })
                        .when(has_right_quota, |row| {
                            row.child(self.render_quota_pill_group(
                                slot,
                                &quota_state,
                                active_model,
                                prefix,
                                cx,
                            ))
                        }),
                )
            })
    }

    /// Reusable concise account-quota segment backed by the unified `(AgentKind, ExecutionEnv)`
    /// Quota store shared by Main Agent, Bot, and Usage modal.
    pub(crate) fn render_quota_pill_group(
        &self,
        slot: TimelineSlot,
        quota_state: &aio_workbench::QuotaState,
        active_model: &str,
        id_prefix: &'static str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let (quota_group_label, quota_buckets, quota_tooltip) = summarize_active_quota(
            quota_state.snapshot.as_ref(),
            active_model,
            quota_state.poll_interval_secs,
        );
        let has_quota = !quota_buckets.is_empty();
        let worst_rem = quota_buckets
            .iter()
            .map(|(_, rem)| *rem)
            .fold(1.0_f64, f64::min);
        let health_dot_col = if worst_rem < 0.15 {
            ACCENT_RED
        } else if worst_rem < 0.35 {
            ACCENT_AMBER
        } else {
            ACCENT_GREEN
        };

        div()
            .flex_shrink_0()
            .flex()
            .items_center()
            .text_size(text_micro())
            .when(has_quota, |row| {
                let tip_str = quota_tooltip.clone();
                row.child(
                    div()
                        .id(SharedString::from(format!("{id_prefix}-telemetry-quota")))
                        .h(px(18.0))
                        .px_1p5()
                        .rounded(px(RADIUS_SM - 1.0))
                        .cursor_pointer()
                        .hover(|s| s.bg(c(BG_HOVER)))
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .tooltip(move |window, cx| {
                            gpui_component::tooltip::Tooltip::new(tip_str.clone()).build(window, cx)
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.open_usage_modal_for(slot, cx);
                        }))
                        .child(
                            div()
                                .flex_shrink_0()
                                .size(px(5.0))
                                .rounded_full()
                                .bg(c(health_dot_col)),
                        )
                        .when_some(quota_group_label, |d, grp| {
                            d.child(
                                div()
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(c(TEXT_SECONDARY))
                                    .whitespace_nowrap()
                                    .child(grp),
                            )
                        })
                        .children(quota_buckets.into_iter().enumerate().map(
                            |(i, (window_lbl, rem))| {
                                let alert_col = if rem < 0.15 {
                                    Some(ACCENT_RED)
                                } else if rem < 0.35 {
                                    Some(ACCENT_AMBER)
                                } else {
                                    None
                                };
                                div()
                                    .id(SharedString::from(format!("{id_prefix}-quota-pill-{i}")))
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .whitespace_nowrap()
                                    .when(i > 0, |d| {
                                        d.child(
                                            div()
                                                .w_px()
                                                .h(px(9.0))
                                                .mx_0p5()
                                                .bg(c(BORDER_SUBTLE)),
                                        )
                                    })
                                    .child(div().text_color(c(TEXT_MUTED)).child(window_lbl))
                                    .child(
                                        div()
                                            .font_weight(gpui::FontWeight::SEMIBOLD)
                                            .text_color(c(alert_col.unwrap_or(TEXT_PRIMARY)))
                                            .child(format_pct_int(rem)),
                                    )
                            },
                        )),
                )
            })
            .when(!has_quota && quota_state.probing, |row| {
                row.child(
                    div()
                        .h(px(18.0))
                        .px_1p5()
                        .flex()
                        .items_center()
                        .text_color(c(TEXT_MUTED))
                        .whitespace_nowrap()
                        .child("配额探测中…"),
                )
            })
    }
}

fn short_quota_group_name(raw: &str) -> String {
    let lower = raw.to_ascii_lowercase();
    if lower.contains("gemini") {
        "Gemini".to_owned()
    } else if lower.contains("claude") && lower.contains("gpt") {
        "Claude/GPT".to_owned()
    } else if lower.contains("claude") {
        "Claude".to_owned()
    } else if lower.contains("gpt") {
        "GPT".to_owned()
    } else if lower.contains("codex") {
        "Codex".to_owned()
    } else if lower.contains("kimi") {
        "Kimi".to_owned()
    } else {
        raw.trim().to_owned()
    }
}

fn short_quota_window_name(raw: &str) -> (u8, String) {
    let trimmed = raw.trim();
    let lower = trimmed.to_ascii_lowercase();
    if lower.contains("5h")
        || lower.contains("5-hour")
        || lower.contains("5 hour")
        || trimmed.contains("5 小时")
        || trimmed.contains("5小时")
    {
        (0, "5h".to_owned())
    } else if lower.contains("day")
        || lower == "1d"
        || lower.contains("daily")
        || trimmed == "1 天"
        || trimmed == "每日"
    {
        (1, "日".to_owned())
    } else if lower.contains("week")
        || lower == "7d"
        || lower.contains("7-day")
        || trimmed.contains("7 天")
        || trimmed.contains("7天")
        || trimmed.contains("每周")
    {
        (2, "周".to_owned())
    } else if trimmed == "月度总计" {
        (3, "月".to_owned())
    } else if trimmed == "月度代码" {
        (4, "月代码".to_owned())
    } else if lower.contains("month") || lower == "30d" || trimmed.contains("30 天") {
        (3, "月".to_owned())
    } else {
        (5, trimmed.to_owned())
    }
}

fn summarize_active_quota(
    quota: Option<&aio_agent::QuotaSnapshot>,
    active_model: &str,
    poll_interval_secs: u64,
) -> (Option<String>, Vec<(String, f64)>, SharedString) {
    let Some(q) = quota else {
        return (None, Vec::new(), SharedString::from("点击查看完整配额"));
    };
    if q.groups.is_empty() {
        return (None, Vec::new(), SharedString::from("点击查看完整配额"));
    }

    let model_lower = active_model.to_ascii_lowercase();
    let wants_claude_or_gpt = model_lower.contains("claude")
        || model_lower.contains("gpt")
        || model_lower.contains("o1")
        || model_lower.contains("o3")
        || model_lower.contains("o4");
    let wants_gemini = model_lower.contains("gemini")
        || model_lower.contains("neon")
        || model_lower.contains("carbon")
        || model_lower.contains("helium")
        || model_lower.contains("hydrogen");

    let selected = q
        .groups
        .iter()
        .find(|g| {
            let gl = g.name.to_ascii_lowercase();
            (wants_claude_or_gpt && (gl.contains("claude") || gl.contains("gpt")))
                || (wants_gemini && gl.contains("gemini"))
        })
        .unwrap_or(&q.groups[0]);

    let group_label = (q.groups.len() > 1).then(|| short_quota_group_name(&selected.name));

    let mut buckets: Vec<(u8, String, f64)> = selected
        .buckets
        .iter()
        .map(|b| {
            let (order, lbl) = short_quota_window_name(&b.window);
            (order, lbl, b.remaining_fraction)
        })
        .collect();
    buckets.sort_by_key(|(order, _, _)| *order);
    let display_buckets: Vec<(String, f64)> = buckets
        .into_iter()
        .take(2)
        .map(|(_, lbl, rem)| (lbl, rem))
        .collect();

    let mut tip_lines = Vec::new();
    for g in &q.groups {
        let mut g_buckets: Vec<(u8, String, f64)> = g
            .buckets
            .iter()
            .map(|b| {
                let (order, lbl) = short_quota_window_name(&b.window);
                (order, lbl, b.remaining_fraction)
            })
            .collect();
        g_buckets.sort_by_key(|(order, _, _)| *order);
        let summary = g_buckets
            .into_iter()
            .map(|(_, lbl, rem)| format!("{lbl} {}", format_pct_int(rem)))
            .collect::<Vec<_>>()
            .join(" · ");
        if !summary.is_empty() {
            tip_lines.push(format!("{}：{summary}", short_quota_group_name(&g.name)));
        }
    }
    let mins = (poll_interval_secs / 60).max(1);
    let updated = format_quota_time(&q.fetched_at);
    tip_lines.push(format!("更新于 {updated} · 每 {mins} 分钟自动轮询 · 点击查看详情"));

    (
        group_label,
        display_buckets,
        SharedString::from(tip_lines.join("\n")),
    )
}

pub(crate) fn format_quota_time(raw: &str) -> String {
    if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(raw) {
        return dt
            .with_timezone(&chrono::Local)
            .format("%H:%M:%S")
            .to_string();
    }
    raw.to_owned()
}

pub(crate) fn localized_options(
    available: &[SelectOption],
    labels: Vec<SelectOption>,
) -> Vec<SelectOption> {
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

pub(crate) fn option_label(options: &[SelectOption], value: &str, native: &str) -> String {
    options
        .iter()
        .find(|o| o.value == value)
        .map(|o| o.name.clone())
        .unwrap_or_else(|| if value.is_empty() { native } else { value }.to_owned())
}
