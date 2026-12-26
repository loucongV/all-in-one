use std::sync::Arc;

use aio_agent::{AgentKind, AgentReport, SelectOption};
use aio_platform::ExecutionEnv;
use aio_workbench::{
    AUTO_SUMMARIZE_TURN_THRESHOLD_MAX, AUTO_SUMMARIZE_TURN_THRESHOLD_MIN, AgentConfig,
    AgentSettings, HandoffMode, clamp_handoff_threshold,
};
use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{
    ActiveTheme as _, Sizable,
    button::{Button, ButtonVariants},
    menu::PopupMenuItem,
    switch::Switch,
};

use super::{path_tooltip, row_divider, setting_row};
use crate::app_view::AioApp;
use crate::theme::*;
use crate::ui::{
    BadgeTone, badge, control_inset_shadow, surface_card, surface_shadow, tactile_shadow,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Choice {
    Mode,
    Model,
    Effort,
}

enum ChoiceSource {
    Static(Vec<SelectOption>),
    /// Delays scanning `projects` + `sessions` for known models until the dropdown opens.
    LazyModels {
        kind: AgentKind,
        env: ExecutionEnv,
        trigger_label: String,
    },
}

impl AioApp {
    pub(super) fn select_settings_env(
        &mut self,
        env: ExecutionEnv,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.editor.env == env {
            return;
        }
        self.editor.env = env.clone();
        for enabled in self.service.agent_settings().enabled() {
            self.service
                .refresh_agent_for_env(enabled, env.clone(), false);
        }
        let kind = self.editor.kind;
        self.edit_agent(kind, window, cx);
    }

    pub(super) fn edit_agent(
        &mut self,
        kind: AgentKind,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let settings = self.service.agent_settings();
        let config = &settings.agents[&kind];
        let env = self.editor.env();
        self.editor.kind = kind;
        self.editor.mode = config.mode.clone();
        self.editor.model = config.model.clone();
        self.editor.effort = config.effort.clone();
        self.editor.feedback = None;
        self.editor.path = config.path(&env).map(str::to_owned);
        // Reuse cached CLI binary path from the current environment report when available so
        // switching cards or re-entering Settings does not spawn redundant path lookups.
        let cached_binary = self
            .service
            .agent_report_for_env(kind, &env)
            .health
            .binary_path;
        if self.editor.path.is_none()
            && let Some(path) = cached_binary
        {
            self.editor.detection_id += 1;
            self.editor.detected = Some(Ok(path));
        } else {
            self.detect_cli(cx);
        }
        cx.notify();
    }

    // A disabled Agent can still be configured. Looking up a path must not start its CLI.
    pub(super) fn detect_cli(&mut self, cx: &mut Context<Self>) {
        self.editor.detection_id += 1;
        self.editor.detected = None;
        if self.editor.path.is_some() {
            return;
        }
        let id = self.editor.detection_id;
        let kind = self.editor.kind;
        let env = self.editor.env();
        let runtime = self.service.runtime().clone();
        cx.spawn(async move |this, cx| {
            let result = runtime
                .spawn(async move { env.resolve_binary(kind.id()).await })
                .await
                .map_err(anyhow::Error::from)
                .and_then(|r| r)
                .map_err(|err| err.to_string());
            let _ = this.update(cx, |this, cx| {
                if this.editor.detection_id == id {
                    this.editor.detected = Some(result);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn refresh_settings_agent(&mut self, cx: &mut Context<Self>) {
        self.detect_cli(cx);
        self.service
            .refresh_agent_for_env(self.editor.kind, self.editor.env(), true);
        cx.notify();
    }

    /// Synchronizes the Settings editor state after a one-click install succeeds in `env`.
    pub(crate) fn refresh_settings_after_install(
        &mut self,
        kind: AgentKind,
        env: &ExecutionEnv,
        binary_path: String,
        cx: &mut Context<Self>,
    ) {
        if self.editor.kind == kind && &self.editor.env == env {
            self.editor.detection_id += 1;
            self.editor.detected = Some(Ok(binary_path));
            self.editor.feedback = None;
            cx.notify();
        }
    }

    fn save_settings(
        &mut self,
        settings: AgentSettings,
        probe: Option<AgentKind>,
        cx: &mut Context<Self>,
    ) {
        self.editor.feedback = Some(match self.service.save_agent_settings(settings) {
            Ok(()) => {
                if let Some(kind) = probe {
                    self.service
                        .refresh_agent_for_env(kind, self.editor.env(), true);
                    self.service
                        .refresh_agent(kind, self.current_scope().1, true);
                }
                Ok(())
            }
            Err(err) => Err(err.to_string()),
        });
        cx.notify();
    }

    fn save_parameters(&mut self, cx: &mut Context<Self>) {
        let mut settings = self.service.agent_settings();
        let kind = self.editor.kind;
        let Some(config) = settings.agents.get_mut(&kind) else {
            return;
        };
        let env = self.editor.env();
        let path_changed = config.path(&env) != self.editor.path.as_deref();
        config.set_path(&env, self.editor.path.clone());
        config.model = self.editor.model.clone();
        config.mode = self.editor.mode.clone();
        config.effort = self.editor.effort.clone();
        self.save_settings(settings, path_changed.then_some(kind), cx);
    }

    fn setting_choices(
        &self,
        choice: Choice,
        source: ChoiceSource,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let (id, current) = match choice {
            Choice::Mode => ("default-mode", self.editor.mode.clone()),
            Choice::Model => ("default-model", self.editor.model.clone()),
            Choice::Effort => ("default-effort", self.editor.effort.clone()),
        };
        let label = match &source {
            ChoiceSource::Static(options) => current
                .as_ref()
                .map(|val| {
                    options
                        .iter()
                        .find(|o| &o.value == val)
                        .map(|o| o.name.clone())
                        .unwrap_or_else(|| val.clone())
                })
                .unwrap_or_else(|| "跟随原生".into()),
            ChoiceSource::LazyModels { trigger_label, .. } => trigger_label.clone(),
        };
        let service = Arc::clone(&self.service);
        let this = cx.entity().downgrade();
        crate::theme::matched_dropdown_menu(
            crate::ui::select_trigger_button(id).child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(text_ui())
                            .text_color(c(TEXT_PRIMARY))
                            .child(label),
                    )
                    .child(
                        icon(IconName::ChevronDown, 14.)
                            .flex_shrink_0()
                            .text_color(c(TEXT_MUTED)),
                    ),
            ),
            true,
            280.,
            move |mut menu, _, _| {
                let resolved_options: Vec<SelectOption> = match &source {
                    ChoiceSource::Static(options) => options.clone(),
                    ChoiceSource::LazyModels { kind, env, .. } => {
                        service.known_models_for_agent(*kind, env)
                    }
                };
                let mut choices: Vec<(Option<String>, String)> =
                    vec![(None, "跟随原生".to_owned())];
                for o in &resolved_options {
                    choices.push((Some(o.value.clone()), o.name.clone()));
                }
                if let Some(cur) = &current
                    && !choices.iter().any(|(v, _)| v.as_ref() == Some(cur))
                {
                    choices.push((Some(cur.clone()), cur.clone()));
                }
                for (value, name) in choices {
                    let this = this.clone();
                    menu = menu.item(PopupMenuItem::new(name).checked(value == current).on_click(
                        move |_, _, cx| {
                            let _ = this.update(cx, |app, cx| {
                                match choice {
                                    Choice::Mode => app.editor.mode = value.clone(),
                                    Choice::Model => app.editor.model = value.clone(),
                                    Choice::Effort => app.editor.effort = value.clone(),
                                }
                                app.editor.feedback = None;
                                cx.notify();
                            });
                        },
                    ));
                }
                if choice == Choice::Model && resolved_options.is_empty() && current.is_none() {
                    menu = menu.separator().item(
                        PopupMenuItem::new("连接会话或刷新后加载可用模型").disabled(true),
                    );
                }
                menu.max_h(px(280.)).scrollable(true)
            },
        )
    }

    pub(super) fn render_agent_settings_page(&self, cx: &mut Context<Self>) -> AnyElement {
        let settings = self.service.agent_settings();
        let kind = self.editor.kind;
        let env = self.editor.env();
        let config = &settings.agents[&kind];
        let report = self.service.agent_report_for_env(kind, &env);
        let protocol = self.service.provider(kind).protocol();
        let version = report
            .health
            .version
            .as_ref()
            .map(|v| format!(" · {v}"))
            .unwrap_or_default();
        let path_changed = self.editor.path.as_deref() != config.path(&env);
        let is_default = settings.default == kind;

        let env_options: Vec<(ExecutionEnv, String)> = {
            let mut opts = vec![(ExecutionEnv::Local, ExecutionEnv::current_local_label())];
            for distro in &self.wsl_distros {
                opts.push((
                    ExecutionEnv::Wsl {
                        distro: distro.clone(),
                    },
                    format!("WSL: {distro}"),
                ));
            }
            if !opts.iter().any(|(e, _)| e == &env) {
                opts.push((env.clone(), env.label()));
            }
            opts
        };

        let light = is_light_theme();
        // Compact horizontal Provider switcher (Vibrancy Obsidian / Light Mist tactile cards)
        let provider_cards = div()
            .w_full()
            .flex()
            .flex_wrap()
            .gap_3()
            .children(AgentKind::ALL.into_iter().map(|agent| {
                let enabled = settings.agents[&agent].enabled;
                let selected = kind == agent;
                let other_report;
                let rpt: &AgentReport = if selected {
                    &report
                } else {
                    other_report = self.service.agent_report_for_env(agent, &env);
                    &other_report
                };
                let (status, dot_col) = if !enabled {
                    ("已停用", TEXT_MUTED)
                } else if rpt.probing {
                    ("检测中", ACCENT_BLUE)
                } else if rpt.health.error.is_some() {
                    if rpt.health.installed {
                        ("连接异常", ACCENT_RED)
                    } else {
                        ("未安装", TEXT_MUTED)
                    }
                } else if rpt.health.signed_in == Some(false) {
                    ("未登录", ACCENT_AMBER)
                } else if rpt.health.installed {
                    ("已就绪", ACCENT_GREEN)
                } else {
                    ("未检测", TEXT_MUTED)
                };
                div()
                    .id(SharedString::from(format!("provider-card-{}", agent.id())))
                    .relative()
                    .flex_1()
                    .min_w(px(200.))
                    .px_3p5()
                    .py_3()
                    .rounded(px(RADIUS_LG))
                    .cursor_pointer()
                    .bg(if selected {
                        c(if light { BG_CARD } else { BG_ACTIVE })
                    } else {
                        c(BG_PANEL)
                    })
                    .border_1()
                    .border_color(if selected {
                        c(BORDER_STRONG)
                    } else {
                        c(BORDER_SUBTLE)
                    })
                    .shadow(if selected {
                        if light {
                            tactile_shadow()
                        } else {
                            control_inset_shadow()
                        }
                    } else {
                        surface_shadow()
                    })
                    .when(!selected, |d| {
                        d.hover(|s| s.bg(c(BG_HOVER)).border_color(c(BORDER_STRONG)))
                    })
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2p5()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if this.editor.kind != agent {
                            this.edit_agent(agent, window, cx);
                        }
                    }))
                    .when(selected, |d| {
                        d.child(
                            div()
                                .absolute()
                                .left(px(0.0))
                                .top(px(12.0))
                                .bottom(px(12.0))
                                .w(px(2.5))
                                .rounded_full()
                                .bg(c(if light { ACCENT_BLUE } else { CTA_BG })),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2p5()
                            .min_w_0()
                            .child(
                                div()
                                    .size(px(32.))
                                    .flex_shrink_0()
                                    .rounded(px(RADIUS_MD))
                                    .bg(c(BG_INPUT))
                                    .border_1()
                                    .border_color(c(BORDER_SUBTLE))
                                    .shadow(control_inset_shadow())
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(agent_icon(agent, 18.)),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_0p5()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .text_size(crate::theme::text_ui())
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(c(TEXT_PRIMARY))
                                            .child(agent.name()),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_1p5()
                                            .child(div().size(px(6.)).rounded_full().bg(c(dot_col)))
                                            .child(
                                                div()
                                                    .text_size(crate::theme::text_micro())
                                                    .text_color(c(TEXT_MUTED))
                                                    .truncate()
                                                    .child(status),
                                            ),
                                    ),
                            ),
                    )
                    .when(settings.default == agent, |d| {
                        d.child(badge("默认", BadgeTone::Blue))
                    })
            }));

        let status_strip = (!path_changed)
            .then(|| self.render_agent_status_strip(kind, &env, &report, cx))
            .flatten();

        let provider_header = div()
            .px_4()
            .py_3()
            .rounded_t(px(RADIUS_LG - 1.0))
            .border_b_1()
            .border_color(c(BORDER_SUBTLE))
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2p5()
                    .min_w_0()
                    .child(
                        div()
                            .size(px(32.))
                            .flex_shrink_0()
                            .rounded(px(RADIUS_MD))
                            .bg(c(BG_INPUT))
                            .border_1()
                            .border_color(c(BORDER_SUBTLE))
                            .shadow(control_inset_shadow())
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(agent_icon(kind, 18.)),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_0p5()
                            .min_w_0()
                            .child(
                                div()
                                    .text_size(crate::theme::text_ui()).line_height(crate::theme::lh_ui())
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(c(TEXT_PRIMARY))
                                    .child(kind.name()),
                            )
                            .child(
                                div()
                                    .text_size(crate::theme::text_micro())
                                    .text_color(c(TEXT_MUTED))
                                    .truncate()
                                    .child(format!("{protocol}{version} · {}", env.label())),
                            ),
                    ),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap_2p5()
                    .when(is_default, |d| {
                        d.child(badge("默认智能体", BadgeTone::Blue))
                    })
                    .when(!is_default && config.enabled, |d| {
                        d.child(
                            compact_button(SharedString::from(format!("default-{}", kind.id())))
                                .px_3()
                                .label("设为默认")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let mut settings = this.service.agent_settings();
                                    settings.default = kind;
                                    this.save_settings(settings, None, cx);
                                })),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .child(
                                div()
                                    .text_size(crate::theme::text_caption())
                                    .text_color(c(TEXT_SECONDARY))
                                    .child(if config.enabled { "已启用" } else { "已停用" }),
                            )
                            .child(
                                Switch::new(SharedString::from(format!("enable-{}", kind.id())))
                                    .small()
                                    .accessibility_label(format!("启用 {}", kind.name()))
                                    .checked(config.enabled)
                                    .on_change(cx.listener(move |this, enabled: &bool, _, cx| {
                                        let mut settings = this.service.agent_settings();
                                        if let Some(cfg) = settings.agents.get_mut(&kind) {
                                            cfg.enabled = *enabled;
                                            this.save_settings(settings, Some(kind), cx);
                                        }
                                    })),
                            ),
                    ),
            );

        div()
            .w_full()
            .max_w(px(780.))
            .mx_auto()
            .px_6()
            .py_6()
            .flex()
            .flex_col()
            .gap_5()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_4()
                    .child(
                        div()
                            .text_size(crate::theme::text_title()).line_height(crate::theme::lh_title())
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(TEXT_PRIMARY))
                            .child("智能体"),
                    )
                    .when(env_options.len() > 1, |d| {
                        d.child(crate::ui::segmented_track().children(
                            env_options.into_iter().map(|(opt_env, opt_label)| {
                                let active = opt_env == env;
                                crate::ui::segmented_item(
                                    SharedString::from(format!(
                                        "settings-env-{}",
                                        opt_env.label()
                                    )),
                                    active,
                                )
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.select_settings_env(opt_env.clone(), window, cx);
                                }))
                                .child(opt_label)
                            }),
                        ))
                    }),
            )
            .child(provider_cards)
            .when_some(
                self.editor
                    .feedback
                    .as_ref()
                    .and_then(|r| r.as_ref().err())
                    .cloned(),
                |d, message| {
                    d.child(
                        div()
                            .px_3()
                            .py_2()
                            .rounded(px(RADIUS_MD))
                            .bg(c(ACCENT_RED_BG))
                            .border_1()
                            .border_color(c(ACCENT_RED_BORDER))
                            .text_size(text_caption())
                            .text_color(c(ACCENT_RED_TEXT))
                            .child(message),
                    )
                },
            )
            .child(
                surface_card()
                    .child(provider_header)
                    .when_some(status_strip, |card, strip| card.child(strip))
                    .child(self.general_settings(config, &report, path_changed, cx)),
            )
            .child(self.handoff_settings_card(
                settings.handoff_mode,
                settings.handoff_auto_turns,
                cx,
            ))
            .into_any_element()
    }

    fn render_agent_status_strip(
        &self,
        kind: AgentKind,
        env: &ExecutionEnv,
        report: &AgentReport,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let install_card = self.onboarding.card(kind);
        let is_installing_here = &install_card.env == env
            && install_card.phase == crate::views::onboarding::InstallPhase::Installing;
        let live_logs: Vec<String> = if &install_card.env == env {
            install_card.logs.clone()
        } else {
            Vec::new()
        };
        let is_missing = !report.health.installed && report.health.error.is_some();
        let needs_login = report.health.installed && report.health.signed_in == Some(false);
        let runtime_error = report
            .health
            .installed
            .then(|| report.health.error.clone())
            .flatten();

        let (card_bg, card_border, badge_bg, badge_border, icon_name, icon_color, text_color, message) =
            if is_installing_here {
                (
                    ACCENT_BLUE_BG,
                    ACCENT_BLUE_BORDER,
                    BG_CARD,
                    BORDER_SUBTLE,
                    IconName::Download,
                    ACCENT_BLUE,
                    ACCENT_BLUE_TEXT,
                    format!("正在 {} 中安装 {}…", env.label(), kind.name()),
                )
            } else if is_missing {
                (
                    BG_INPUT,
                    BORDER_SUBTLE,
                    ACCENT_BLUE_BG,
                    ACCENT_BLUE_BORDER,
                    IconName::Download,
                    ACCENT_BLUE,
                    TEXT_PRIMARY,
                    format!("当前环境尚未安装 {}", kind.name()),
                )
            } else if needs_login {
                (
                    ACCENT_AMBER_BG,
                    ACCENT_AMBER_BORDER,
                    BG_CARD,
                    BORDER_SUBTLE,
                    IconName::KeyRound,
                    ACCENT_AMBER,
                    TEXT_PRIMARY,
                    format!("{} 尚未登录", kind.name()),
                )
            } else {
                let err = runtime_error?;
                (
                    ACCENT_RED_BG,
                    ACCENT_RED_BORDER,
                    BG_CARD,
                    BORDER_SUBTLE,
                    IconName::TriangleAlert,
                    ACCENT_RED,
                    ACCENT_RED_TEXT,
                    err,
                )
            };

        let install_env = env.clone();
        let login_env = env.clone();
        let resolved_bin = report.health.binary_path.clone();

        Some(
            div()
                .mx_4()
                .mt_3()
                .px_3()
                .py_2p5()
                .rounded(px(RADIUS_MD))
                .bg(c(card_bg))
                .border_1()
                .border_color(c(card_border))
                .shadow(control_inset_shadow())
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_3()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .gap_2p5()
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .w(px(28.))
                                        .h(px(28.))
                                        .rounded(px(RADIUS_MD))
                                        .bg(c(badge_bg))
                                        .border_1()
                                        .border_color(c(badge_border))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .child(icon(icon_name, 14.).text_color(c(icon_color))),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_size(text_caption())
                                        .text_color(c(text_color))
                                        .child(message),
                                ),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .gap_2()
                                .when(!is_installing_here, |row| {
                                    row.child(
                                        compact_button("retry-agent")
                                            .px_2p5()
                                            .label(if report.probing {
                                                "检测中…"
                                            } else {
                                                "重新检测"
                                            })
                                            .loading(report.probing)
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                if !this
                                                    .service
                                                    .agent_report_for_env(
                                                        this.editor.kind,
                                                        &this.editor.env(),
                                                    )
                                                    .probing
                                                {
                                                    this.refresh_settings_agent(cx);
                                                }
                                            })),
                                    )
                                })
                                .when(is_missing && !is_installing_here, |row| {
                                    row.child(
                                        compact_primary_button("settings-one-click-install")
                                            .px_3()
                                            .label("一键安装")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.start_agent_install(
                                                    kind,
                                                    install_env.clone(),
                                                    cx,
                                                );
                                            })),
                                    )
                                })
                                .when(is_installing_here, |row| {
                                    row.child(
                                        compact_button("settings-cancel-install")
                                            .px_3()
                                            .label("取消安装")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.cancel_agent_install(kind, cx);
                                            })),
                                    )
                                })
                                .when(needs_login && !is_installing_here, |row| {
                                    row.child(
                                        compact_primary_button("settings-login-terminal")
                                            .px_3()
                                            .label("立即登录")
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.launch_agent_login_in_terminal(
                                                    kind,
                                                    login_env.clone(),
                                                    resolved_bin.clone(),
                                                    window,
                                                    cx,
                                                );
                                            })),
                                    )
                                }),
                        ),
                )
                .when(!live_logs.is_empty(), |box_el| {
                    let mono_font = cx.theme().mono_font_family.clone();
                    box_el.child(
                        div()
                            .id("settings-install-log")
                            .max_h(px(110.0))
                            .overflow_y_scroll()
                            .px_2p5()
                            .py_2()
                            .rounded_md()
                            .bg(c(BG_CANVAS))
                            .border_1()
                            .border_color(c(BORDER_SUBTLE))
                            .font_family(mono_font)
                            .text_size(crate::theme::text_micro())
                            .text_color(c(TEXT_SECONDARY))
                            .flex()
                            .flex_col()
                            .gap_0p5()
                            .children(live_logs.into_iter().map(|line| div().child(line))),
                    )
                }),
        )
    }

    fn handoff_settings_card(
        &self,
        current: HandoffMode,
        auto_turns: usize,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let turns = clamp_handoff_threshold(auto_turns);
        let switcher = crate::ui::segmented_track().children(HandoffMode::ALL.into_iter().map(
            |mode| {
                let selected = mode == current;
                crate::ui::segmented_item(
                    SharedString::from(format!("settings-handoff-mode-{mode:?}")),
                    selected,
                )
                .tooltip(path_tooltip(mode.description_zh(turns)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    match this.service.set_handoff_mode(mode) {
                        Ok(()) => {
                            this.show_toast(
                                format!("已更新跨 Agent 交接策略：{}", mode.short_label_zh()),
                                cx,
                            );
                            cx.notify();
                        }
                        Err(err) => {
                            this.show_toast(format!("保存交接策略失败：{err}"), cx);
                        }
                    }
                }))
                .child(mode.short_label_zh())
            },
        ));

        let can_dec = turns > AUTO_SUMMARIZE_TURN_THRESHOLD_MIN;
        let can_inc = turns < AUTO_SUMMARIZE_TURN_THRESHOLD_MAX;
        let threshold_stepper = crate::ui::segmented_track()
            .child(
                div()
                    .id("handoff-turns-dec")
                    .w(px(24.))
                    .h(px(24.))
                    .rounded(px(RADIUS_SM))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(c(TEXT_SECONDARY))
                    .tooltip(tip("减少触发轮数"))
                    .when(!can_dec, |d| d.opacity(0.35).cursor_default())
                    .when(can_dec, |d| {
                        d.cursor_pointer()
                            .hover(|s| s.bg(c(BG_HOVER)).text_color(c(TEXT_PRIMARY)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Err(err) =
                                    this.service.set_handoff_auto_turns(turns.saturating_sub(1))
                                {
                                    this.show_toast(format!("保存轮数阈值失败：{err}"), cx);
                                } else {
                                    cx.notify();
                                }
                            }))
                    })
                    .child(icon(IconName::Minus, 13.)),
            )
            .child(
                div()
                    .min_w(px(52.))
                    .px_1p5()
                    .text_center()
                    .text_size(text_caption())
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(c(TEXT_PRIMARY))
                    .child(format!("{turns} 轮")),
            )
            .child(
                div()
                    .id("handoff-turns-inc")
                    .w(px(24.))
                    .h(px(24.))
                    .rounded(px(RADIUS_SM))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(c(TEXT_SECONDARY))
                    .tooltip(tip("增加触发轮数"))
                    .when(!can_inc, |d| d.opacity(0.35).cursor_default())
                    .when(can_inc, |d| {
                        d.cursor_pointer()
                            .hover(|s| s.bg(c(BG_HOVER)).text_color(c(TEXT_PRIMARY)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Err(err) =
                                    this.service.set_handoff_auto_turns(turns.saturating_add(1))
                                {
                                    this.show_toast(format!("保存轮数阈值失败：{err}"), cx);
                                } else {
                                    cx.notify();
                                }
                            }))
                    })
                    .child(icon(IconName::Plus, 13.)),
            );

        surface_card()
            .child(setting_row("跨 Agent 上下文交接", None, switcher))
            .when(current == HandoffMode::Auto, |card| {
                card.child(row_divider()).child(setting_row(
                    "自动总结触发阈值",
                    None,
                    threshold_stepper,
                ))
            })
    }

    fn cli_path_row(&self, path_only: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let manual = self.editor.path.is_some();
        let kind = self.editor.kind;
        let env = self.editor.env();
        let install_card = self.onboarding.card(kind);
        let is_installing_here = install_card.env == env
            && install_card.phase == crate::views::onboarding::InstallPhase::Installing;
        let path = self
            .editor
            .displayed_path()
            .unwrap_or(if is_installing_here {
                "正在安装中…"
            } else if self.editor.detected.is_none() {
                "正在探测…"
            } else {
                "未检测到，点击选择路径"
            })
            .to_owned();

        let install_env = env.clone();
        let show_missing_actions = path_only
            && !manual
            && !is_installing_here
            && matches!(self.editor.detected, Some(Err(_)));
        let show_cancel_install = path_only && is_installing_here;
        let subtitle: Option<AnyElement> = if manual || show_missing_actions || show_cancel_install
        {
            Some(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .when(show_missing_actions, |d| {
                        d.child(
                            compact_primary_button("cli-row-one-click-install")
                                .icon(IconName::Download)
                                .label("一键安装")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.start_agent_install(kind, install_env.clone(), cx);
                                })),
                        )
                        .child(
                            Button::new("retry-cli-path")
                                .xsmall()
                                .ghost()
                                .label("重试")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.detect_cli(cx);
                                    cx.notify();
                                })),
                        )
                    })
                    .when(show_cancel_install, |d| {
                        d.child(
                            compact_ghost_button("cli-row-cancel-install")
                                .label("取消安装")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.cancel_agent_install(kind, cx);
                                })),
                        )
                    })
                    .when(manual, |d| {
                        d.child(
                            Button::new("reset-path")
                                .xsmall()
                                .ghost()
                                .label("恢复自动探测")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.editor.path = None;
                                    this.editor.feedback = None;
                                    this.detect_cli(cx);
                                    cx.notify();
                                })),
                        )
                    })
                    .into_any_element(),
            )
        } else {
            None
        };

        let control = div()
            .id("cli-location")
            .w(px(280.))
            .max_w_full()
            .h(px(34.))
            .px_2p5()
            .rounded(px(RADIUS_MD))
            .border_1()
            .border_color(c(BORDER_SUBTLE))
            .bg(c(BG_INPUT))
            .shadow(control_inset_shadow())
            .cursor_pointer()
            .hover(|s| s.border_color(c(BORDER_STRONG)))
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
                    .child(
                        icon(IconName::Terminal, 14.)
                            .flex_shrink_0()
                            .text_color(c(TEXT_SECONDARY)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_ellipsis_middle()
                            .text_size(text_ui())
                            .child(path.clone()),
                    ),
            )
            .child(
                icon(IconName::FolderOpen, 14.)
                    .flex_shrink_0()
                    .text_color(c(TEXT_MUTED)),
            )
            .tooltip(path_tooltip(
                if !manual && let Some(Err(message)) = &self.editor.detected {
                    message.clone()
                } else {
                    format!("{path}（点击选择路径）")
                },
            ))
            .on_click(cx.listener(|this, _, window, cx| this.open_cli_picker(window, cx)));

        setting_row("CLI 可执行路径", subtitle, control)
    }

    fn general_settings(
        &self,
        config: &AgentConfig,
        report: &AgentReport,
        path_changed: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let kind = self.editor.kind;
        let env = self.editor.env();
        let options = self.service.provider(kind).options();
        let model_trigger_label = self
            .editor
            .model
            .as_deref()
            .map(|val| {
                report
                    .available_models
                    .iter()
                    .chain(options.available_models.iter())
                    .find(|o| o.value == val)
                    .map(|o| o.name.clone())
                    .unwrap_or_else(|| val.to_owned())
            })
            .unwrap_or_else(|| "跟随原生".into());
        let dirty = path_changed
            || self.editor.model != config.model
            || self.editor.mode != config.mode
            || self.editor.effort != config.effort;
        let full_access = self.editor.mode.as_deref().is_some_and(|mode| {
            Some(mode) == self.service.provider(kind).full_access_mode()
        });

        div()
            .flex()
            .flex_col()
            .child(self.cli_path_row(!config.enabled || path_changed, cx))
            .child(row_divider())
            .child(setting_row(
                "权限与审批",
                full_access.then(|| {
                    div()
                        .text_size(text_caption())
                        .text_color(c(ACCENT_AMBER))
                        .child("自动执行命令与修改文件")
                        .into_any_element()
                }),
                div().w(px(280.)).child(self.setting_choices(
                    Choice::Mode,
                    ChoiceSource::Static(options.available_modes),
                    cx,
                )),
            ))
            .child(row_divider())
            .child(setting_row(
                "默认模型",
                None,
                div().w(px(280.)).child(self.setting_choices(
                    Choice::Model,
                    ChoiceSource::LazyModels {
                        kind,
                        env,
                        trigger_label: model_trigger_label,
                    },
                    cx,
                )),
            ))
            .child(row_divider())
            .child(setting_row(
                "推理强度",
                None,
                div().w(px(280.)).child(self.setting_choices(
                    Choice::Effort,
                    ChoiceSource::Static(options.available_thought_levels),
                    cx,
                )),
            ))
            .when(dirty || matches!(self.editor.feedback, Some(Ok(_))), |d| {
                d.child(
                    div()
                        .px_4()
                        .py_2p5()
                        .rounded_b(px(RADIUS_LG - 1.0))
                        .bg(c(BG_INPUT))
                        .border_t_1()
                        .border_color(c(BORDER_SUBTLE))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .text_size(crate::theme::text_caption())
                                .text_color(c(if dirty {
                                    ACCENT_AMBER
                                } else {
                                    ACCENT_GREEN
                                }))
                                .child(if path_changed {
                                    "有未保存更改，保存后将使用新路径"
                                } else if dirty {
                                    "有未保存的默认参数更改"
                                } else {
                                    "已保存更改"
                                }),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .when(dirty, |d| {
                                    d.child(
                                        compact_button("cancel-settings")
                                            .px_3()
                                            .label("撤销")
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.edit_agent(kind, window, cx)
                                            })),
                                    )
                                    .child(
                                        compact_primary_button("save-agent")
                                            .px_3()
                                            .label("保存更改")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.save_parameters(cx)
                                            })),
                                    )
                                }),
                        ),
                )
            })
    }
}
