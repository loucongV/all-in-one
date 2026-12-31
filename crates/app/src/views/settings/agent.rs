use std::sync::Arc;

use aio_agent::{AgentKind, AgentReport, SelectOption};
use aio_platform::ExecutionEnv;
use aio_workbench::{
    AUTO_SUMMARIZE_TURN_THRESHOLD_MAX, AUTO_SUMMARIZE_TURN_THRESHOLD_MIN, AgentConfig,
    AgentProxyOverride, AgentProxyPolicy, AgentProxySettings, AgentSettings, HandoffMode,
    ProxyMode, clamp_handoff_threshold,
};
use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{
    ActiveTheme as _, Sizable,
    button::{Button, ButtonVariants},
    input::Input,
    menu::PopupMenuItem,
    switch::Switch,
    text::TextView,
};

use super::{path_tooltip, row_divider, setting_row};
use crate::app_view::AioApp;
use crate::theme::*;
use crate::ui::{
    BadgeTone, badge, control_inset_shadow, form_input_frame, ghost_pill_trigger,
    setting_row_with_tip, surface_card, surface_shadow, tactile_shadow,
};
use crate::views::agent_stage::plain_text_to_html;
use crate::views::modals::form_input;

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
        let settings = self.service.agent_settings();
        self.sync_global_proxy_editor(&settings.proxy, &env, window, cx);
        let kind = self.editor.kind;
        self.edit_agent(kind, window, cx);
    }

    pub(super) fn edit_agent(
        &mut self,
        kind: AgentKind,
        window: &mut Window,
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
        self.editor.agent_proxy_policy = config.proxy.policy;
        let agent_proxy_url = config.proxy.url.clone();
        self.editor
            .agent_proxy_url_input
            .update(cx, |st, cx| st.set_value(agent_proxy_url, window, cx));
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

    pub(super) fn sync_global_proxy_editor(
        &mut self,
        proxy: &AgentProxySettings,
        env: &ExecutionEnv,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.editor.proxy_detect_seq = self.editor.proxy_detect_seq.wrapping_add(1);
        self.editor.proxy_detecting = false;
        self.editor.global_proxy_mode = proxy.mode;
        self.editor.proxy_feedback = None;
        let url = proxy.url.clone();
        self.editor
            .global_proxy_url_input
            .update(cx, |st, cx| st.set_value(url, window, cx));
        let wsl_url = match env {
            ExecutionEnv::Wsl { distro } => proxy.wsl_urls.get(distro).cloned().unwrap_or_default(),
            ExecutionEnv::Local => String::new(),
        };
        self.editor
            .global_proxy_wsl_url_input
            .update(cx, |st, cx| st.set_value(wsl_url, window, cx));
        let no_proxy = proxy.no_proxy.clone();
        self.editor
            .global_proxy_no_proxy_input
            .update(cx, |st, cx| st.set_value(no_proxy, window, cx));
    }

    fn save_global_proxy(&mut self, cx: &mut Context<Self>) {
        let mut settings = self.service.agent_settings();
        let env = self.editor.env();
        let url = self
            .editor
            .global_proxy_url_input
            .read(cx)
            .value()
            .trim()
            .to_owned();
        let no_proxy = self
            .editor
            .global_proxy_no_proxy_input
            .read(cx)
            .value()
            .trim()
            .to_owned();
        settings.proxy.mode = self.editor.global_proxy_mode;
        settings.proxy.url = url;
        settings.proxy.no_proxy = no_proxy;
        if let ExecutionEnv::Wsl { distro } = &env {
            let wsl_url = self
                .editor
                .global_proxy_wsl_url_input
                .read(cx)
                .value()
                .trim()
                .to_owned();
            settings.proxy.set_wsl_url(distro, Some(wsl_url));
        }

        match self.service.save_agent_settings(settings) {
            Ok(()) => {
                self.editor.proxy_feedback = Some(Ok(()));
                let scope_project = self.current_scope().1;
                for enabled in self.service.agent_settings().enabled() {
                    self.service
                        .refresh_agent_for_env(enabled, env.clone(), true);
                    self.service
                        .refresh_agent(enabled, scope_project.clone(), true);
                }
                self.show_toast("已保存智能体网络代理配置", cx);
            }
            Err(err) => {
                self.editor.proxy_feedback = Some(Err(err.to_string()));
            }
        }
        cx.notify();
    }

    fn detect_system_proxy_into_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.editor.proxy_detecting {
            return;
        }
        self.editor.proxy_detecting = true;
        self.editor.proxy_detect_seq = self.editor.proxy_detect_seq.wrapping_add(1);
        let seq = self.editor.proxy_detect_seq;
        self.editor.proxy_feedback = None;
        let env = self.editor.env();
        let expected_env = env.clone();
        let runtime = self.service.runtime().clone();
        let is_wsl = env.is_wsl();
        let target_url_input = if is_wsl {
            self.editor.global_proxy_wsl_url_input.clone()
        } else {
            self.editor.global_proxy_url_input.clone()
        };
        let handle = window.window_handle();
        cx.spawn(async move |this, cx| {
            let detected = runtime
                .spawn(async move { env.detect_system_proxy().await })
                .await
                .ok()
                .flatten();
            let _ = this.update(cx, |app, cx| {
                if app.editor.proxy_detect_seq != seq || app.editor.env != expected_env {
                    return;
                }
                app.editor.proxy_detecting = false;
                if let Some(url) = detected {
                    app.editor.global_proxy_mode = ProxyMode::Custom;
                    let url_for_input = url.clone();
                    let _ = handle.update(cx, |_, window, cx| {
                        // In WSL, always populate the WSL-specific proxy field rather than
                        // overwriting Windows Local's shared proxy URL with a WSL guest address.
                        target_url_input
                            .update(cx, |st, cx| st.set_value(url_for_input, window, cx));
                    });
                    let safe_url = aio_workbench::redact_proxy_url(&url);
                    app.show_toast(
                        format!("已读取系统代理：{safe_url}（点击「保存代理」生效）"),
                        cx,
                    );
                } else {
                    app.show_toast("未检测到系统代理配置，请手动填写代理地址", cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn save_parameters(&mut self, cx: &mut Context<Self>) {
        let mut settings = self.service.agent_settings();
        let kind = self.editor.kind;
        let Some(config) = settings.agents.get_mut(&kind) else {
            return;
        };
        let env = self.editor.env();
        let agent_proxy_url = self
            .editor
            .agent_proxy_url_input
            .read(cx)
            .value()
            .trim()
            .to_owned();
        let new_proxy = AgentProxyOverride {
            policy: self.editor.agent_proxy_policy,
            url: agent_proxy_url,
        };
        let path_changed = config.path(&env) != self.editor.path.as_deref();
        let proxy_changed = config.proxy != new_proxy;
        config.set_path(&env, self.editor.path.clone());
        config.model = self.editor.model.clone();
        config.mode = self.editor.mode.clone();
        config.effort = self.editor.effort.clone();
        config.proxy = new_proxy;
        self.save_settings(settings, (path_changed || proxy_changed).then_some(kind), cx);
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
        // Balanced 4-column single-row Provider switcher (Vibrancy Obsidian / Light Mist tactile cards,
        // matching Appearance theme cards without awkward 3+1 orphan wrapping or clipped left bars).
        let provider_cards = div()
            .w_full()
            .grid()
            .grid_cols(4)
            .gap_2p5()
            .children(AgentKind::ALL.into_iter().map(|agent| {
                let enabled = settings.agents[&agent].enabled;
                let selected = kind == agent;
                let is_default_agent = settings.default == agent;
                let (status, dot_col) = if !enabled {
                    ("已停用", TEXT_MUTED)
                } else {
                    let other_report;
                    let rpt: &AgentReport = if selected {
                        &report
                    } else {
                        other_report = self.service.agent_report_for_env(agent, &env);
                        &other_report
                    };
                    if rpt.probing {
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
                    }
                };
                div()
                    .id(SharedString::from(format!("provider-card-{}", agent.id())))
                    .min_w_0()
                    .px_3()
                    .py_2p5()
                    .rounded(px(RADIUS_LG))
                    .cursor_pointer()
                    .bg(if selected {
                        c(if light { BG_CARD } else { BG_ACTIVE })
                    } else {
                        c(BG_PANEL)
                    })
                    .border_1()
                    .border_color(if selected {
                        c(ACCENT_BLUE)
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
                    .hover(move |s| {
                        if selected {
                            s.border_color(c(ACCENT_BLUE))
                        } else {
                            s.bg(c(BG_HOVER)).border_color(c(BORDER_STRONG))
                        }
                    })
                    .flex()
                    .items_center()
                    .gap_2p5()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if this.editor.kind != agent {
                            this.edit_agent(agent, window, cx);
                        }
                    }))
                    .child(
                        div()
                            .size(px(28.))
                            .flex_shrink_0()
                            .rounded(px(RADIUS_MD))
                            .bg(c(BG_INPUT))
                            .border_1()
                            .border_color(if selected {
                                c(BORDER_STRONG)
                            } else {
                                c(BORDER_SUBTLE)
                            })
                            .shadow(control_inset_shadow())
                            .flex()
                            .items_center()
                            .justify_center()
                            .when(!enabled && !selected, |d| d.opacity(0.65))
                            .child(agent_icon(agent, 16.)),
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
                                    .truncate()
                                    .text_size(crate::theme::text_ui())
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(c(if enabled || selected {
                                        TEXT_PRIMARY
                                    } else {
                                        TEXT_SECONDARY
                                    }))
                                    .child(agent.name()),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .child(
                                        div()
                                            .size(px(5.5))
                                            .flex_shrink_0()
                                            .rounded_full()
                                            .bg(c(dot_col)),
                                    )
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(crate::theme::text_micro())
                                            .text_color(c(TEXT_MUTED))
                                            .child(status),
                                    )
                                    .when(is_default_agent, |d| {
                                        d.child(
                                            div()
                                                .flex_shrink_0()
                                                .text_size(crate::theme::text_micro())
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(c(ACCENT_BLUE))
                                                .child("· 默认"),
                                        )
                                    }),
                            ),
                    )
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
            .child(self.proxy_settings_card(&settings.proxy, &env, cx))
            .child(self.handoff_settings_card(
                settings.handoff_mode,
                settings.handoff_auto_turns,
                settings.todo_mcp_enabled,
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
        let install_failed_here = if &install_card.env == env {
            match &install_card.phase {
                crate::views::onboarding::InstallPhase::Failed(err) => Some(err.clone()),
                _ => None,
            }
        } else {
            None
        };
        let live_logs: Vec<String> = if &install_card.env == env {
            install_card.logs.clone()
        } else {
            Vec::new()
        };
        let detected_missing = self.editor.kind == kind
            && self.editor.env() == *env
            && self.editor.path.is_none()
            && matches!(self.editor.detected, Some(Err(_)));
        let is_missing =
            !report.health.installed && (report.health.error.is_some() || detected_missing);
        let needs_login = report.health.installed && report.health.signed_in == Some(false);
        let runtime_error = report
            .health
            .installed
            .then(|| report.health.error.clone())
            .flatten();

        let is_install_failed = install_failed_here.is_some();
        let has_runtime_error = runtime_error.is_some();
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
            } else if let Some(err) = install_failed_here {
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
        let is_error_banner = is_install_failed || has_runtime_error;
        let copy_banner_key = format!("settings-agent-err-{}", kind.id());
        let banner_copied = self.copied_key.as_deref() == Some(copy_banner_key.as_str());
        let banner_copy_text = message.clone();
        let log_copy_key = format!("settings-agent-log-{}", kind.id());
        let log_copied = self.copied_key.as_deref() == Some(log_copy_key.as_str());
        let log_line_count = live_logs.len();
        let log_text = live_logs.join("\n");
        let full_log_copy_text = if is_error_banner {
            format!("{message}\n\n{log_text}")
        } else {
            log_text.clone()
        };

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
                                        .line_height(crate::theme::lh_caption())
                                        .text_color(c(text_color))
                                        .child(
                                            TextView::html(
                                                SharedString::from(format!(
                                                    "settings-agent-status-msg-{}",
                                                    kind.id()
                                                )),
                                                plain_text_to_html(&message),
                                            )
                                            .selectable(true),
                                        ),
                                ),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .gap_2()
                                .when(is_error_banner && live_logs.is_empty(), |row| {
                                    row.child(
                                        compact_button("settings-copy-agent-err")
                                            .px_2p5()
                                            .icon(if banner_copied {
                                                IconName::Check
                                            } else {
                                                IconName::Copy
                                            })
                                            .label(if banner_copied { "已复制" } else { "复制" })
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.copy_text_with_feedback(
                                                    copy_banner_key.clone(),
                                                    banner_copy_text.clone(),
                                                    Some("已复制错误信息"),
                                                    cx,
                                                );
                                            })),
                                    )
                                })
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
                                .when((is_missing || is_install_failed) && !is_installing_here, |row| {
                                    row.child(
                                        compact_primary_button("settings-one-click-install")
                                            .px_3()
                                            .label(if is_install_failed {
                                                "重试安装"
                                            } else {
                                                "一键安装"
                                            })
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
                            .w_full()
                            .rounded_md()
                            .bg(c(BG_CANVAS))
                            .border_1()
                            .border_color(c(BORDER_SUBTLE))
                            .overflow_hidden()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .h(px(28.0))
                                    .px_2p5()
                                    .bg(c(BG_PANEL))
                                    .border_b_1()
                                    .border_color(c(BORDER_SUBTLE))
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_2()
                                    .child(
                                        div()
                                            .text_size(crate::theme::text_micro())
                                            .text_color(c(TEXT_MUTED))
                                            .child(format!("安装日志（{log_line_count} 行）")),
                                    )
                                    .child(
                                        ghost_pill_trigger("settings-install-log-copy", false)
                                            .h(px(20.0))
                                            .px_1p5()
                                            .rounded(px(RADIUS_SM))
                                            .text_size(crate::theme::text_micro())
                                            .text_color(if log_copied {
                                                c(ACCENT_GREEN)
                                            } else {
                                                c(TEXT_SECONDARY)
                                            })
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.copy_text_with_feedback(
                                                    log_copy_key.clone(),
                                                    full_log_copy_text.clone(),
                                                    Some("已复制安装日志"),
                                                    cx,
                                                );
                                            }))
                                            .child(
                                                icon(
                                                    if log_copied {
                                                        IconName::Check
                                                    } else {
                                                        IconName::Copy
                                                    },
                                                    11.5,
                                                )
                                                .text_color(if log_copied {
                                                    c(ACCENT_GREEN)
                                                } else {
                                                    c(TEXT_SECONDARY)
                                                }),
                                            )
                                            .child(if log_copied { "已复制" } else { "复制日志" }),
                                    ),
                            )
                            .child(
                                div()
                                    .id("settings-install-log")
                                    .w_full()
                                    .max_h(px(160.0))
                                    .overflow_y_scroll()
                                    .px_2p5()
                                    .py_2()
                                    .font_family(mono_font)
                                    .text_size(crate::theme::text_micro())
                                    .line_height(px(18.0))
                                    .text_color(c(TEXT_SECONDARY))
                                    .child(
                                        TextView::html(
                                            SharedString::from(format!(
                                                "settings-install-log-text-{}",
                                                kind.id()
                                            )),
                                            plain_text_to_html(&log_text),
                                        )
                                        .selectable(true),
                                    ),
                            ),
                    )
                }),
        )
    }

    fn proxy_settings_card(
        &self,
        saved: &AgentProxySettings,
        env: &ExecutionEnv,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let mode = self.editor.global_proxy_mode;
        let draft_url = self
            .editor
            .global_proxy_url_input
            .read(cx)
            .value()
            .trim()
            .to_owned();
        let draft_no_proxy = self
            .editor
            .global_proxy_no_proxy_input
            .read(cx)
            .value()
            .trim()
            .to_owned();
        let wsl_distro = match env {
            ExecutionEnv::Wsl { distro } => Some(distro.clone()),
            ExecutionEnv::Local => None,
        };
        let draft_wsl_url = self
            .editor
            .global_proxy_wsl_url_input
            .read(cx)
            .value()
            .trim()
            .to_owned();
        let saved_wsl_url = wsl_distro
            .as_deref()
            .and_then(|d| saved.wsl_urls.get(d))
            .map(|s| s.trim())
            .unwrap_or("");
        let dirty = mode != saved.mode
            || (mode == ProxyMode::Custom
                && (draft_url != saved.url.trim()
                    || draft_no_proxy != saved.no_proxy.trim()
                    || (wsl_distro.is_some() && draft_wsl_url != saved_wsl_url)));

        let mode_switcher =
            crate::ui::segmented_track().children(ProxyMode::ALL.into_iter().map(|opt| {
                let selected = opt == mode;
                crate::ui::segmented_item(
                    SharedString::from(format!("settings-global-proxy-mode-{opt:?}")),
                    selected,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.editor.proxy_detect_seq = this.editor.proxy_detect_seq.wrapping_add(1);
                    this.editor.proxy_detecting = false;
                    this.editor.global_proxy_mode = opt;
                    this.editor.proxy_feedback = None;
                    cx.notify();
                }))
                .child(opt.label_zh())
            }));

        let env_for_cancel = env.clone();
        let saved_for_cancel = saved.clone();
        let error_msg = self
            .editor
            .proxy_feedback
            .as_ref()
            .and_then(|r| r.as_ref().err())
            .cloned();

        let has_proxy_error = error_msg.is_some();

        surface_card()
            .child(setting_row_with_tip(
                "global-proxy",
                "全局网络代理",
                "统一作用于智能体的对话、探测、安装与登录（可在上方单智能体中单独覆盖）",
                mode_switcher,
            ))
            .when(mode == ProxyMode::Custom, |card| {
                let url_input_with_detect = div().w(px(280.)).max_w_full().child(
                    form_input_frame(has_proxy_error)
                        .h(px(34.))
                        .pr_1p5()
                        .gap_1()
                        .child(
                            div().flex_1().min_w_0().child(
                                Input::new(&self.editor.global_proxy_url_input)
                                    .appearance(false)
                                    .bordered(false)
                                    .px_0()
                                    .text_size(text_ui()),
                            ),
                        )
                        .child(
                            div()
                                .id("detect-system-proxy")
                                .flex_shrink_0()
                                .size(px(24.))
                                .rounded(px(RADIUS_SM))
                                .cursor_pointer()
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_color(c(if self.editor.proxy_detecting {
                                    ACCENT_BLUE
                                } else {
                                    TEXT_MUTED
                                }))
                                .hover(|s| s.bg(c(BG_HOVER)).text_color(c(TEXT_PRIMARY)))
                                .tooltip(tip(if self.editor.proxy_detecting {
                                    "正在读取系统代理…"
                                } else {
                                    "自动读取系统代理"
                                }))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.detect_system_proxy_into_editor(window, cx);
                                }))
                                .child(icon(IconName::WandSparkles, 13.5)),
                        ),
                );

                card.child(row_divider())
                    .child(setting_row_with_tip(
                        "global-proxy-url",
                        "代理地址",
                        "支持 http://、https://、socks5://，点击输入框右侧图标可自动读取系统代理",
                        url_input_with_detect,
                    ))
                    .when_some(wsl_distro.clone(), |c_inner, distro| {
                        c_inner.child(row_divider()).child(setting_row_with_tip(
                            "global-proxy-wsl",
                            "WSL 独立地址",
                            format!(
                                "仅覆盖 {distro} 环境；Mirrored 网络留空共用上方地址，NAT 模式可填宿主机 IP"
                            ),
                            div()
                                .w(px(280.))
                                .max_w_full()
                                .child(form_input(&self.editor.global_proxy_wsl_url_input, false)),
                        ))
                    })
                    .child(row_divider())
                    .child(setting_row_with_tip(
                        "global-proxy-no-proxy",
                        "免代理列表",
                        "可选，多个域名或网段用逗号分隔；已自动排除 localhost / 127.0.0.1 / ::1 保障本地 MCP 通信",
                        div()
                            .w(px(280.))
                            .max_w_full()
                            .child(form_input(&self.editor.global_proxy_no_proxy_input, false)),
                    ))
            })
            .when_some(error_msg, |card, err| {
                card.child(
                    div()
                        .px_4()
                        .py_2()
                        .bg(c(ACCENT_RED_BG))
                        .border_t_1()
                        .border_color(c(ACCENT_RED_BORDER))
                        .text_size(text_caption())
                        .text_color(c(ACCENT_RED_TEXT))
                        .child(err),
                )
            })
            .when(dirty || matches!(self.editor.proxy_feedback, Some(Ok(()))), |card| {
                card.child(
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
                                .text_size(text_caption())
                                .text_color(c(if dirty {
                                    ACCENT_AMBER
                                } else {
                                    ACCENT_GREEN
                                }))
                                .child(if dirty {
                                    "有未保存的代理更改"
                                } else {
                                    "已保存代理配置"
                                }),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .when(dirty, |d| {
                                    d.child(
                                        compact_button("cancel-global-proxy")
                                            .px_3()
                                            .label("撤销")
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.sync_global_proxy_editor(
                                                    &saved_for_cancel,
                                                    &env_for_cancel,
                                                    window,
                                                    cx,
                                                );
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        compact_primary_button("save-global-proxy")
                                            .px_3()
                                            .label("保存代理")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.save_global_proxy(cx);
                                            })),
                                    )
                                }),
                        ),
                )
            })
    }

    fn handoff_settings_card(
        &self,
        current: HandoffMode,
        auto_turns: usize,
        todo_mcp_enabled: bool,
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

        let todo_mcp_switch = Switch::new("settings-todo-mcp-enabled")
            .small()
            .accessibility_label("普通会话默认挂载需求池 MCP 工具")
            .checked(todo_mcp_enabled)
            .on_change(cx.listener(|this, enabled: &bool, _, cx| {
                let mut s = this.service.agent_settings();
                s.todo_mcp_enabled = *enabled;
                if let Err(err) = this.service.save_agent_settings(s) {
                    this.show_toast(format!("保存设置失败：{err}"), cx);
                } else {
                    this.show_toast(
                        if *enabled {
                            "已开启普通会话需求池 MCP 工具（新会话或重连后生效）"
                        } else {
                            "已关闭普通会话需求池 MCP 工具（新会话或重连后生效）"
                        },
                        cx,
                    );
                }
                cx.notify();
            }));

        let busy_delivery = self.busy_submit_delivery;
        let busy_delivery_switcher = crate::ui::segmented_track().children(
            aio_workbench::PromptDelivery::ALL.into_iter().map(|mode| {
                let selected = mode == busy_delivery;
                crate::ui::segmented_item(
                    SharedString::from(format!("settings-busy-delivery-{mode:?}")),
                    selected,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.set_busy_submit_delivery(mode, cx);
                }))
                .child(mode.short_label_zh())
            }),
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
            .child(row_divider())
            .child(setting_row_with_tip(
                "busy-enter-delivery",
                "运行中按 Enter 默认行为",
                "智能体生成期间按 Enter 的默认发送方式（Alt+M 执行另一项，也可在发送按钮下拉菜单快速切换）",
                busy_delivery_switcher,
            ))
            .child(row_divider())
            .child(setting_row_with_tip(
                "todo-mcp-enabled",
                "对话默认挂载需求池 MCP",
                "允许普通会话中的智能体直接记录、查询或更新需求池待办（新建或重连会话生效）",
                todo_mcp_switch,
            ))
    }

    fn cli_path_row(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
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

        let subtitle: Option<AnyElement> = manual.then(|| {
            Button::new("reset-path")
                .xsmall()
                .ghost()
                .label("恢复自动探测")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.editor.path = None;
                    this.editor.feedback = None;
                    this.detect_cli(cx);
                    cx.notify();
                }))
                .into_any_element()
        });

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
        let agent_proxy_url = self
            .editor
            .agent_proxy_url_input
            .read(cx)
            .value()
            .trim()
            .to_owned();
        let proxy_dirty = self.editor.agent_proxy_policy != config.proxy.policy
            || (self.editor.agent_proxy_policy == AgentProxyPolicy::Custom
                && agent_proxy_url != config.proxy.url.trim());
        let dirty = path_changed
            || self.editor.model != config.model
            || self.editor.mode != config.mode
            || self.editor.effort != config.effort
            || proxy_dirty;
        let full_access = self.editor.mode.as_deref().is_some_and(|mode| {
            Some(mode) == self.service.provider(kind).full_access_mode()
        });
        let agent_proxy_switcher = crate::ui::segmented_track().children(
            AgentProxyPolicy::ALL.into_iter().map(|policy| {
                let selected = policy == self.editor.agent_proxy_policy;
                crate::ui::segmented_item(
                    SharedString::from(format!("settings-agent-proxy-{}-{policy:?}", kind.id())),
                    selected,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.editor.agent_proxy_policy = policy;
                    this.editor.feedback = None;
                    cx.notify();
                }))
                .child(policy.label_zh())
            }),
        );

        div()
            .flex()
            .flex_col()
            .child(self.cli_path_row(cx))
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
            // Claude Code has no reasoning-effort knob.
            .when(!options.available_thought_levels.is_empty(), |d| {
                d.child(row_divider()).child(setting_row(
                    "推理强度",
                    None,
                    div().w(px(280.)).child(self.setting_choices(
                        Choice::Effort,
                        ChoiceSource::Static(options.available_thought_levels.clone()),
                        cx,
                    )),
                ))
            })
            .child(row_divider())
            .child(setting_row("网络代理", None, agent_proxy_switcher))
            .when(self.editor.agent_proxy_policy == AgentProxyPolicy::Custom, |d| {
                d.child(row_divider()).child(setting_row(
                    "独立代理地址",
                    None,
                    div()
                        .w(px(280.))
                        .max_w_full()
                        .child(form_input(&self.editor.agent_proxy_url_input, false)),
                ))
            })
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
