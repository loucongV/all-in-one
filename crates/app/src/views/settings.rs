use aio_agent::{AgentKind, SelectOption};
use aio_workbench::AgentSettings;
use gpui::StatefulInteractiveElement;
use gpui::{
    AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement, SharedString,
    Styled, Window, div, prelude::FluentBuilder as _, px, relative,
};
use gpui_component::{
    Disableable, Sizable,
    button::{Button, ButtonVariants},
    input::InputState,
    switch::Switch,
};

use super::modals::form_input;
use crate::app_view::{AioApp, DomainTab};
use crate::theme::*;

pub struct AgentEditor {
    kind: AgentKind,
    path: Entity<InputState>,
    model: Entity<InputState>,
    mode: Option<String>,
    effort: Option<String>,
    feedback: Option<Result<&'static str, String>>,
}

impl AgentEditor {
    pub fn new(kind: AgentKind, window: &mut Window, cx: &mut Context<AioApp>) -> Self {
        Self {
            kind,
            path: cx.new(|cx| {
                InputState::new(window, cx).placeholder("留空自动探测，或填写可执行文件的绝对路径")
            }),
            model: cx
                .new(|cx| InputState::new(window, cx).placeholder("模型 ID，留空使用原生默认模型")),
            mode: None,
            effort: None,
            feedback: None,
        }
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
        self.domain = DomainTab::Settings;
        let (kind, project) = self.current_scope();
        for enabled in self.service.agent_settings().enabled() {
            self.service.refresh_agent(enabled, project.clone(), false);
        }
        self.edit_agent(kind, window, cx);
    }

    fn edit_agent(&mut self, kind: AgentKind, window: &mut Window, cx: &mut Context<Self>) {
        let settings = self.service.agent_settings();
        let config = &settings.agents[&kind];
        let env = self.current_project_env();
        self.editor.kind = kind;
        self.editor.mode = config.mode.clone();
        self.editor.effort = config.effort.clone();
        self.editor.feedback = None;
        self.editor.path.update(cx, |input, cx| {
            input.set_value(config.path(&env).unwrap_or_default().to_owned(), window, cx)
        });
        self.editor.model.update(cx, |input, cx| {
            input.set_value(config.model.clone().unwrap_or_default(), window, cx)
        });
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
                        .refresh_agent(kind, self.current_scope().1, true);
                }
                Ok("已保存")
            }
            Err(err) => Err(err.to_string()),
        });
        cx.notify();
    }

    fn save_parameters(&mut self, cx: &mut Context<Self>) {
        let mut settings = self.service.agent_settings();
        let kind = self.editor.kind;
        let env = self.current_project_env();
        let config = settings.agents.get_mut(&kind).unwrap();
        let read = |input: &Entity<InputState>| {
            let value = input.read(cx).value().trim().to_owned();
            (!value.is_empty()).then_some(value)
        };
        config.set_path(&env, read(&self.editor.path));
        config.model = read(&self.editor.model);
        config.mode = self.editor.mode.clone();
        config.effort = self.editor.effort.clone();
        self.save_settings(settings, Some(kind), cx);
    }

    fn setting_choices(
        &self,
        choice: Choice,
        options: Vec<SelectOption>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let (prefix, current) = match choice {
            Choice::Mode => ("mode", &self.editor.mode),
            Choice::Effort => ("effort", &self.editor.effort),
        };
        let options = std::iter::once((None, "跟随原生".to_owned()))
            .chain(options.into_iter().map(|o| (Some(o.value), o.name)));
        div()
            .flex()
            .flex_wrap()
            .gap_1p5()
            .children(options.map(|(value, name)| {
                let selected = &value == current;
                Button::new(SharedString::from(format!(
                    "default-{prefix}-{}",
                    value.as_deref().unwrap_or("native")
                )))
                .small()
                .outline()
                .label(name)
                .when(selected, |button| {
                    button
                        .bg(c(ACCENT_BLUE_BG))
                        .border_color(c(ACCENT_BLUE))
                        .text_color(c(TEXT_PRIMARY))
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    match choice {
                        Choice::Mode => this.editor.mode = value.clone(),
                        Choice::Effort => this.editor.effort = value.clone(),
                    }
                    this.editor.feedback = None;
                    cx.notify();
                }))
            }))
    }

    pub fn render_settings_view(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let settings = self.service.agent_settings();
        let kind = self.editor.kind;
        let config = &settings.agents[&kind];
        let project = self.current_scope().1;
        let report = self.service.agent_report(kind, project.as_deref());
        let state = if config.enabled {
            report.state()
        } else {
            "已停用"
        };
        let health = &report.health;
        let env = self.current_project_env();
        let options = self.service.provider(kind).options();
        let mut commands = self.service.agent_commands(kind, project.as_deref());
        commands.extend(report.commands);
        commands.sort_by(|a, b| a.name.cmp(&b.name));
        commands.dedup_by(|a, b| a.name == b.name);
        let groups = report.quota.map(|q| q.groups).unwrap_or_default();
        let empty = if report.probing {
            "正在探测…"
        } else if !config.enabled {
            "启用后可探测"
        } else {
            "暂无可用数据"
        };

        let navigation = div()
            .w(px(206.))
            .h_full()
            .flex_shrink_0()
            .bg(c(BG_PANEL))
            .border_r_1()
            .border_color(c(BORDER_SUBTLE))
            .p_3()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .py_2()
                    .px_1()
                    .text_sm()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child("Agent 接入"),
            )
            .children(AgentKind::ALL.into_iter().map(|agent| {
                let enabled = settings.agents[&agent].enabled;
                let report = self.service.agent_report(agent, project.as_deref());
                let selected = kind == agent;
                let version = report
                    .health
                    .version
                    .as_ref()
                    .map(|v| format!(" · {v}"))
                    .unwrap_or_default();
                let protocol = self.service.provider(agent).protocol();
                let status = if enabled { report.state() } else { "已停用" };
                div()
                    .id(SharedString::from(format!("card-{}", agent.id())))
                    .p_2p5()
                    .rounded_lg()
                    .border_1()
                    .border_color(c(if selected { BORDER_STRONG } else { BG_PANEL }))
                    .bg(c(if selected { BG_ACTIVE } else { BG_PANEL }))
                    .hover(|s| s.bg(c(BG_HOVER)))
                    .cursor_pointer()
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if this.editor.kind != agent {
                            this.edit_agent(agent, window, cx);
                        }
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .child(icon(IconName::Bot, 15.).text_color(c(TEXT_SECONDARY)))
                            .child(
                                div()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .child(agent.name()),
                            )
                            .when(settings.default == agent, |d| {
                                d.child(
                                    div()
                                        .text_size(px(10.))
                                        .px_1()
                                        .rounded_sm()
                                        .bg(c(ACCENT_BLUE_BG))
                                        .text_color(c(ACCENT_BLUE))
                                        .child("默认"),
                                )
                            })
                            .child(div().flex_1())
                            .child(
                                Switch::new(SharedString::from(format!("enable-{}", agent.id())))
                                    .small()
                                    .accessibility_label(format!("启用 {}", agent.name()))
                                    .checked(enabled)
                                    .on_change(cx.listener(move |this, enabled: &bool, _, cx| {
                                        cx.stop_propagation();
                                        let mut settings = this.service.agent_settings();
                                        settings.agents.get_mut(&agent).unwrap().enabled = *enabled;
                                        this.save_settings(settings, Some(agent), cx);
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .text_color(c(TEXT_SECONDARY))
                            .child(format!("{protocol}{version}")),
                    )
                    .child(
                        div()
                            .text_color(c(if !enabled {
                                TEXT_MUTED
                            } else if report.ready() {
                                ACCENT_GREEN
                            } else {
                                ACCENT_AMBER
                            }))
                            .child(status),
                    )
            }));

        let detail = div()
            .w_full()
            .max_w(px(844.))
            .p_5()
            .flex()
            .flex_col()
            .gap_4()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .text_lg()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(kind.name()),
                    )
                    .child(
                        div()
                            .text_color(c(TEXT_SECONDARY))
                            .child(format!("{} · {state}", env.label())),
                    )
                    .child(div().flex_1())
                    .when(settings.default != kind, |d| {
                        d.child(
                            Button::new("make-default")
                                .small()
                                .outline()
                                .label("设为默认")
                                .disabled(!config.enabled)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let mut settings = this.service.agent_settings();
                                    settings.default = kind;
                                    this.save_settings(settings, None, cx);
                                })),
                        )
                    })
                    .child(
                        Button::new("reprobe")
                            .small()
                            .outline()
                            .disabled(report.probing || !config.enabled)
                            .label(if report.probing {
                                "探测中…"
                            } else {
                                "重新探测"
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.service
                                    .refresh_agent(kind, this.current_scope().1, true);
                                cx.notify();
                            })),
                    ),
            )
            .when_some(
                self.editor
                    .feedback
                    .as_ref()
                    .and_then(|r| r.as_ref().err())
                    .cloned(),
                |d, message| d.child(div().text_color(c(ACCENT_RED)).child(message)),
            )
            .when_some(health.error.clone(), |d, error| {
                d.child(div().text_color(c(ACCENT_RED)).child(error))
            })
            .when(health.signed_in == Some(false), |d| {
                d.child(
                    div()
                        .text_color(c(ACCENT_AMBER))
                        .child(format!("请在当前环境运行 {} login 后重新探测", kind.id())),
                )
            })
            .children(
                report
                    .warnings
                    .into_iter()
                    .map(|warning| div().text_color(c(ACCENT_AMBER)).child(warning)),
            )
            .child(
                section("基础接入")
                    .child(hint(format!("CLI 路径 · 仅用于 {}", env.label())))
                    .child(form_input(&self.editor.path, false))
                    .when_some(health.binary_path.clone(), |d, path| {
                        d.child(hint(format!("当前路径  {path}")))
                    }),
            )
            .child(
                section("默认会话参数")
                    .child(hint(format!(
                        "仅应用于新建的 {} 会话，已有和导入的会话保留原参数。",
                        kind.name()
                    )))
                    .child(hint("权限与审批"))
                    .child(self.setting_choices(Choice::Mode, options.available_modes, cx))
                    .child(hint("模型"))
                    .child(form_input(&self.editor.model, false))
                    .child(hint("推理强度"))
                    .child(self.setting_choices(
                        Choice::Effort,
                        options.available_thought_levels,
                        cx,
                    )),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .when_some(self.editor.feedback.clone(), |d, message| match message {
                        Ok(msg) => d.child(div().text_color(c(ACCENT_GREEN)).child(msg)),
                        Err(msg) => d.child(div().text_color(c(ACCENT_RED)).child(msg)),
                    })
                    .child(div().flex_1())
                    .child(
                        Button::new("save-agent")
                            .small()
                            .primary()
                            .label("保存配置")
                            .on_click(cx.listener(|this, _, _, cx| this.save_parameters(cx))),
                    ),
            )
            .child(
                section("原生环境与配额")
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
                        d.child(hint(if config.enabled && !report.probing {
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
            );
        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .text_xs()
            .text_color(c(TEXT_PRIMARY))
            .child(navigation)
            .child(
                div()
                    .id(SharedString::from(format!("settings-scroll-{}", kind.id())))
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .overflow_y_scroll()
                    .child(detail),
            )
    }
}

fn section(title: impl Into<String>) -> gpui::Div {
    div()
        .w_full()
        .p_4()
        .bg(c(BG_PANEL))
        .rounded_lg()
        .border_1()
        .border_color(c(BORDER_SUBTLE))
        .flex()
        .flex_col()
        .gap_2p5()
        .child(
            div()
                .text_sm()
                .font_weight(gpui::FontWeight::MEDIUM)
                .child(title.into()),
        )
}

fn hint(text: impl Into<String>) -> gpui::Div {
    div().text_color(c(TEXT_SECONDARY)).child(text.into())
}
