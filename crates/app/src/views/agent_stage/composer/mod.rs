mod attachments;
mod controls;
mod popups;

use aio_agent::{AgentKind, ConfigKey, SelectOption, SlashCommandInfo};
use aio_workbench::{SessionStatus, SessionViewSnapshot, WikiAiTaskKind};
use gpui::{
    Anchor, BoxShadow, Context, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, div, hsla, point, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::Textarea;
use gpui_component::{Disableable as _, Sizable as _};

use crate::app_view::AioApp;
use crate::theme::{
    ACCENT_AMBER, ACCENT_BLUE, ACCENT_BLUE_BG, BG_CARD, BG_HOVER, BG_PANEL, BORDER_STRONG,
    BORDER_SUBTLE, IconName, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, c, icon, status_color, tip,
};
use controls::{
    ConfigPopoverSpec, render_agent_switcher_popover, render_config_option_popover,
    render_plus_actions_popover,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ComposerContext {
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
        snap: &SessionViewSnapshot,
        is_running: bool,
        running_status_text: Option<String>,
        slash_suggestions: Vec<SlashCommandInfo>,
        composer_ctx: ComposerContext,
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
        let (is_wiki_domain, wiki_mode, wiki_raw_count) = match composer_ctx {
            ComposerContext::Standard => (false, None, 0),
            ComposerContext::Wiki { mode, raw_count } => (true, mode, raw_count),
        };
        let has_draft = !draft.trim().is_empty()
            || !self.pending_images.is_empty()
            || !self.pending_code_refs.is_empty()
            || !self.pending_vault_refs.is_empty()
            || !self.pending_context_refs.is_empty()
            || wiki_mode.is_some();

        let slash_active_idx = self.slash_selection.clamped(slash_suggestions.len());
        let at_suggestions = if slash_suggestions.is_empty() {
            self.current_at_mentions(cx)
        } else {
            Vec::new()
        };
        let at_active_idx = self.slash_selection.clamped(at_suggestions.len());

        let weak_app = cx.entity().downgrade();
        let cur_agent = snap.record.agent_kind;
        let agent_settings = self.service.agent_settings();
        let agent_choices: Vec<(AgentKind, bool)> = AgentKind::ALL
            .into_iter()
            .map(|k| (k, agent_settings.is_enabled(k)))
            .collect();
        let cur_model_val = model_raw.unwrap_or_default();
        let mode_is_full_access = Some(mode_raw.as_str()) == full_access_mode;

        div()
            .w_full()
            .when(compact, |d| d.px_3().pt_1p5().pb_3())
            .when(!compact, |d| d.px_5().pt_2().pb_4())
            .flex()
            .flex_col()
            .items_center()
            .gap_2()
            .when(!slash_suggestions.is_empty(), |d| {
                d.child(self.render_slash_suggestions_popup(
                    slash_suggestions,
                    slash_active_idx,
                    provider.commands(),
                    cx,
                ))
            })
            .when(!at_suggestions.is_empty(), |d| {
                d.child(self.render_at_mentions_popup(at_suggestions, at_active_idx, cx))
            })
            .when_some(running_status_text, |d, status_text| {
                let is_waiting = snap.record.status == SessionStatus::WaitingPermission;
                d.child(
                    div()
                        .w_full()
                        .min_w_0()
                        .max_w(gpui::rems(56.0))
                        .px_1p5()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .flex_shrink_0()
                                .w(px(6.0))
                                .h(px(6.0))
                                .rounded_full()
                                .bg(status_color(snap.record.status)),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(crate::theme::fs(11.5))
                                .text_color(c(if is_waiting {
                                    ACCENT_AMBER
                                } else {
                                    TEXT_SECONDARY
                                }))
                                .child(status_text),
                        ),
                )
            })
            .when(!snap.queued_prompts.is_empty(), |d| {
                d.child(self.render_queued_prompts_bar(snap, is_running, supports_live_steer, cx))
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
                    .children(self.render_pending_attachment_rows(cx))
                    .child(
                        div()
                            .w_full()
                            .min_h(px(44.0))
                            .child(Textarea::new(&self.composer).appearance(false)),
                    )
                    .when(is_wiki_domain, |card| {
                        card.child(self.render_wiki_mode_pills(wiki_mode, wiki_raw_count, cx))
                    })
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
                                    .child(render_plus_actions_popover(weak_app.clone()))
                                    .child(render_agent_switcher_popover(
                                        cur_agent,
                                        agent_choices,
                                        is_running,
                                        weak_app.clone(),
                                    ))
                                    .child(render_config_option_popover(
                                        ConfigPopoverSpec {
                                            popover_id: "composer-mode-popover",
                                            trigger_id: "composer-mode-trigger",
                                            option_id_prefix: "mode-opt",
                                            anchor: Anchor::BottomLeft,
                                            tooltip: "选择执行权限模式",
                                            header: "执行权限模式",
                                            config_key: ConfigKey::Mode,
                                            current_value: mode_raw,
                                            trigger_label: mode_label,
                                            trigger_color: if mode_is_full_access {
                                                ACCENT_AMBER
                                            } else {
                                                TEXT_SECONDARY
                                            },
                                            trigger_max_width: None,
                                            show_chevron: true,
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
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .child(render_config_option_popover(
                                        ConfigPopoverSpec {
                                            popover_id: "composer-model-popover",
                                            trigger_id: "composer-model-trigger",
                                            option_id_prefix: "model-opt",
                                            anchor: Anchor::BottomRight,
                                            tooltip: "选择模型",
                                            header: "选择模型",
                                            config_key: ConfigKey::Model,
                                            current_value: cur_model_val,
                                            trigger_label: model_label,
                                            trigger_color: TEXT_PRIMARY,
                                            trigger_max_width: Some(180.0),
                                            show_chevron: true,
                                            panel_width: 284.0,
                                            scrollable_id: Some("model-popover-scroll"),
                                            empty_placeholder: Some("正在获取可用模型..."),
                                            danger_value: None,
                                            fallback_value_as_desc: true,
                                            options: model_options,
                                        },
                                        weak_app.clone(),
                                    ))
                                    .child(render_config_option_popover(
                                        ConfigPopoverSpec {
                                            popover_id: "composer-thought-popover",
                                            trigger_id: "composer-thought-trigger",
                                            option_id_prefix: "thought-opt",
                                            anchor: Anchor::BottomRight,
                                            tooltip: "选择思考深度",
                                            header: "思考深度",
                                            config_key: ConfigKey::ThoughtLevel,
                                            current_value: thought_raw,
                                            trigger_label: thought_label,
                                            trigger_color: TEXT_MUTED,
                                            trigger_max_width: None,
                                            show_chevron: false,
                                            panel_width: 212.0,
                                            scrollable_id: None,
                                            empty_placeholder: None,
                                            danger_value: None,
                                            fallback_value_as_desc: false,
                                            options: thought_options,
                                        },
                                        weak_app,
                                    ))
                                    .when(is_running && has_draft && supports_live_steer, |d| {
                                        d.child(
                                            Button::new("steer-prompt-btn")
                                                .primary()
                                                .small()
                                                .ml_1()
                                                .h(px(30.))
                                                .px_2p5()
                                                .rounded(px(15.))
                                                .tooltip(
                                                    "立即插话到当前执行轮次 (Alt+M · Enter 加入队列)",
                                                )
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

    fn render_wiki_mode_pills(
        &self,
        wiki_mode: Option<WikiAiTaskKind>,
        wiki_raw_count: usize,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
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
                         kind: WikiAiTaskKind,
                         cx: &mut Context<Self>| {
            div()
                .id(id)
                .h(px(26.0))
                .px_2p5()
                .rounded_full()
                .cursor_pointer()
                .border_1()
                .bg(if active { c(ACCENT_BLUE_BG) } else { c(BG_CARD) })
                .border_color(if active { c(0x264470) } else { c(BORDER_SUBTLE) })
                .when(!active, |d| {
                    d.hover(|s| s.bg(c(BG_HOVER)).border_color(c(BORDER_STRONG)))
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
                .text_color(if active { c(0x97C4FF) } else { c(TEXT_SECONDARY) })
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.toggle_wiki_composer_mode(kind, window, cx);
                }))
                .child(icon(ic, 12.0).text_color(c(if active { ACCENT_BLUE } else { TEXT_MUTED })))
                .child(label)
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
                ingest_label,
                ingest_active,
                "选中后按 Enter 或发送按钮，整理 raw/ 中的未归档素材到 wiki/ 专题页",
                WikiAiTaskKind::Ingest,
                cx,
            ))
            .child(pill_chip(
                "wiki-mode-pill-lint",
                IconName::ShieldCheck,
                "知识库体检".to_owned(),
                lint_active,
                "选中后按 Enter 或发送按钮，检查矛盾、过期、重复、孤儿页与断链",
                WikiAiTaskKind::Lint,
                cx,
            ))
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
