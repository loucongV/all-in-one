mod cli_picker;

use aio_agent::{AgentKind, AgentReport, SelectOption};
use aio_platform::ExecutionEnv;
use aio_workbench::{AgentConfig, AgentSettings};
use gpui::{
    AppContext, Context, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder as _, px,
    relative,
};
use gpui_component::{
    Disableable, Sizable,
    button::{Button, ButtonVariants},
    input::{InputEvent, InputState},
    menu::PopupMenuItem,
    switch::Switch,
};

use super::modals::form_input;
use super::workspace_sidebar::SidebarLayout;
use crate::app_view::{AioApp, DomainTab, SettingsSection};
use crate::theme::*;
use cli_picker::CliPicker;

pub struct AgentEditor {
    kind: AgentKind,
    env: ExecutionEnv,
    path: Option<String>,
    detected: Option<Result<String, String>>,
    detection_id: u64,
    picker: Option<CliPicker>,
    model: Entity<InputState>,
    mode: Option<String>,
    effort: Option<String>,
    feedback: Option<Result<(), String>>,
}

impl AgentEditor {
    pub fn new(kind: AgentKind, window: &mut Window, cx: &mut Context<AioApp>) -> Self {
        let model =
            cx.new(|cx| InputState::new(window, cx).placeholder("跟随原生模型，或输入模型 ID"));
        cx.subscribe(&model, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.editor.feedback = None;
                cx.notify();
            }
        })
        .detach();
        Self {
            kind,
            env: ExecutionEnv::Local,
            path: None,
            detected: None,
            detection_id: 0,
            picker: None,
            model,
            mode: None,
            effort: None,
            feedback: None,
        }
    }

    pub(super) fn env(&self) -> ExecutionEnv {
        self.env.clone()
    }

    fn displayed_path(&self) -> Option<&str> {
        self.path
            .as_deref()
            .or_else(|| self.detected.as_ref()?.as_deref().ok())
    }

    fn model_id(&self, cx: &gpui::App) -> Option<String> {
        let value = self.model.read(cx).value().trim().to_owned();
        (!value.is_empty()).then_some(value)
    }

    pub fn close_picker(&mut self) {
        self.picker = None;
    }
}

#[derive(Clone, Copy)]
enum Choice {
    Mode,
    Effort,
}

impl AioApp {
    pub fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_modal(cx);
        self.settings_section = SettingsSection::Agent;
        self.domain = DomainTab::Settings;
        let (kind, _) = self.current_scope();
        let env = self.current_project_env();
        self.editor.env = env.clone();
        for enabled in self.service.agent_settings().enabled() {
            self.service.refresh_agent_for_env(enabled, env.clone(), true);
        }
        self.edit_agent(kind, window, cx);
    }

    fn select_settings_env(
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
            self.service.refresh_agent_for_env(enabled, env.clone(), true);
        }
        let kind = self.editor.kind;
        self.edit_agent(kind, window, cx);
    }

    fn edit_agent(&mut self, kind: AgentKind, window: &mut Window, cx: &mut Context<Self>) {
        let settings = self.service.agent_settings();
        let config = &settings.agents[&kind];
        let env = self.editor.env();
        self.editor.kind = kind;
        self.editor.mode = config.mode.clone();
        self.editor.effort = config.effort.clone();
        self.editor.feedback = None;
        self.editor.path = config.path(&env).map(str::to_owned);
        self.editor.model.update(cx, |input, cx| {
            input.set_value(config.model.clone().unwrap_or_default(), window, cx)
        });
        self.detect_cli(cx);
        cx.notify();
    }

    // A disabled Agent can still be configured. Looking up a path must not start its CLI.
    fn detect_cli(&mut self, cx: &mut Context<Self>) {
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
        config.model = self.editor.model_id(cx);
        config.mode = self.editor.mode.clone();
        config.effort = self.editor.effort.clone();
        self.save_settings(settings, path_changed.then_some(kind), cx);
    }

    fn setting_choices(
        &self,
        choice: Choice,
        options: Vec<SelectOption>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let (id, current) = match choice {
            Choice::Mode => ("default-mode", self.editor.mode.clone()),
            Choice::Effort => ("default-effort", self.editor.effort.clone()),
        };
        let label = options
            .iter()
            .find(|o| Some(&o.value) == current.as_ref())
            .map(|o| o.name.clone())
            .unwrap_or_else(|| "跟随原生".into());
        let this = cx.entity().downgrade();
        crate::theme::matched_dropdown_menu(
            Button::new(id)
                .small()
                .outline()
                .w_full()
                .px_4()
                .h(px(34.))
                .bg(c(BG_INPUT))
                .border_color(c(BORDER_SUBTLE))
                .child(
                    div()
                        .flex()
                        .flex_1()
                        .min_w_0()
                        .items_center()
                        .justify_between()
                        .child(label)
                        .child(icon(IconName::ChevronDown, 14.).text_color(c(TEXT_SECONDARY))),
                ),
            true,
            220.,
            move |mut menu, _, _| {
                let choices = std::iter::once((None, "跟随原生".to_owned())).chain(
                    options
                        .iter()
                        .map(|o| (Some(o.value.clone()), o.name.clone())),
                );
                for (value, name) in choices {
                    let this = this.clone();
                    menu = menu.item(PopupMenuItem::new(name).checked(value == current).on_click(
                        move |_, _, cx| {
                            let _ = this.update(cx, |app, cx| {
                                match choice {
                                    Choice::Mode => app.editor.mode = value.clone(),
                                    Choice::Effort => app.editor.effort = value.clone(),
                                }
                                app.editor.feedback = None;
                                cx.notify();
                            });
                        },
                    ));
                }
                menu.max_h(px(240.)).scrollable(true)
            },
        )
    }

    fn settings_navigation(
        &self,
        layout: SidebarLayout,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let nav_item = |id: &'static str,
                        sym: IconName,
                        label: &'static str,
                        section: SettingsSection| {
            let active = self.settings_section == section;
            div()
                .id(id)
                .focusable()
                .tab_stop(true)
                .h(px(32.))
                .px_2p5()
                .rounded_md()
                .cursor_pointer()
                .bg(if active { c(BG_ACTIVE) } else { c(BG_PANEL) })
                .when(!active, |d| d.hover(|s| s.bg(c(BG_HOVER))))
                .flex()
                .items_center()
                .gap_2()
                .text_size(crate::theme::fs(13.))
                .font_weight(if active {
                    FontWeight::MEDIUM
                } else {
                    FontWeight::NORMAL
                })
                .text_color(c(if active {
                    TEXT_PRIMARY
                } else {
                    TEXT_SECONDARY
                }))
                .child(icon(sym, 14.5).text_color(c(if active {
                    ACCENT_BLUE
                } else {
                    TEXT_SECONDARY
                })))
                .child(label)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.settings_section = section;
                    if section == SettingsSection::Shortcuts {
                        this.shortcuts_search_input.update(cx, |st, cx| {
                            st.focus(window, cx);
                        });
                    }
                    cx.notify();
                }))
        };

        layout
            .panel()
            .id("settings-navigation")
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(SUBBAR_HEIGHT))
                    .px_3()
                    .flex_shrink_0()
                    .border_b_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .items_center()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(c(TEXT_SECONDARY))
                    .child("设置"),
            )
            .child(
                div()
                    .id("settings-nav-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p_2()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .px_2()
                            .pt_1()
                            .pb_0p5()
                            .text_size(crate::theme::fs(11.))
                            .text_color(c(TEXT_MUTED))
                            .child("工作台"),
                    )
                    .child(nav_item(
                        "settings-nav-agent",
                        IconName::Bot,
                        "智能体",
                        SettingsSection::Agent,
                    ))
                    .child(nav_item(
                        "settings-nav-terminal",
                        IconName::Terminal,
                        "终端",
                        SettingsSection::Terminal,
                    ))
                    .child(
                        div()
                            .px_2()
                            .pt_3()
                            .pb_0p5()
                            .text_size(fs(11.))
                            .text_color(c(TEXT_MUTED))
                            .child("通用"),
                    )
                    .child(nav_item(
                        "settings-nav-appearance",
                        IconName::ALargeSmall,
                        "外观",
                        SettingsSection::Appearance,
                    ))
                    .child(nav_item(
                        "settings-nav-shortcuts",
                        IconName::Keyboard,
                        "快捷键",
                        SettingsSection::Shortcuts,
                    )),
            )
    }

    pub fn render_settings_view(
        &self,
        sidebar: Option<SidebarLayout>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let settings = self.service.agent_settings();
        let kind = self.editor.kind;
        let env = self.editor.env();
        let config = &settings.agents[&kind];
        let project = self.current_scope().1;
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

        // Compact horizontal Provider switcher (Cursor / Cherry Studio pattern)
        let provider_cards = div()
            .w_full()
            .flex()
            .flex_wrap()
            .gap_2p5()
            .children(AgentKind::ALL.into_iter().map(|agent| {
                let enabled = settings.agents[&agent].enabled;
                let rpt = self.service.agent_report_for_env(agent, &env);
                let selected = kind == agent;
                let status = if enabled { rpt.state() } else { "已停用" };
                let dot_col = if !enabled {
                    TEXT_MUTED
                } else if rpt.probing {
                    ACCENT_BLUE
                } else if rpt.ready() {
                    ACCENT_GREEN
                } else {
                    ACCENT_AMBER
                };
                div()
                    .id(SharedString::from(format!("provider-card-{}", agent.id())))
                    .flex_1()
                    .min_w(px(200.))
                    .px_3p5()
                    .py_3()
                    .rounded_lg()
                    .cursor_pointer()
                    .bg(if selected { c(BG_CARD) } else { c(BG_PANEL) })
                    .border_1()
                    .border_color(if selected {
                        c(ACCENT_BLUE)
                    } else {
                        c(BORDER_SUBTLE)
                    })
                    .when(!selected, |d| d.hover(|s| s.bg(c(BG_HOVER))))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if this.editor.kind != agent {
                            this.edit_agent(agent, window, cx);
                        }
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2p5()
                            .min_w_0()
                            .child(agent_icon(agent, 22.))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_0p5()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .text_size(crate::theme::fs(13.))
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
                                                    .text_size(crate::theme::fs(11.))
                                                    .text_color(c(TEXT_MUTED))
                                                    .truncate()
                                                    .child(status),
                                            ),
                                    ),
                            ),
                    )
                    .when(settings.default == agent, |d| {
                        d.child(
                            div()
                                .flex_shrink_0()
                                .px_1p5()
                                .py(px(1.5))
                                .rounded_sm()
                                .bg(c(ACCENT_BLUE_BG))
                                .text_size(crate::theme::fs(10.5))
                                .text_color(c(ACCENT_BLUE))
                                .child("默认"),
                        )
                    })
            }));

        let problem = if let Some(error) = &report.health.error {
            Some((ACCENT_RED, error.clone()))
        } else if report.health.signed_in == Some(false) {
            Some((
                ACCENT_AMBER,
                format!("请在当前环境运行 {} login 后重试。", kind.id()),
            ))
        } else {
            None
        };

        let refresh = (config.enabled && problem.is_none()).then(|| {
            Button::new("refresh-native")
                .xsmall()
                .ghost()
                .icon(IconName::RefreshCw)
                .accessibility_label("刷新环境与用量")
                .tooltip("刷新环境与用量")
                .loading(report.probing)
                .disabled(report.probing)
                .on_click(cx.listener(|this, _, _, cx| this.refresh_settings_agent(cx)))
        });

        let provider_header = div()
            .px_4()
            .py_3()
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
                    .child(agent_icon(kind, 24.))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_0p5()
                            .min_w_0()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(c(TEXT_PRIMARY))
                                    .child(kind.name()),
                            )
                            .child(
                                div()
                                    .text_size(crate::theme::fs(11.5))
                                    .text_color(c(TEXT_MUTED))
                                    .truncate()
                                    .child(format!(
                                        "{protocol}{version} · {}",
                                        env.label()
                                    )),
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
                        d.child(
                            div()
                                .px_2()
                                .py(px(2.))
                                .rounded_sm()
                                .bg(c(ACCENT_BLUE_BG))
                                .text_size(crate::theme::fs(11.))
                                .text_color(c(ACCENT_BLUE))
                                .child("默认智能体"),
                        )
                    })
                    .when(!is_default && config.enabled, |d| {
                        d.child(
                            action_button(SharedString::from(format!("default-{}", kind.id())))
                                .secondary()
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
                                    .text_size(crate::theme::fs(11.5))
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

        let detail = div()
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
                    .items_end()
                    .justify_between()
                    .gap_4()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_lg()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(c(TEXT_PRIMARY))
                                    .child("智能体"),
                            )
                            .child(hint("管理 AI 智能体接入、CLI 路径与新会话默认参数。")),
                    )
                    .when(env_options.len() > 1, |d| {
                        d.child(
                            div()
                                .flex_shrink_0()
                                .p(px(2.5))
                                .rounded_lg()
                                .bg(c(BG_PANEL))
                                .border_1()
                                .border_color(c(BORDER_SUBTLE))
                                .flex()
                                .items_center()
                                .gap_1()
                                .children(env_options.into_iter().map(|(opt_env, opt_label)| {
                                    let active = opt_env == env;
                                    div()
                                        .id(SharedString::from(format!(
                                            "settings-env-{}",
                                            opt_env.label()
                                        )))
                                        .px_2p5()
                                        .py(px(4.0))
                                        .rounded_md()
                                        .cursor_pointer()
                                        .bg(if active { c(BG_ACTIVE) } else { c(BG_PANEL) })
                                        .when(!active, |s| s.hover(|h| h.bg(c(BG_HOVER))))
                                        .text_xs()
                                        .font_weight(if active {
                                            FontWeight::MEDIUM
                                        } else {
                                            FontWeight::NORMAL
                                        })
                                        .text_color(c(if active {
                                            TEXT_PRIMARY
                                        } else {
                                            TEXT_SECONDARY
                                        }))
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.select_settings_env(opt_env.clone(), window, cx);
                                        }))
                                        .child(opt_label)
                                })),
                        )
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
                            .rounded_md()
                            .bg(c(ACCENT_RED_BG))
                            .border_1()
                            .border_color(c(ACCENT_RED))
                            .text_xs()
                            .text_color(c(ACCENT_RED))
                            .child(message),
                    )
                },
            )
            .when_some(
                problem.filter(|_| !path_changed),
                |d, (color, message)| {
                    d.child(
                        div()
                            .px_3p5()
                            .py_2p5()
                            .rounded_lg()
                            .bg(c(BG_PANEL))
                            .border_1()
                            .border_color(c(color))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_3()
                            .child(div().flex_1().min_w_0().text_color(c(color)).child(message))
                            .child(
                                action_button("retry-agent")
                                    .secondary()
                                    .flex_shrink_0()
                                    .label(if report.probing { "重试中…" } else { "重试" })
                                    .disabled(report.probing)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.refresh_settings_agent(cx)
                                    })),
                            ),
                    )
                },
            )
            .child(
                div()
                    .w_full()
                    .rounded_xl()
                    .bg(c(BG_PANEL))
                    .border_1()
                    .border_color(c(BORDER_SUBTLE))
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .child(provider_header)
                    .child(self.general_settings(config, path_changed, cx)),
            )
            .child(self.native_details(config.enabled, project.as_deref(), report, refresh));

        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .bg(c(BG_CANVAS))
            .flex()
            .text_xs()
            .text_color(c(TEXT_PRIMARY))
            .when_some(sidebar, |d, layout| {
                d.child(self.settings_navigation(layout, cx))
            })
            .child(
                div()
                    .id(SharedString::from(format!(
                        "settings-scroll-{:?}-{}",
                        self.settings_section,
                        kind.id()
                    )))
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .overflow_y_scroll()
                    .child(match self.settings_section {
                        SettingsSection::Agent => detail.into_any_element(),
                        SettingsSection::Terminal => self.terminal_options(cx),
                        SettingsSection::Appearance => self.render_appearance_settings_page(cx),
                        SettingsSection::Shortcuts => self.render_shortcuts_settings_page(cx),
                    }),
            )
    }

    fn render_appearance_settings_page(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let effective = self.effective_ui_font_size(cx);
        let is_auto = self.ui_font_size.is_none();
        let pct = ((f32::from(effective) / f32::from(UI_FONT_SIZE_DEFAULT)) * 100.0).round() as u32;
        let presets: &[(Option<u8>, &str)] = &[
            (None, "自动适配"),
            (Some(13), "紧凑 13px"),
            (Some(14), "小屏 14px"),
            (Some(16), "标准 16px"),
            (Some(18), "大屏 18px"),
            (Some(20), "超大 20px"),
        ];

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
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_size(fs(18.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(TEXT_PRIMARY))
                            .child("外观"),
                    )
                    .child(
                        div()
                            .text_size(fs(12.5))
                            .text_color(c(TEXT_MUTED))
                            .child("调整全局界面文字与阅读列缩放，适配大屏和高分辨率显示器"),
                    ),
            )
            .child(
                div()
                    .rounded_xl()
                    .bg(c(BG_PANEL))
                    .border_1()
                    .border_color(c(BORDER_SUBTLE))
                    .p_4()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_4()
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_0p5()
                                    .child(
                                        div()
                                            .text_size(fs(13.5))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(c(TEXT_PRIMARY))
                                            .child("界面字号"),
                                    )
                                    .child(
                                        div()
                                            .text_size(fs(12.))
                                            .text_color(c(TEXT_MUTED))
                                            .child(format!(
                                                "当前 {effective}px（{pct}%{}），也可使用 Ctrl+= / Ctrl+- / Ctrl+0 快速缩放",
                                                if is_auto { " · 按屏幕分辨率自动" } else { "" }
                                            )),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .child(
                                        action_button("ui-font-dec")
                                            .secondary()
                                            .disabled(effective <= UI_FONT_SIZE_MIN)
                                            .label("A-")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.step_ui_font_size(-1, cx);
                                            })),
                                    )
                                    .child(
                                        div()
                                            .min_w(px(52.))
                                            .text_center()
                                            .text_size(fs(12.5))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(c(TEXT_PRIMARY))
                                            .child(format!("{effective}px")),
                                    )
                                    .child(
                                        action_button("ui-font-inc")
                                            .secondary()
                                            .disabled(effective >= UI_FONT_SIZE_MAX)
                                            .label("A+")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.step_ui_font_size(1, cx);
                                            })),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .children(presets.iter().enumerate().map(|(i, (target, label))| {
                                let selected = match target {
                                    None => is_auto,
                                    Some(v) => !is_auto && *v == effective,
                                };
                                let value = *target;
                                div()
                                    .id(SharedString::from(format!("ui-font-preset-{i}")))
                                    .px_3()
                                    .py_1p5()
                                    .rounded_md()
                                    .cursor_pointer()
                                    .bg(if selected {
                                        c(ACCENT_BLUE_BG)
                                    } else {
                                        c(BG_CARD)
                                    })
                                    .border_1()
                                    .border_color(if selected {
                                        c(ACCENT_BLUE)
                                    } else {
                                        c(BORDER_SUBTLE)
                                    })
                                    .when(!selected, |d| d.hover(|s| s.bg(c(BG_HOVER))))
                                    .text_size(fs(12.))
                                    .text_color(if selected {
                                        c(ACCENT_BLUE)
                                    } else {
                                        c(TEXT_SECONDARY)
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.set_ui_font_size(value, cx);
                                    }))
                                    .child(*label)
                            })),
                    )
                    .child(
                        div()
                            .rounded_lg()
                            .bg(c(BG_CANVAS))
                            .border_1()
                            .border_color(c(BORDER_SUBTLE))
                            .px_3p5()
                            .py_3()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(c(TEXT_PRIMARY))
                                    .child("预览：智能体对话与侧边栏文字将按当前字号同步缩放"),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(c(TEXT_MUTED))
                                    .child("终端字号可在「设置 → 终端」单独调节，互不干扰。"),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn cli_path_row(
        &self,
        path_only: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let manual = self.editor.path.is_some();
        let path = self
            .editor
            .displayed_path()
            .unwrap_or(if self.editor.detected.is_none() {
                "正在探测…"
            } else {
                "未找到可执行文件，请手动选择"
            })
            .to_owned();

        let subtitle = div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .text_size(crate::theme::fs(11.5))
                    .text_color(c(TEXT_MUTED))
                    .child(if manual { "手动指定路径" } else { "自动探测路径" }),
            )
            .when(
                path_only && !manual && matches!(self.editor.detected, Some(Err(_))),
                |d| {
                    d.child(
                        Button::new("retry-cli-path")
                            .xsmall()
                            .ghost()
                            .label("重试")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.detect_cli(cx);
                                cx.notify();
                            })),
                    )
                },
            )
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
            });

        let control = div()
            .w(px(340.))
            .max_w_full()
            .flex()
            .items_center()
            .gap_1p5()
            .child(
                div()
                    .id("cli-location")
                    .flex_1()
                    .min_w_0()
                    .h(px(34.))
                    .px_2p5()
                    .rounded_md()
                    .border_1()
                    .border_color(c(BORDER_SUBTLE))
                    .bg(c(BG_INPUT))
                    .cursor_pointer()
                    .hover(|s| s.border_color(c(BORDER_STRONG)))
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(icon(IconName::Terminal, 13.5).text_color(c(TEXT_SECONDARY)))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_ellipsis_middle()
                            .child(path.clone()),
                    )
                    .tooltip(path_tooltip(
                        if !manual && let Some(Err(message)) = &self.editor.detected {
                            message.clone()
                        } else {
                            path
                        },
                    ))
                    .on_click(cx.listener(|this, _, window, cx| this.open_cli_picker(window, cx))),
            )
            .child(
                action_button("change-cli")
                    .secondary()
                    .h(px(34.))
                    .icon(IconName::FolderOpen)
                    .label("修改")
                    .accessibility_label("修改 CLI 路径")
                    .on_click(cx.listener(|this, _, window, cx| this.open_cli_picker(window, cx))),
            );

        setting_row("CLI 可执行路径", subtitle, control)
    }

    fn general_settings(
        &self,
        config: &AgentConfig,
        path_changed: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let kind = self.editor.kind;
        let options = self.service.provider(kind).options();
        let dirty = path_changed
            || self.editor.model_id(cx) != config.model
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
                div()
                    .text_size(crate::theme::fs(11.5))
                    .text_color(c(if full_access {
                        ACCENT_AMBER
                    } else {
                        TEXT_MUTED
                    }))
                    .child(if full_access {
                        "新会话将自动执行命令和修改文件，请仅在可信环境启用"
                    } else {
                        "仅作用于新建会话，已有会话保留原参数"
                    }),
                div()
                    .w(px(280.))
                    .child(self.setting_choices(Choice::Mode, options.available_modes, cx)),
            ))
            .child(row_divider())
            .child(setting_row(
                "默认模型",
                div()
                    .text_size(crate::theme::fs(11.5))
                    .text_color(c(TEXT_MUTED))
                    .child("留空则跟随 CLI 原生默认模型"),
                div().w(px(280.)).child(form_input(&self.editor.model, false)),
            ))
            .child(row_divider())
            .child(setting_row(
                "推理强度",
                div()
                    .text_size(crate::theme::fs(11.5))
                    .text_color(c(TEXT_MUTED))
                    .child("控制新建会话的默认思考深度"),
                div().w(px(280.)).child(self.setting_choices(
                    Choice::Effort,
                    options.available_thought_levels,
                    cx,
                )),
            ))
            .when(dirty || matches!(self.editor.feedback, Some(Ok(_))), |d| {
                d.child(
                    div()
                        .px_4()
                        .py_2p5()
                        .bg(c(BG_CHROME))
                        .border_t_1()
                        .border_color(c(BORDER_SUBTLE))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .text_size(crate::theme::fs(11.5))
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
                                        action_button("cancel-settings")
                                            .secondary()
                                            .label("撤销")
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.edit_agent(kind, window, cx)
                                            })),
                                    )
                                    .child(
                                        action_button("save-agent")
                                            .primary()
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

    fn native_details(
        &self,
        enabled: bool,
        project: Option<&str>,
        report: AgentReport,
        refresh: Option<Button>,
    ) -> impl IntoElement + use<> {
        let mut commands = self.service.agent_commands(self.editor.kind, project);
        commands.extend(report.commands);
        commands.extend(crate::app_view::default_meta_commands());
        commands.extend(super::commands::agent_actions(
            self.service.provider(self.editor.kind).commands(),
            false,
        ));
        commands.sort_by(|a, b| a.name.cmp(&b.name));
        commands.dedup_by(|a, b| a.name == b.name);
        let groups = report.quota.map(|q| q.groups).unwrap_or_default();
        let empty = if report.probing {
            "正在探测…"
        } else if !enabled {
            "启用后可探测"
        } else {
            "暂无可用数据"
        };
        let health = &report.health;
        let state = if !enabled {
            "已停用"
        } else if health.signed_in == Some(true) {
            "已登录"
        } else if health.signed_in == Some(false) {
            "未登录"
        } else {
            empty
        };
        let environment_header = div()
            .flex()
            .items_center()
            .justify_between()
            .child("原生环境与配额")
            .when_some(refresh, |d, button| d.child(button));
        div()
            .flex()
            .flex_col()
            .gap_4()
            .children(
                report
                    .warnings
                    .into_iter()
                    .map(|warning| div().text_color(c(ACCENT_AMBER)).child(warning)),
            )
            .child(
                section(environment_header)
                    .child(hint(format!(
                        "配置目录  {}",
                        report.config_dir.as_deref().unwrap_or("—")
                    )))
                    .child(hint(format!(
                        "账户  {}",
                        health.tier_name.as_deref().unwrap_or(state)
                    )))
                    .when(groups.is_empty(), |d| {
                        d.child(hint(format!("配额  {empty}")))
                    })
                    .children(groups.into_iter().map(|group| {
                        div().flex().flex_col().gap_2().child(group.name).children(
                            group.buckets.into_iter().map(|bucket| {
                                let remaining = bucket.remaining_fraction.clamp(0., 1.) as f32;
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .child(hint(format!(
                                        "{} · 剩余 {:.0}%",
                                        bucket.name,
                                        remaining * 100.
                                    )))
                                    .child(div().h(px(4.)).rounded_full().bg(c(BG_ACTIVE)).child(
                                        div().h_full().w(relative(remaining)).rounded_full().bg(c(
                                            if remaining < 0.15 {
                                                ACCENT_AMBER
                                            } else {
                                                ACCENT_GREEN
                                            },
                                        )),
                                    ))
                            }),
                        )
                    })),
            )
            .child(
                section(format!("MCP 服务器 · {}", report.servers.len()))
                    .when(report.servers.is_empty(), |d| d.child(hint(empty)))
                    .children(report.servers.into_iter().map(|server| {
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_2()
                            .child(server.name)
                            .child(hint(format!(
                                "{} · {} · {}",
                                server.transport, server.source, server.target
                            )))
                    })),
            )
            .child(
                section(format!("Skills 与斜杠命令 · {}", commands.len()))
                    .when(commands.is_empty(), |d| {
                        d.child(hint(if enabled && !report.probing {
                            "暂无命令，部分命令需要先连接会话。"
                        } else {
                            empty
                        }))
                    })
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_2()
                            .children(commands.into_iter().map(|command| {
                                let name = crate::app_view::command_text(&command.name);
                                div()
                                    .rounded_md()
                                    .px_2()
                                    .py_1()
                                    .bg(c(BG_ACTIVE))
                                    .child(name)
                            })),
                    ),
            )
    }
}

fn path_tooltip(path: String) -> impl Fn(&mut Window, &mut gpui::App) -> gpui::AnyView {
    move |window, cx| {
        gpui_component::tooltip::Tooltip::new(path.clone())
            .max_w(px(460.))
            .build(window, cx)
    }
}

fn setting_row(
    title: &'static str,
    subtitle: impl IntoElement,
    control: impl IntoElement,
) -> gpui::Div {
    div()
        .px_4()
        .py_3()
        .flex()
        .items_center()
        .justify_between()
        .gap_4()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap_0p5()
                .child(
                    div()
                        .text_size(crate::theme::fs(13.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(c(TEXT_PRIMARY))
                        .child(title),
                )
                .child(subtitle),
        )
        .child(div().flex_shrink_0().child(control))
}

fn row_divider() -> gpui::Div {
    div().mx_4().h_px().bg(c(BORDER_SUBTLE))
}

fn section(title: impl IntoElement) -> gpui::Div {
    div()
        .w_full()
        .p_4()
        .bg(c(BG_PANEL))
        .rounded_xl()
        .border_1()
        .border_color(c(BORDER_SUBTLE))
        .flex()
        .flex_col()
        .gap_2p5()
        .child(
            div()
                .text_sm()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child(title),
        )
}

fn hint(text: impl Into<String>) -> gpui::Div {
    div().text_color(c(TEXT_SECONDARY)).child(text.into())
}
