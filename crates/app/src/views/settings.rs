mod cli_picker;

use aio_agent::{AgentKind, SelectOption};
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
    ActiveTheme as _, Disableable, Sizable,
    button::{Button, ButtonVariants},
    menu::PopupMenuItem,
    switch::Switch,
};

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
    model: Option<String>,
    mode: Option<String>,
    effort: Option<String>,
    feedback: Option<Result<(), String>>,
}

impl AgentEditor {
    pub fn new(kind: AgentKind, _window: &mut Window, _cx: &mut Context<AioApp>) -> Self {
        Self {
            kind,
            env: ExecutionEnv::Local,
            path: None,
            detected: None,
            detection_id: 0,
            picker: None,
            model: None,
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

    pub fn close_picker(&mut self) {
        self.picker = None;
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Choice {
    Mode,
    Model,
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
            self.service
                .refresh_agent_for_env(enabled, env.clone(), false);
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
            self.service
                .refresh_agent_for_env(enabled, env.clone(), false);
        }
        let kind = self.editor.kind;
        self.edit_agent(kind, window, cx);
    }

    fn edit_agent(&mut self, kind: AgentKind, _window: &mut Window, cx: &mut Context<Self>) {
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
        options: Vec<SelectOption>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let (id, current) = match choice {
            Choice::Mode => ("default-mode", self.editor.mode.clone()),
            Choice::Model => ("default-model", self.editor.model.clone()),
            Choice::Effort => ("default-effort", self.editor.effort.clone()),
        };
        let label = current
            .as_ref()
            .map(|val| {
                options
                    .iter()
                    .find(|o| &o.value == val)
                    .map(|o| o.name.clone())
                    .unwrap_or_else(|| val.clone())
            })
            .unwrap_or_else(|| "跟随原生".into());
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
                let mut choices: Vec<(Option<String>, String)> =
                    vec![(None, "跟随原生".to_owned())];
                for o in &options {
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
                if choice == Choice::Model && options.is_empty() && current.is_none() {
                    menu = menu.separator().item(
                        PopupMenuItem::new("连接会话或刷新后加载可用模型").disabled(true),
                    );
                }
                menu.max_h(px(280.)).scrollable(true)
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
            crate::ui::sidebar_selectable_row(id, active)
                .focusable()
                .tab_stop(true)
                .w_full()
                .h(px(32.))
                .px_2p5()
                .flex()
                .items_center()
                .gap_2p5()
                .text_size(text_ui())
                .font_weight(if active {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::NORMAL
                })
                .text_color(c(if active {
                    TEXT_PRIMARY
                } else {
                    TEXT_SECONDARY
                }))
                .child(icon(sym, 14.).text_color(c(if active {
                    ACCENT_BLUE
                } else {
                    TEXT_MUTED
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
                    .flex()
                    .items_center()
                    .text_size(text_ui())
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(c(TEXT_PRIMARY))
                    .child("设置"),
            )
            .child(
                div()
                    .id("settings-nav-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px_2()
                    .pb_2()
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .child(
                        div()
                            .px_2p5()
                            .pt_1()
                            .pb_1()
                            .text_size(text_caption())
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
                        "settings-nav-remote",
                        IconName::MessagesSquare,
                        "远程控制",
                        SettingsSection::Remote,
                    ))
                    .child(nav_item(
                        "settings-nav-terminal",
                        IconName::Terminal,
                        "终端",
                        SettingsSection::Terminal,
                    ))
                    .child(
                        div()
                            .px_2p5()
                            .pt_3()
                            .pb_1()
                            .text_size(text_caption())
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

        let status_strip = (!path_changed).then(|| {
            let install_card = self.onboarding.card(kind);
            let is_installing_here = install_card.env == env
                && install_card.phase == crate::views::onboarding::InstallPhase::Installing;
            let live_logs: Vec<String> = if install_card.env == env {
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

            let (strip_bg, icon_name, icon_color, text_color, message) = if is_installing_here {
                (
                    ACCENT_BLUE_BG,
                    IconName::Download,
                    ACCENT_BLUE,
                    ACCENT_BLUE_TEXT,
                    format!("正在 {} 中安装 {}…", env.label(), kind.name()),
                )
            } else if is_missing {
                (
                    BG_CHROME,
                    IconName::Info,
                    TEXT_MUTED,
                    TEXT_SECONDARY,
                    format!("当前环境未检测到 {} CLI", kind.name()),
                )
            } else if needs_login {
                (
                    ACCENT_AMBER_BG,
                    IconName::TriangleAlert,
                    ACCENT_AMBER,
                    ACCENT_AMBER,
                    format!("{} 尚未登录", kind.name()),
                )
            } else {
                let err = runtime_error?;
                (
                    ACCENT_RED_BG,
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
                    .w_full()
                    .px_4()
                    .py_2p5()
                    .bg(c(strip_bg))
                    .border_b_1()
                    .border_color(c(BORDER_SUBTLE))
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
                                    .gap_2()
                                    .child(
                                        icon(icon_name, 14.)
                                            .flex_shrink_0()
                                            .text_color(c(icon_color)),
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
                                    .gap_1p5()
                                    .when(is_missing && !is_installing_here, |row| {
                                        row.child(
                                            action_button("settings-one-click-install")
                                                .secondary()
                                                .h(px(26.))
                                                .px_2p5()
                                                .border_1()
                                                .border_color(c(BORDER_SUBTLE))
                                                .text_size(text_caption())
                                                .icon(IconName::Download)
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
                                            action_button("settings-cancel-install")
                                                .secondary()
                                                .h(px(26.))
                                                .px_2p5()
                                                .border_1()
                                                .border_color(c(BORDER_SUBTLE))
                                                .text_size(text_caption())
                                                .label("取消安装")
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.cancel_agent_install(kind, cx);
                                                })),
                                        )
                                    })
                                    .when(needs_login && !is_installing_here, |row| {
                                        row.child(
                                            action_button("settings-login-terminal")
                                                .primary()
                                                .h(px(26.))
                                                .px_2p5()
                                                .text_size(text_caption())
                                                .icon(IconName::Terminal)
                                                .label("立即登录")
                                                .on_click(cx.listener(
                                                    move |this, _, window, cx| {
                                                        this.launch_agent_login_in_terminal(
                                                            kind,
                                                            login_env.clone(),
                                                            resolved_bin.clone(),
                                                            window,
                                                            cx,
                                                        );
                                                    },
                                                )),
                                        )
                                    })
                                    .when(!is_installing_here, |row| {
                                        row.child(
                                            Button::new("retry-agent")
                                                .xsmall()
                                                .ghost()
                                                .icon(IconName::RefreshCw)
                                                .tooltip("重新检测")
                                                .loading(report.probing)
                                                .disabled(report.probing)
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.refresh_settings_agent(cx)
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
                                .text_size(fs(10.5))
                                .text_color(c(TEXT_SECONDARY))
                                .flex()
                                .flex_col()
                                .gap_0p5()
                                .children(live_logs.into_iter().map(|line| div().child(line))),
                        )
                    }),
            )
        })
        .flatten();

        let refresh = (config.enabled && status_strip.is_none()).then(|| {
            Button::new("refresh-cli-status")
                .xsmall()
                .ghost()
                .icon(IconName::RefreshCw)
                .accessibility_label("重新检测 CLI 状态")
                .tooltip("重新检测 CLI 状态")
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
                    .when_some(refresh, |d, button| d.child(button))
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
                    .items_center()
                    .justify_between()
                    .gap_4()
                    .child(
                        div()
                            .text_lg()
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
                    .when_some(status_strip, |card, strip| card.child(strip))
                    .child(self.general_settings(config, path_changed, cx)),
            )
            .child(self.handoff_settings_card(settings.handoff_mode, settings.handoff_auto_turns, cx));

        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .bg(c(crate::theme::BG_CHROME))
            .flex()
            .text_xs()
            .text_color(c(TEXT_PRIMARY))
            .when_some(sidebar, |d, layout| {
                d.child(self.settings_navigation(layout, cx))
            })
            .child(
                crate::ui::island_surface().child(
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
                            SettingsSection::Remote => self.render_remote_settings_page(cx),
                            SettingsSection::Terminal => self.terminal_options(cx),
                            SettingsSection::Appearance => self.render_appearance_settings_page(cx),
                            SettingsSection::Shortcuts => self.render_shortcuts_settings_page(cx),
                        }),
                ),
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

        let threshold_stepper = crate::ui::segmented_track()
            .child(
                Button::new("handoff-turns-dec")
                    .xsmall()
                    .ghost()
                    .h(px(24.))
                    .w(px(26.))
                    .disabled(turns <= AUTO_SUMMARIZE_TURN_THRESHOLD_MIN)
                    .icon(IconName::Minus)
                    .tooltip("减少触发轮数")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Err(err) =
                            this.service.set_handoff_auto_turns(turns.saturating_sub(1))
                        {
                            this.show_toast(format!("保存轮数阈值失败：{err}"), cx);
                        } else {
                            cx.notify();
                        }
                    })),
            )
            .child(
                div()
                    .min_w(px(56.))
                    .px_1p5()
                    .text_center()
                    .text_size(text_caption())
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(c(TEXT_PRIMARY))
                    .child(format!("{turns} 轮")),
            )
            .child(
                Button::new("handoff-turns-inc")
                    .xsmall()
                    .ghost()
                    .h(px(24.))
                    .w(px(26.))
                    .disabled(turns >= AUTO_SUMMARIZE_TURN_THRESHOLD_MAX)
                    .icon(IconName::Plus)
                    .tooltip("增加触发轮数")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Err(err) =
                            this.service.set_handoff_auto_turns(turns.saturating_add(1))
                        {
                            this.show_toast(format!("保存轮数阈值失败：{err}"), cx);
                        } else {
                            cx.notify();
                        }
                    })),
            );

        div()
            .w_full()
            .rounded_xl()
            .bg(c(BG_PANEL))
            .border_1()
            .border_color(c(BORDER_SUBTLE))
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(setting_row("跨 Agent 上下文交接", None, switcher))
            .when(current == HandoffMode::Auto, |card| {
                card.child(row_divider()).child(setting_row(
                    "自动总结触发阈值",
                    None,
                    threshold_stepper,
                ))
            })
    }

    fn render_appearance_settings_page(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let effective = self.effective_ui_font_size(cx);
        let is_auto = self.ui_font_size.is_none();
        let pct = ((f32::from(effective) / f32::from(UI_FONT_SIZE_DEFAULT)) * 100.0).round() as u32;
        let presets: &[(Option<u8>, &str)] = &[
            (None, "自动"),
            (Some(15), "紧凑"),
            (Some(16), "标准"),
            (Some(17), "舒适"),
            (Some(18), "大号"),
        ];

        let preset_switcher = crate::ui::segmented_track().children(
            presets.iter().enumerate().map(|(i, (target, label))| {
                let selected = match target {
                    None => is_auto,
                    Some(v) => !is_auto && *v == effective,
                };
                let value = *target;
                crate::ui::segmented_item(
                    SharedString::from(format!("ui-font-preset-{i}")),
                    selected,
                )
                .h(px(26.))
                .px_3()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.set_ui_font_size(value, cx);
                }))
                .child(*label)
            }),
        );

        let stepper = div()
            .flex()
            .items_center()
            .gap_2()
            .when(!is_auto, |row| {
                row.child(
                    Button::new("ui-font-reset")
                        .xsmall()
                        .ghost()
                        .label("恢复自动")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.set_ui_font_size(None, cx);
                        })),
                )
            })
            .child(
                crate::ui::segmented_track()
                    .child(
                        Button::new("ui-font-dec")
                            .xsmall()
                            .ghost()
                            .h(px(24.))
                            .w(px(26.))
                            .disabled(effective <= UI_FONT_SIZE_MIN)
                            .icon(IconName::Minus)
                            .tooltip("缩小字号 (Ctrl+-)")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.step_ui_font_size(-1, cx);
                            })),
                    )
                    .child(
                        div()
                            .min_w(px(78.))
                            .px_2()
                            .h(px(24.))
                            .rounded(px(crate::theme::RADIUS_SM + 1.0))
                            .bg(c(BG_CARD))
                            .shadow(crate::ui::tactile_shadow())
                            .flex()
                            .items_center()
                            .justify_center()
                            .font_family("JetBrains Mono")
                            .text_size(crate::theme::text_caption())
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(c(TEXT_PRIMARY))
                            .child(format!("{effective}px · {pct}%")),
                    )
                    .child(
                        Button::new("ui-font-inc")
                            .xsmall()
                            .ghost()
                            .h(px(24.))
                            .w(px(26.))
                            .disabled(effective >= UI_FONT_SIZE_MAX)
                            .icon(IconName::Plus)
                            .tooltip("放大字号 (Ctrl+=)")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.step_ui_font_size(1, cx);
                            })),
                    ),
            );

        let cur_theme = self.theme_mode;
        let render_theme_card = |id: &'static str,
                                 target: aio_workbench::UiThemeMode,
                                 title: &'static str,
                                 tag: &'static str,
                                 preview_bg: u32,
                                 preview_side: u32,
                                 preview_card: u32,
                                 preview_border: u32,
                                 preview_cta: u32,
                                 preview_cta_fg: u32,
                                 preview_accent: u32,
                                 preview_ink: u32,
                                 preview_muted: u32,
                                 cx: &mut Context<Self>| {
            let active = cur_theme == target;
            div()
                .id(id)
                .flex_1()
                .min_w_0()
                .p_3()
                .rounded_xl()
                .cursor_pointer()
                .bg(if active { c(BG_CARD) } else { c(BG_PANEL) })
                .border_1()
                .border_color(if active {
                    c(ACCENT_BLUE)
                } else {
                    c(BORDER_SUBTLE)
                })
                .hover(|s| {
                    s.border_color(if active {
                        c(ACCENT_BLUE)
                    } else {
                        c(BORDER_STRONG)
                    })
                })
                .flex()
                .flex_col()
                .gap_2p5()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.set_theme_mode(target, cx);
                }))
                .child(
                    // Mini interactive UI swatch preview (always renders true palette colors)
                    div()
                        .w_full()
                        .h(px(88.))
                        .rounded_lg()
                        .overflow_hidden()
                        .bg(c(preview_bg))
                        .border_1()
                        .border_color(c(preview_border))
                        .flex()
                        .child(
                            // Mini sidebar
                            div()
                                .w(px(64.))
                                .h_full()
                                .bg(c(preview_side))
                                .border_r_1()
                                .border_color(c(preview_border))
                                .p_2()
                                .flex()
                                .flex_col()
                                .gap_1p5()
                                .child(
                                    div()
                                        .w_full()
                                        .h(px(14.))
                                        .rounded_sm()
                                        .bg(c(preview_cta))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .child(
                                            div()
                                                .w(px(24.))
                                                .h(px(3.))
                                                .rounded_full()
                                                .bg(c(preview_cta_fg)),
                                        ),
                                )
                                .child(
                                    div()
                                        .w(px(36.))
                                        .h(px(4.))
                                        .rounded_full()
                                        .bg(c(preview_ink)),
                                )
                                .child(
                                    div()
                                        .w(px(28.))
                                        .h(px(4.))
                                        .rounded_full()
                                        .bg(c(preview_muted)),
                                )
                                .child(
                                    div()
                                        .w(px(32.))
                                        .h(px(4.))
                                        .rounded_full()
                                        .bg(c(preview_muted)),
                                ),
                        )
                        .child(
                            // Mini stage + elevated card
                            div()
                                .flex_1()
                                .min_w_0()
                                .p_2p5()
                                .flex()
                                .flex_col()
                                .justify_between()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_1p5()
                                        .child(
                                            div()
                                                .size(px(6.))
                                                .rounded_full()
                                                .bg(c(preview_accent)),
                                        )
                                        .child(
                                            div()
                                                .w(px(56.))
                                                .h(px(5.))
                                                .rounded_full()
                                                .bg(c(preview_ink)),
                                        ),
                                )
                                .child(
                                    div()
                                        .w_full()
                                        .p_2()
                                        .rounded_md()
                                        .bg(c(preview_card))
                                        .border_1()
                                        .border_color(c(preview_border))
                                        .flex()
                                        .flex_col()
                                        .gap_1()
                                        .child(
                                            div()
                                                .w(px(74.))
                                                .h(px(4.))
                                                .rounded_full()
                                                .bg(c(preview_ink)),
                                        )
                                        .child(
                                            div()
                                                .w(px(48.))
                                                .h(px(4.))
                                                .rounded_full()
                                                .bg(c(preview_muted)),
                                        ),
                                ),
                        ),
                )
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
                                .child(
                                    div()
                                        .text_size(fs(13.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(c(TEXT_PRIMARY))
                                        .child(title),
                                )
                                .child(
                                    div()
                                        .font_family("JetBrains Mono")
                                        .text_size(fs(10.5))
                                        .text_color(c(TEXT_MUTED))
                                        .child(tag),
                                ),
                        )
                        .when(active, |d| {
                            d.child(
                                div()
                                    .size(px(18.))
                                    .rounded_full()
                                    .bg(c(ACCENT_BLUE))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(
                                        icon(IconName::Check, 12.)
                                            .text_color(c(crate::theme::TEXT_ON_PRIMARY)),
                                    ),
                            )
                        }),
                )
        };

        div()
            .w_full()
            .max_w(px(760.))
            .mx_auto()
            .px_6()
            .py_6()
            .flex()
            .flex_col()
            .gap_5()
            .child(
                div()
                    .text_lg()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(c(TEXT_PRIMARY))
                    .child("外观"),
            )
            .child(
                crate::ui::surface_card()
                    .p_4()
                    .gap_3()
                    .child(
                        div()
                            .text_size(text_ui())
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(TEXT_PRIMARY))
                            .child("界面主题"),
                    )
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .gap_3()
                            .child(render_theme_card(
                                "theme-swatch-dark",
                                aio_workbench::UiThemeMode::Dark,
                                "深色",
                                "Graphite Dark",
                                0x111215,
                                0x16171B,
                                0x1E2026,
                                0x2A2D36,
                                0xE8EAF0,
                                0x131417,
                                0x5EC293,
                                0xECEEF2,
                                0x69707E,
                                cx,
                            ))
                            .child(render_theme_card(
                                "theme-swatch-light",
                                aio_workbench::UiThemeMode::Light,
                                "亮色",
                                "Pure Light",
                                0xFFFFFF,
                                0xF7F7F8,
                                0xFFFFFF,
                                0xE4E4E7,
                                0x0D0D0D,
                                0xFFFFFF,
                                0x10A37F,
                                0x0D0D0D,
                                0x6B6B76,
                                cx,
                            )),
                    ),
            )
            .child(
                crate::ui::surface_card()
                    .child(setting_row("字号预设", None, preset_switcher))
                    .child(row_divider())
                    .child(setting_row("精细调节", None, stepper))
                    .child(row_divider())
                    .child({
                        let cur_render_mode = cx.text_rendering_mode();
                        let is_grayscale =
                            cur_render_mode == gpui::TextRenderingMode::Grayscale;
                        let render_switcher = crate::ui::segmented_track()
                            .child(
                                crate::ui::segmented_item("text-render-grayscale", is_grayscale)
                                    .h(px(26.))
                                    .px_3()
                                    .on_click(cx.listener(|_, _, _, cx| {
                                        cx.set_text_rendering_mode(
                                            gpui::TextRenderingMode::Grayscale,
                                        );
                                        cx.refresh_windows();
                                    }))
                                    .child("灰度平滑"),
                            )
                            .child(
                                crate::ui::segmented_item("text-render-subpixel", !is_grayscale)
                                    .h(px(26.))
                                    .px_3()
                                    .on_click(cx.listener(|_, _, _, cx| {
                                        cx.set_text_rendering_mode(
                                            gpui::TextRenderingMode::Subpixel,
                                        );
                                        cx.refresh_windows();
                                    }))
                                    .child("ClearType"),
                            );
                        setting_row("文字抗锯齿", None, render_switcher)
                    }),
            )
            .into_any_element()
    }

    fn cli_path_row(
        &self,
        path_only: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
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
                "未找到可执行文件，可一键安装或手动选择"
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
        path_changed: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let kind = self.editor.kind;
        let env = self.editor.env();
        let options = self.service.provider(kind).options();
        let models = self.service.known_models_for_agent(kind, &env);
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
                div()
                    .w(px(280.))
                    .child(self.setting_choices(Choice::Mode, options.available_modes, cx)),
            ))
            .child(row_divider())
            .child(setting_row(
                "默认模型",
                None,
                div()
                    .w(px(280.))
                    .child(self.setting_choices(Choice::Model, models, cx)),
            ))
            .child(row_divider())
            .child(setting_row(
                "推理强度",
                None,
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
    subtitle: Option<AnyElement>,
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
                        .text_size(text_ui())
                        .font_weight(FontWeight::NORMAL)
                        .text_color(c(TEXT_PRIMARY))
                        .child(title),
                )
                .when_some(subtitle, |d, sub| d.child(sub)),
        )
        .child(div().flex_shrink_0().child(control))
}

fn row_divider() -> gpui::Div {
    div().mx_4().h_px().bg(c(BORDER_SUBTLE))
}
