//! First-run onboarding view & shared one-click Agent CLI installer controller.
//!
//! Guides fresh users who have neither `agy` nor `codex` installed through:
//! 1. Choosing target environment (Local Windows / Linux / WSL distro)
//! 2. One-click installing either `Agy` or `Codex` with live streaming progress logs
//! 3. Optional immediate interactive login inside All-in-One's built-in terminal
//! 4. Automatically enabling & selecting the installed Agent as default before entering the workbench.
//!
//! The underlying `start_agent_install` / `cancel_agent_install` / `launch_agent_login_in_terminal`
//! methods on [`AioApp`] are shared with Settings (`views/settings.rs`) so both surfaces stay in sync.

use std::collections::HashMap;
use std::time::Duration;

use aio_agent::{AgentKind, Target};
use aio_platform::ExecutionEnv;
use aio_workbench::{
    AgentInstallEvent, AgentInstallOutcome, AgentQuickProbe, format_login_command,
    install_spec_for, push_install_log_line, quick_probe_agent, run_agent_install,
};
use gpui::{
    Context, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Task, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{
    ActiveTheme as _, Disableable, Sizable,
    button::{Button, ButtonVariants},
    tooltip::Tooltip,
};

use crate::app_view::AioApp;
use crate::theme::*;
use crate::ui::{BadgeTone, badge};

/// Per-Agent installation lifecycle displayed on both the Onboarding cards and Settings page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallPhase {
    Checking,
    NotInstalled,
    Installing,
    Installed,
    Failed(String),
}

pub struct AgentInstallCardState {
    pub env: ExecutionEnv,
    pub phase: InstallPhase,
    pub binary_path: Option<String>,
    pub version: Option<String>,
    pub signed_in: Option<bool>,
    pub checking_auth: bool,
    pub logs: Vec<String>,
    task: Option<Task<()>>,
}

impl Default for AgentInstallCardState {
    fn default() -> Self {
        Self {
            env: ExecutionEnv::Local,
            phase: InstallPhase::Checking,
            binary_path: None,
            version: None,
            signed_in: None,
            checking_auth: false,
            logs: Vec::new(),
            task: None,
        }
    }
}

pub struct OnboardingState {
    pub visible: bool,
    pub env: ExecutionEnv,
    pub probing: bool,
    probe_seq: u64,
    pub cards: HashMap<AgentKind, AgentInstallCardState>,
    /// When `Some(kind)`, an embedded built-in terminal drawer is open at the bottom of the
    /// onboarding screen running `<kind> login` interactively.
    pub login_terminal_kind: Option<AgentKind>,
}

impl Default for OnboardingState {
    fn default() -> Self {
        let mut cards = HashMap::new();
        for kind in AgentKind::ALL {
            cards.insert(kind, AgentInstallCardState::default());
        }
        Self {
            visible: false,
            env: ExecutionEnv::Local,
            probing: false,
            probe_seq: 0,
            cards,
            login_terminal_kind: None,
        }
    }
}

impl OnboardingState {
    pub fn card(&self, kind: AgentKind) -> &AgentInstallCardState {
        &self.cards[&kind]
    }

    pub fn card_mut(&mut self, kind: AgentKind) -> &mut AgentInstallCardState {
        self.cards.entry(kind).or_default()
    }

    pub fn any_installed(&self) -> bool {
        self.cards
            .values()
            .any(|card| card.phase == InstallPhase::Installed)
    }

    pub fn any_installing(&self) -> bool {
        self.cards
            .values()
            .any(|card| card.phase == InstallPhase::Installing)
    }

    pub fn apply_quick_probe(&mut self, env: &ExecutionEnv, probe: AgentQuickProbe) {
        let card = self.card_mut(probe.kind);
        if card.phase == InstallPhase::Installing && card.env == *env {
            return;
        }
        card.env = env.clone();
        if probe.installed {
            card.phase = InstallPhase::Installed;
            card.binary_path = probe.binary_path;
            card.version = probe.version;
        } else {
            card.phase = InstallPhase::NotInstalled;
            card.binary_path = None;
            card.version = None;
            card.signed_in = None;
        }
    }
}

impl AioApp {
    /// Opens the full-screen onboarding view manually (e.g. from Settings → "安装向导")
    /// and probes the selected environment immediately.
    pub fn open_onboarding(&mut self, cx: &mut Context<Self>) {
        self.close_modal(cx);
        self.onboarding.visible = true;
        self.onboarding.login_terminal_kind = None;
        let env = self.onboarding.env.clone();
        self.probe_onboarding_env(env, cx);
        cx.notify();
    }

    /// Switches target installation environment (Local / WSL distro) inside onboarding and re-probes.
    pub fn select_onboarding_env(&mut self, env: ExecutionEnv, cx: &mut Context<Self>) {
        if self.onboarding.env == env {
            return;
        }
        self.onboarding.env = env.clone();
        self.onboarding.login_terminal_kind = None;
        self.probe_onboarding_env(env, cx);
        cx.notify();
    }

    /// Probes all registered Agents (`agy`, `codex`) in `env` asynchronously.
    pub fn probe_onboarding_env(&mut self, env: ExecutionEnv, cx: &mut Context<Self>) {
        self.onboarding.probe_seq = self.onboarding.probe_seq.wrapping_add(1);
        let seq = self.onboarding.probe_seq;
        self.onboarding.probing = true;
        for kind in AgentKind::ALL {
            let card = self.onboarding.card_mut(kind);
            if card.phase != InstallPhase::Installing {
                card.env = env.clone();
                card.phase = InstallPhase::Checking;
                card.signed_in = None;
            }
        }
        let runtime = self.service.runtime().clone();
        cx.spawn(async move |this, cx| {
            let mut results = Vec::with_capacity(AgentKind::ALL.len());
            let mut handles = Vec::with_capacity(AgentKind::ALL.len());
            for kind in AgentKind::ALL {
                let probe_env = env.clone();
                handles.push(runtime.spawn(async move { quick_probe_agent(kind, &probe_env).await }));
            }
            for handle in handles {
                if let Ok(probe) = handle.await {
                    results.push(probe);
                }
            }
            let _ = this.update(cx, |app, cx| {
                if app.onboarding.probe_seq != seq {
                    return;
                }
                app.onboarding.probing = false;
                for probe in results {
                    let kind = probe.kind;
                    let cached_signed_in = app
                        .service
                        .agent_report_for_env(kind, &env)
                        .health
                        .signed_in;
                    app.onboarding.apply_quick_probe(&env, probe);
                    if app.onboarding.card(kind).phase == InstallPhase::Installed {
                        app.onboarding.card_mut(kind).signed_in = cached_signed_in;
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Starts streaming one-click installation for `kind` in `env`.
    /// Shared by both the Onboarding screen and Settings → 智能体.
    pub fn start_agent_install(
        &mut self,
        kind: AgentKind,
        env: ExecutionEnv,
        cx: &mut Context<Self>,
    ) {
        let card = self.onboarding.card_mut(kind);
        if card.phase == InstallPhase::Installing {
            return;
        }
        card.env = env.clone();
        card.phase = InstallPhase::Installing;
        card.logs.clear();
        card.signed_in = None;
        card.binary_path = None;
        card.version = None;

        let runtime = self.service.runtime().clone();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<AgentInstallEvent>();
        let install_env = env.clone();
        let install_handle = runtime.spawn(async move {
            run_agent_install(kind, install_env, tx).await;
        });

        let task = cx.spawn(async move |this, cx| {
            // Abort the Tokio installer task if this GPUI Task is dropped (e.g. user cancels).
            struct AbortOnDrop(tokio::task::JoinHandle<()>);
            impl Drop for AbortOnDrop {
                fn drop(&mut self) {
                    self.0.abort();
                }
            }
            let _guard = AbortOnDrop(install_handle);

            while let Some(ev) = rx.recv().await {
                let finished = matches!(ev, AgentInstallEvent::Finished(_));
                let updated = this.update(cx, |app, cx| {
                    match ev {
                        AgentInstallEvent::Log(line) => {
                            let card = app.onboarding.card_mut(kind);
                            push_install_log_line(&mut card.logs, &line);
                        }
                        AgentInstallEvent::Finished(AgentInstallOutcome::Installed {
                            binary_path,
                            version,
                        }) => {
                            let card = app.onboarding.card_mut(kind);
                            card.phase = InstallPhase::Installed;
                            card.binary_path = Some(binary_path.clone());
                            card.version = version;
                            card.task = None;
                            app.activate_installed_agent(kind, &env, binary_path, cx);
                        }
                        AgentInstallEvent::Finished(AgentInstallOutcome::Failed { error }) => {
                            let card = app.onboarding.card_mut(kind);
                            card.phase = InstallPhase::Failed(error);
                            card.task = None;
                        }
                    }
                    cx.notify();
                });
                if updated.is_err() || finished {
                    break;
                }
            }
        });

        self.onboarding.card_mut(kind).task = Some(task);
        cx.notify();
    }

    /// Cancels an active one-click installation for `kind`, terminating its child process.
    pub fn cancel_agent_install(&mut self, kind: AgentKind, cx: &mut Context<Self>) {
        let card = self.onboarding.card_mut(kind);
        if card.phase != InstallPhase::Installing {
            return;
        }
        card.task = None;
        card.phase = InstallPhase::NotInstalled;
        push_install_log_line(&mut card.logs, "已取消安装。");
        cx.notify();
    }

    /// Automatically enables the newly installed Agent, switches default when appropriate,
    /// refreshes Settings/Service caches, and kicks off a post-install login status check.
    fn activate_installed_agent(
        &mut self,
        kind: AgentKind,
        env: &ExecutionEnv,
        binary_path: String,
        cx: &mut Context<Self>,
    ) {
        let mut settings = self.service.agent_settings();
        if let Some(cfg) = settings.agents.get_mut(&kind) {
            cfg.enabled = true;
            // Only record explicit path if auto-discovery wouldn't find it, or clear stale override.
            if cfg.path(env).is_some() {
                cfg.set_path(env, Some(binary_path.clone()));
            }
        }
        // If the current default agent is not installed in this environment, make the newly
        // installed one the default so the user can start chatting right away.
        let default_installed = self.onboarding.card(settings.default).phase
            == InstallPhase::Installed
            || self
                .service
                .agent_report_for_env(settings.default, env)
                .health
                .installed;
        if !default_installed {
            settings.default = kind;
        }
        if let Err(err) = self.service.save_agent_settings(settings) {
            self.show_toast(format!("保存智能体配置失败：{err}"), cx);
        } else {
            self.service.refresh_agent_for_env(kind, env.clone(), true);
            self.refresh_settings_after_install(kind, env, binary_path.clone(), cx);
            self.show_toast(
                format!("{} 安装完成，已自动启用", kind.name()),
                cx,
            );
        }
        self.check_onboarding_agent_auth(kind, env.clone(), cx);
    }

    /// Launches `<binary> login` inside All-in-One's built-in interactive terminal for `kind`.
    /// In Onboarding, opens the embedded bottom terminal drawer; outside Onboarding, switches
    /// to the Terminal workspace tab so the user completes login without leaving All-in-One.
    pub fn launch_agent_login_in_terminal(
        &mut self,
        kind: AgentKind,
        env: ExecutionEnv,
        resolved_binary: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let is_windows_local = matches!(env, ExecutionEnv::Local) && cfg!(windows);
        let cmd = format_login_command(kind, resolved_binary.as_deref(), is_windows_local);
        if self.onboarding.visible {
            self.onboarding.login_terminal_kind = Some(kind);
        } else {
            self.select_domain(crate::app_view::DomainTab::Terminal, window, cx);
        }
        self.terminal.update(cx, |view, cx| {
            view.open_env_and_run_command(&env, cmd, true, window, cx);
        });
        cx.notify();
    }

    /// Runs the provider's lightweight login/health check for `kind` in `env` and updates the
    /// onboarding card's `signed_in` status badge.
    pub fn check_onboarding_agent_auth(
        &mut self,
        kind: AgentKind,
        env: ExecutionEnv,
        cx: &mut Context<Self>,
    ) {
        let binary = self.onboarding.card(kind).binary_path.clone();
        self.onboarding.card_mut(kind).checking_auth = true;
        let service = self.service.clone();
        let runtime = service.runtime().clone();
        cx.spawn(async move |this, cx| {
            let result = runtime
                .spawn(async move {
                    let bin = match binary {
                        Some(b) => b,
                        None => env.resolve_binary(kind.id()).await?,
                    };
                    let cwd = env.home_dir().await.unwrap_or_else(|_| ".".to_owned());
                    let mut report = aio_agent::AgentReport::default();
                    report.health.binary_path = Some(bin.clone());
                    report.health.installed = true;
                    let target = Target {
                        env: &env,
                        binary: &bin,
                        cwd: &cwd,
                    };
                    let _ = tokio::time::timeout(
                        Duration::from_secs(20),
                        service.provider(kind).probe(target, &mut report),
                    )
                    .await;
                    Ok::<_, anyhow::Error>((bin, report.health.signed_in, report.health.version))
                })
                .await;

            let _ = this.update(cx, |app, cx| {
                let card = app.onboarding.card_mut(kind);
                card.checking_auth = false;
                if let Ok(Ok((bin, signed_in, version))) = result {
                    card.binary_path = Some(bin);
                    if version.is_some() {
                        card.version = version;
                    }
                    card.signed_in = signed_in;
                    if signed_in == Some(true) {
                        app.onboarding.login_terminal_kind = None;
                        app.show_toast(format!("{} 已完成登录并就绪", kind.name()), cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Marks onboarding finished/skipped, ensures any installed Agent is enabled, and enters the app.
    pub fn finish_onboarding(&mut self, cx: &mut Context<Self>) {
        self.onboarding.visible = false;
        self.onboarding.login_terminal_kind = None;
        self.onboarding_completed = true;
        self.save_ui_prefs();

        // Ensure at least one installed agent is enabled and set as default if available.
        let mut settings = self.service.agent_settings();
        let mut changed = false;
        let mut first_installed = None;
        for kind in AgentKind::ALL {
            if self.onboarding.card(kind).phase == InstallPhase::Installed {
                if first_installed.is_none() {
                    first_installed = Some(kind);
                }
                if let Some(cfg) = settings.agents.get_mut(&kind)
                    && !cfg.enabled
                {
                    cfg.enabled = true;
                    changed = true;
                }
            }
        }
        if let Some(installed_kind) = first_installed
            && self.onboarding.card(settings.default).phase != InstallPhase::Installed
        {
            settings.default = installed_kind;
            changed = true;
        }
        if changed {
            let _ = self.service.save_agent_settings(settings);
        }
        self.refresh_current_agent(true);
        cx.notify();
    }

    /// Full-screen welcome & one-click Agent installation view shown on first launch when no
    /// Agent CLI is detected (and also reopenable from Settings → "安装向导").
    pub fn render_onboarding_view(
        &self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let env = self.onboarding.env.clone();
        let settings = self.service.agent_settings();
        let any_installed = self.onboarding.any_installed();
        let any_signed_in = AgentKind::ALL.into_iter().any(|k| {
            let card = self.onboarding.card(k);
            card.phase == InstallPhase::Installed && card.signed_in == Some(true)
        });
        let any_installing = self.onboarding.any_installing();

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

        let header = div()
            .w_full()
            .flex()
            .flex_col()
            .items_center()
            .gap_2p5()
            .child(badge("首次使用引导", BadgeTone::Blue))
            .child(
                div()
                    .text_size(fs(22.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(c(TEXT_PRIMARY))
                    .child("选择并安装你的 AI 智能体"),
            )
            .child(
                div()
                    .max_w(px(580.0))
                    .text_center()
                    .text_size(fs(13.0))
                    .text_color(c(TEXT_SECONDARY))
                    .child("安装 Agy 或 Codex 中的任意一个即可开始协作，之后也可在「设置 → 智能体」中随时补装或切换。"),
            )
            .child(
                div()
                    .mt_2()
                    .flex()
                    .items_center()
                    .justify_center()
                    .flex_wrap()
                    .gap_2()
                    .when(env_options.len() > 1, |row| {
                        row.child(
                            div()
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
                                            "onboarding-env-{}",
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
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.select_onboarding_env(opt_env.clone(), cx);
                                        }))
                                        .child(opt_label)
                                })),
                        )
                    })
                    .child(
                        Button::new("onboarding-reprobe")
                            .xsmall()
                            .ghost()
                            .icon(IconName::RefreshCw)
                            .label(if self.onboarding.probing {
                                "检测中…"
                            } else {
                                "重新检测"
                            })
                            .disabled(self.onboarding.probing || any_installing)
                            .on_click(cx.listener(|this, _, _, cx| {
                                let env = this.onboarding.env.clone();
                                this.probe_onboarding_env(env, cx);
                            })),
                    ),
            );

        let cards_row = div()
            .w_full()
            .flex()
            .flex_wrap()
            .gap_4()
            .children(AgentKind::ALL.into_iter().map(|kind| {
                self.render_onboarding_agent_card(kind, settings.default == kind, cx)
            }));

        let footer = div()
            .w_full()
            .pt_3()
            .border_t_1()
            .border_color(c(BORDER_SUBTLE))
            .flex()
            .items_center()
            .justify_between()
            .gap_4()
            .child(
                div()
                    .text_size(fs(12.0))
                    .text_color(c(TEXT_MUTED))
                    .child(if any_signed_in {
                        "智能体已就绪，点击右侧按钮立即进入工作台。"
                    } else if any_installed {
                        "智能体已安装；建议点击卡片中的「立即登录」完成账号授权，也可稍后登录。"
                    } else {
                        "点击上方任一卡片的「一键安装」自动下载官方 CLI，安装期间可随时取消。"
                    }),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap_2()
                    .when(!any_installed, |d| {
                        d.child(
                            action_button("onboarding-skip")
                                .ghost()
                                .label("暂不安装，直接进入")
                                .disabled(any_installing)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.finish_onboarding(cx);
                                })),
                        )
                    })
                    .when(any_installed && !any_signed_in, |d| {
                        d.child(
                            action_button("onboarding-enter-later")
                                .secondary()
                                .label("稍后登录，直接进入")
                                .disabled(any_installing)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.finish_onboarding(cx);
                                })),
                        )
                    })
                    .when(any_signed_in, |d| {
                        d.child(
                            action_button("onboarding-start")
                                .primary()
                                .label("开始使用")
                                .disabled(any_installing)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.finish_onboarding(cx);
                                })),
                        )
                    }),
            );

        let login_drawer = self.onboarding.login_terminal_kind.map(|login_kind| {
            let login_env = self.onboarding.env.clone();
            let checking_auth = self.onboarding.card(login_kind).checking_auth;
            div()
                .h(px(260.0))
                .w_full()
                .flex_shrink_0()
                .border_t_1()
                .border_color(c(BORDER_STRONG))
                .bg(c(BG_CHROME))
                .flex()
                .flex_col()
                .child(
                    div()
                        .h(px(36.0))
                        .px_4()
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
                                .gap_2()
                                .min_w_0()
                                .child(icon(IconName::Terminal, 13.5).text_color(c(ACCENT_BLUE)))
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(c(TEXT_PRIMARY))
                                        .truncate()
                                        .child(format!(
                                            "终端登录 {}（{}）· 请按终端指引完成浏览器授权或输入凭据",
                                            login_kind.name(),
                                            login_env.label()
                                        )),
                                ),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    compact_primary_button("onboarding-drawer-check-auth")
                                        .label(if checking_auth {
                                            "检测中…"
                                        } else {
                                            "检测登录状态"
                                        })
                                        .disabled(checking_auth)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            let env = this.onboarding.env.clone();
                                            this.check_onboarding_agent_auth(login_kind, env, cx);
                                        })),
                                )
                                .child(
                                    compact_ghost_button("onboarding-drawer-close")
                                        .label("收起终端")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.onboarding.login_terminal_kind = None;
                                            cx.notify();
                                        })),
                                ),
                        ),
                )
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .overflow_hidden()
                        .child(self.terminal.clone()),
                )
        });

        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .bg(c(BG_CANVAS))
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(
                div()
                    .id("onboarding-scroll-body")
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_y_scroll()
                    .px_6()
                    .py_8()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .w_full()
                            .max_w(px(860.0))
                            .flex()
                            .flex_col()
                            .gap_6()
                            .child(header)
                            .child(cards_row)
                            .child(footer),
                    ),
            )
            .when_some(login_drawer, |d, drawer| d.child(drawer))
    }

    fn render_onboarding_agent_card(
        &self,
        kind: AgentKind,
        is_default: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let mono_font = cx.theme().mono_font_family.clone();
        let env = self.onboarding.env.clone();
        let card = self.onboarding.card(kind);
        let spec = install_spec_for(kind, &env);
        let (subtitle, summary_points): (&str, [&str; 2]) = match kind {
            AgentKind::Agy => (
                "Google Antigravity CLI · ACP 协议",
                [
                    "支持 Gemini 系列推理模型与工具调用",
                    "独立二进制免 Node.js，Google 账号 OAuth 一键登录",
                ],
            ),
            AgentKind::Codex => (
                "OpenAI Codex CLI · App Server 协议",
                [
                    "支持 GPT / o 系列代码模型与多级沙箱审批",
                    "官方独立安装包，支持 ChatGPT 账号或 API Key 登录",
                ],
            ),
        };

        let (status_label, status_tone) = match &card.phase {
            InstallPhase::Checking => ("检测中…", BadgeTone::Neutral),
            InstallPhase::NotInstalled => ("未安装", BadgeTone::Neutral),
            InstallPhase::Installing => ("安装中…", BadgeTone::Blue),
            InstallPhase::Failed(_) => ("安装失败", BadgeTone::Red),
            InstallPhase::Installed => match card.signed_in {
                Some(true) => ("已就绪", BadgeTone::Green),
                Some(false) => ("已安装 · 待登录", BadgeTone::Amber),
                None => ("已安装", BadgeTone::Green),
            },
        };

        let border_col = match &card.phase {
            InstallPhase::Installing => ACCENT_BLUE,
            InstallPhase::Installed if card.signed_in == Some(true) => ACCENT_GREEN,
            InstallPhase::Failed(_) => ACCENT_RED,
            _ => BORDER_SUBTLE,
        };

        let copy_cmd = spec.display_command.clone();
        let copy_key = format!("onboarding-cmd-{}", kind.id());
        let copied = self.copied_key.as_deref() == Some(copy_key.as_str());
        let install_env = env.clone();
        let login_env = env.clone();
        let auth_env = env.clone();
        let resolved_bin = card.binary_path.clone();
        let version_text = card
            .version
            .as_deref()
            .map(|v| format!("版本 {v}"))
            .unwrap_or_else(|| "已检测到可执行文件".to_owned());

        div()
            .id(SharedString::from(format!("onboarding-card-{}", kind.id())))
            .flex_1()
            .min_w(px(340.0))
            .p_5()
            .rounded_xl()
            .bg(c(BG_PANEL))
            .border_1()
            .border_color(c(border_col))
            .flex()
            .flex_col()
            .gap_4()
            // Top title + status badge
            .child(
                div()
                    .flex()
                    .items_start()
                    .justify_between()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .min_w_0()
                            .child(
                                div()
                                    .w(px(38.0))
                                    .h(px(38.0))
                                    .rounded_lg()
                                    .bg(c(BG_CARD))
                                    .border_1()
                                    .border_color(c(BORDER_SUBTLE))
                                    .flex_shrink_0()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(agent_icon(kind, 22.0)),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_0p5()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_1p5()
                                            .child(
                                                div()
                                                    .text_sm()
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(c(TEXT_PRIMARY))
                                                    .child(kind.name()),
                                            )
                                            .when(
                                                is_default && card.phase == InstallPhase::Installed,
                                                |r| r.child(badge("默认", BadgeTone::Blue)),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .text_size(fs(11.5))
                                            .text_color(c(TEXT_MUTED))
                                            .truncate()
                                            .child(subtitle),
                                    ),
                            ),
                    )
                    .child(badge(status_label, status_tone)),
            )
            // Highlights
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .children(summary_points.into_iter().map(|line| {
                        div()
                            .flex()
                            .items_start()
                            .gap_2()
                            .text_size(fs(12.0))
                            .text_color(c(TEXT_SECONDARY))
                            .child(
                                div()
                                    .mt(px(6.0))
                                    .size(px(4.5))
                                    .rounded_full()
                                    .flex_shrink_0()
                                    .bg(c(TEXT_MUTED)),
                            )
                            .child(div().flex_1().min_w_0().child(line))
                    })),
            )
            // Official command preview (always transparent)
            .child(
                div()
                    .px_3()
                    .py_2()
                    .rounded_lg()
                    .bg(c(BG_CANVAS))
                    .border_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child({
                        let tip_cmd = spec.display_command.clone();
                        div()
                            .id(SharedString::from(format!("onboarding-cmd-tip-{}", kind.id())))
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_family(mono_font.clone())
                            .text_size(fs(11.0))
                            .text_color(c(TEXT_SECONDARY))
                            .tooltip(move |window, cx| {
                                Tooltip::new(tip_cmd.clone()).max_w(px(520.0)).build(window, cx)
                            })
                            .child(spec.display_command.clone())
                    })
                    .child(
                        Button::new(SharedString::from(format!("onboarding-copy-{}", kind.id())))
                            .xsmall()
                            .ghost()
                            .icon(if copied { IconName::Check } else { IconName::Copy })
                            .tooltip("复制官方安装命令")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.copy_text_with_feedback(
                                    copy_key.clone(),
                                    copy_cmd.clone(),
                                    Some("已复制安装命令"),
                                    cx,
                                );
                            })),
                    ),
            )
            // Installed binary path info
            .when(card.phase == InstallPhase::Installed, |d| {
                let path_str = card
                    .binary_path
                    .clone()
                    .unwrap_or_else(|| kind.id().to_owned());
                let tip_path = path_str.clone();
                d.child(
                    div()
                        .px_3()
                        .py_2()
                        .rounded_lg()
                        .bg(c(BG_CARD))
                        .border_1()
                        .border_color(c(BORDER_SUBTLE))
                        .flex()
                        .flex_col()
                        .gap_0p5()
                        .child(
                            div()
                                .text_size(fs(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(c(TEXT_PRIMARY))
                                .child(version_text),
                        )
                        .child(
                            div()
                                .id(SharedString::from(format!(
                                    "onboarding-bin-path-{}",
                                    kind.id()
                                )))
                                .truncate()
                                .text_ellipsis_middle()
                                .font_family(mono_font.clone())
                                .text_size(fs(10.5))
                                .text_color(c(TEXT_MUTED))
                                .tooltip(move |window, cx| {
                                    Tooltip::new(tip_path.clone())
                                        .max_w(px(520.0))
                                        .build(window, cx)
                                })
                                .child(path_str),
                        ),
                )
            })
            // Failure banner
            .when_some(
                match &card.phase {
                    InstallPhase::Failed(err) => Some(err.clone()),
                    _ => None,
                },
                |d, err| {
                    d.child(
                        div()
                            .px_3()
                            .py_2()
                            .rounded_lg()
                            .bg(c(ACCENT_RED_BG))
                            .border_1()
                            .border_color(c(ACCENT_RED))
                            .text_size(fs(11.5))
                            .text_color(c(ACCENT_RED))
                            .child(err),
                    )
                },
            )
            // Live streaming log box during install or after failure
            .when(!card.logs.is_empty(), |d| {
                d.child(
                    div()
                        .id(SharedString::from(format!("onboarding-log-{}", kind.id())))
                        .h(px(118.0))
                        .w_full()
                        .overflow_y_scroll()
                        .px_2p5()
                        .py_2()
                        .rounded_lg()
                        .bg(c(BG_CANVAS))
                        .border_1()
                        .border_color(c(BORDER_SUBTLE))
                        .flex()
                        .flex_col()
                        .gap_0p5()
                        .font_family(mono_font)
                        .text_size(fs(10.5))
                        .text_color(c(TEXT_SECONDARY))
                        .children(card.logs.iter().cloned().map(|line| div().child(line))),
                )
            })
            // Card action row
            .child(
                div()
                    .mt_auto()
                    .pt_1()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(match &card.phase {
                        InstallPhase::Checking => action_button(SharedString::from(format!(
                            "onboarding-checking-{}",
                            kind.id()
                        )))
                        .secondary()
                        .w_full()
                        .label("正在检测环境…")
                        .disabled(true)
                        .into_any_element(),
                        InstallPhase::NotInstalled => action_button(SharedString::from(format!(
                            "onboarding-install-{}",
                            kind.id()
                        )))
                        .primary()
                        .w_full()
                        .icon(IconName::Download)
                        .label(format!("一键安装 {}", kind.name()))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.start_agent_install(kind, install_env.clone(), cx);
                        }))
                        .into_any_element(),
                        InstallPhase::Installing => action_button(SharedString::from(format!(
                            "onboarding-cancel-{}",
                            kind.id()
                        )))
                        .secondary()
                        .w_full()
                        .label("取消安装")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.cancel_agent_install(kind, cx);
                        }))
                        .into_any_element(),
                        InstallPhase::Failed(_) => action_button(SharedString::from(format!(
                            "onboarding-retry-{}",
                            kind.id()
                        )))
                        .primary()
                        .w_full()
                        .icon(IconName::RefreshCw)
                        .label(format!("重试安装 {}", kind.name()))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.start_agent_install(kind, install_env.clone(), cx);
                        }))
                        .into_any_element(),
                        InstallPhase::Installed => {
                            if card.signed_in == Some(true) {
                                div()
                                    .w_full()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_2()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_1p5()
                                            .text_xs()
                                            .text_color(c(ACCENT_GREEN))
                                            .child(icon(IconName::Check, 13.5))
                                            .child("已登录并就绪"),
                                    )
                                    .when(!is_default, |r| {
                                        r.child(
                                            action_button(SharedString::from(format!(
                                                "onboarding-set-default-{}",
                                                kind.id()
                                            )))
                                            .secondary()
                                            .label("设为默认")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                let mut s = this.service.agent_settings();
                                                if let Some(cfg) = s.agents.get_mut(&kind) {
                                                    cfg.enabled = true;
                                                }
                                                s.default = kind;
                                                let _ = this.service.save_agent_settings(s);
                                                cx.notify();
                                            })),
                                        )
                                    })
                                    .into_any_element()
                            } else {
                                div()
                                    .w_full()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        action_button(SharedString::from(format!(
                                            "onboarding-login-{}",
                                            kind.id()
                                        )))
                                        .primary()
                                        .flex_1()
                                        .icon(IconName::Terminal)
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
                                    .child(
                                        action_button(SharedString::from(format!(
                                            "onboarding-check-auth-{}",
                                            kind.id()
                                        )))
                                        .secondary()
                                        .label(if card.checking_auth {
                                            "检测中…"
                                        } else {
                                            "检测登录"
                                        })
                                        .disabled(card.checking_auth)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.check_onboarding_agent_auth(
                                                kind,
                                                auth_env.clone(),
                                                cx,
                                            );
                                        })),
                                    )
                                    .into_any_element()
                            }
                        }
                    }),
            )
    }
}
