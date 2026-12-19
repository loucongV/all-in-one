mod cli_picker;

use aio_agent::{AgentKind, AgentReport, SelectOption};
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
    menu::{DropdownMenu, PopupMenuItem},
    switch::Switch,
};

use super::modals::form_input;
use super::workspace_sidebar::SidebarLayout;
use crate::app_view::{AioApp, DomainTab};
use crate::theme::*;
use cli_picker::CliPicker;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    General,
    Native,
}

pub struct AgentEditor {
    kind: AgentKind,
    page: Page,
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
            page: Page::General,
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
        self.terminal_settings_open = false;
        self.domain = DomainTab::Settings;
        let (kind, project) = self.current_scope();
        for enabled in self.service.agent_settings().enabled() {
            self.service.refresh_agent(enabled, project.clone(), true);
        }
        self.edit_agent(kind, window, cx);
    }

    fn edit_agent(&mut self, kind: AgentKind, window: &mut Window, cx: &mut Context<Self>) {
        let settings = self.service.agent_settings();
        let config = &settings.agents[&kind];
        self.editor.kind = kind;
        self.editor.page = Page::General;
        self.editor.mode = config.mode.clone();
        self.editor.effort = config.effort.clone();
        self.editor.feedback = None;
        self.editor.path = config.path(&self.current_project_env()).map(str::to_owned);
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
        let env = self.current_project_env();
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
            .refresh_agent(self.editor.kind, self.current_scope().1, true);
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
                Ok(())
            }
            Err(err) => Err(err.to_string()),
        });
        cx.notify();
    }

    fn save_parameters(&mut self, cx: &mut Context<Self>) {
        let mut settings = self.service.agent_settings();
        let kind = self.editor.kind;
        let config = settings.agents.get_mut(&kind).unwrap();
        let env = self.current_project_env();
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
            )
            .dropdown_menu(move |mut menu, _, _| {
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
                menu.min_w(px(220.)).max_h(px(240.)).scrollable(true)
            })
    }

    fn agent_navigation(
        &self,
        layout: SidebarLayout,
        settings: &AgentSettings,
        project: Option<&str>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        layout
            .panel()
            .id("settings-navigation")
            .overflow_y_scroll()
            .p_3()
            .gap_1()
            .child(
                div()
                    .px_2()
                    .py_3()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Agent 接入"),
            )
            .children(AgentKind::ALL.into_iter().map(|agent| {
                let enabled = settings.agents[&agent].enabled;
                let report = self.service.agent_report(agent, project);
                let selected = !self.terminal_settings_open && self.editor.kind == agent;
                let status = if enabled { report.state() } else { "已停用" };
                let color = if !enabled {
                    TEXT_MUTED
                } else if report.probing {
                    ACCENT_BLUE
                } else if report.ready() {
                    ACCENT_GREEN
                } else {
                    ACCENT_AMBER
                };
                let mut default_control = div().flex().flex_shrink_0().items_center();
                if settings.default == agent {
                    default_control = default_control.child(
                        div()
                            .text_size(px(10.))
                            .px_1()
                            .rounded_sm()
                            .bg(c(ACCENT_BLUE_BG))
                            .text_color(c(ACCENT_BLUE))
                            .child("默认"),
                    );
                } else if enabled {
                    default_control = default_control.child(
                        Button::new(SharedString::from(format!("default-{}", agent.id())))
                            .xsmall()
                            .ghost()
                            .px_0p5()
                            .label("设为默认")
                            .accessibility_label(format!("将 {} 设为默认 Agent", agent.name()))
                            .text_color(c(TEXT_SECONDARY))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                let mut settings = this.service.agent_settings();
                                settings.default = agent;
                                this.save_settings(settings, None, cx);
                            })),
                    );
                }
                div()
                    .id(SharedString::from(format!("agent-{}", agent.id())))
                    .focusable()
                    .tab_stop(true)
                    .focus_visible(|d| d.bg(c(ACCENT_BLUE_BG)))
                    .px_3()
                    .py_3p5()
                    .rounded_lg()
                    .cursor_pointer()
                    .when(selected, |d| d.bg(c(BG_ACTIVE)))
                    .when(!selected, |d| d.hover(|s| s.bg(c(BG_HOVER))))
                    .flex()
                    .flex_col()
                    .gap_2()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if this.terminal_settings_open || this.editor.kind != agent {
                            this.terminal_settings_open = false;
                            this.edit_agent(agent, window, cx);
                        }
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(agent_icon(agent, 24.))
                            .child(
                                div()
                                    .flex_1()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_sm()
                                    .child(agent.name()),
                            )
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
                            .flex()
                            .h(px(20.))
                            .px_1()
                            .items_center()
                            .gap_1p5()
                            .child(div().size(px(6.)).rounded_full().bg(c(color)))
                            .child(hint(status).min_w_0().flex_1().truncate())
                            .child(default_control),
                    )
            }))
            .child(
                div()
                    .mt_3()
                    .mb_1()
                    .border_t_1()
                    .border_color(c(BORDER_SUBTLE)),
            )
            .child(
                div()
                    .id("settings-terminal")
                    .focusable()
                    .tab_stop(true)
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .py_3()
                    .rounded_lg()
                    .cursor_pointer()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .when(self.terminal_settings_open, |d| d.bg(c(BG_ACTIVE)))
                    .when(!self.terminal_settings_open, |d| {
                        d.hover(|s| s.bg(c(BG_HOVER)))
                    })
                    .child(icon(IconName::SquareTerminal, 22.).text_color(c(TEXT_SECONDARY)))
                    .child("终端")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.terminal_settings_open = true;
                        cx.notify();
                    })),
            )
    }

    pub fn render_settings_view(
        &self,
        sidebar: Option<SidebarLayout>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let settings = self.service.agent_settings();
        let kind = self.editor.kind;
        let config = &settings.agents[&kind];
        let project = self.current_scope().1;
        let report = self.service.agent_report(kind, project.as_deref());
        let protocol = self.service.provider(kind).protocol();
        let version = report
            .health
            .version
            .as_ref()
            .map(|v| format!(" · {v}"))
            .unwrap_or_default();
        let general = self.editor.page == Page::General;
        let path_changed = self.editor.path.as_deref() != config.path(&self.current_project_env());
        let header = div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .text_xl()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(kind.name()),
            )
            .child(
                hint(format!(
                    "{protocol}{version}  ·  {}",
                    self.current_project_env().label()
                ))
                .truncate(),
            );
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
        let refresh = (!general && config.enabled && problem.is_none()).then(|| {
            Button::new("refresh-native")
                .small()
                .ghost()
                .icon(IconName::RefreshCw)
                .accessibility_label("刷新环境与用量")
                .tooltip("刷新环境与用量")
                .loading(report.probing)
                .disabled(report.probing)
                .on_click(cx.listener(|this, _, _, cx| this.refresh_settings_agent(cx)))
        });
        let tabs = div()
            .flex()
            .items_center()
            .gap_6()
            .border_b_1()
            .border_color(c(BORDER_SUBTLE))
            .children(
                [(Page::General, "常规设置"), (Page::Native, "环境与用量")].map(|(page, label)| {
                    let active = self.editor.page == page;
                    div()
                        .id(label)
                        .focusable()
                        .tab_stop(true)
                        .focus_visible(|d| d.text_color(c(ACCENT_BLUE)))
                        .cursor_pointer()
                        .py_2p5()
                        .border_b_2()
                        .border_color(c(if active { ACCENT_BLUE } else { BG_CANVAS }))
                        .text_size(px(13.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(c(if active { TEXT_PRIMARY } else { TEXT_SECONDARY }))
                        .hover(|s| s.text_color(c(TEXT_PRIMARY)))
                        .child(label)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.editor.page = page;
                            cx.notify();
                        }))
                }),
            );
        let detail = div()
            .w_full()
            .max_w(px(836.))
            .p_6()
            .flex()
            .flex_col()
            .gap_5()
            .child(header)
            .child(tabs)
            .when_some(
                self.editor
                    .feedback
                    .as_ref()
                    .and_then(|r| r.as_ref().err())
                    .cloned(),
                |d, message| d.child(div().text_color(c(ACCENT_RED)).child(message)),
            )
            .when_some(
                problem.filter(|_| !general || !path_changed),
                |d, (color, message)| {
                    d.child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(div().min_w_0().text_color(c(color)).child(message))
                            .child(
                                Button::new("retry-agent")
                                    .small()
                                    .outline()
                                    .flex_shrink_0()
                                    .label(if report.probing {
                                        "重试中…"
                                    } else {
                                        "重试"
                                    })
                                    .disabled(report.probing)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.refresh_settings_agent(cx)
                                    })),
                            ),
                    )
                },
            )
            .when(general, |d| {
                d.child(self.general_settings(config, path_changed, cx))
            })
            .when(!general, |d| {
                d.child(self.native_details(config.enabled, project.as_deref(), report, refresh))
            });
        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .text_xs()
            .text_color(c(TEXT_PRIMARY))
            .when_some(sidebar, |d, layout| {
                d.child(self.agent_navigation(layout, &settings, project.as_deref(), cx))
            })
            .child(
                div()
                    .id(SharedString::from(format!(
                        "settings-scroll-{}-{general}",
                        kind.id()
                    )))
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .overflow_y_scroll()
                    .child(if self.terminal_settings_open {
                        self.terminal_options(cx)
                    } else {
                        detail.into_any_element()
                    }),
            )
    }

    fn cli_path_selector(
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
        div()
            .flex()
            .flex_col()
            .gap_2p5()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2p5()
                    .h(px(24.))
                    .child(heading("CLI 路径"))
                    .child(hint(if manual {
                        "手动指定"
                    } else {
                        "自动探测"
                    }))
                    .when(
                        path_only && !manual && matches!(self.editor.detected, Some(Err(_))),
                        |d| {
                            d.child(
                                Button::new("retry-cli-path")
                                    .small()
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
                        d.child(div().flex_1()).child(
                            Button::new("reset-path")
                                .small()
                                .ghost()
                                .label("恢复自动探测")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.editor.path = None;
                                    this.editor.feedback = None;
                                    this.detect_cli(cx);
                                    cx.notify();
                                })),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .id("cli-location")
                            .flex_1()
                            .min_w_0()
                            .h(px(36.))
                            .px_3()
                            .rounded_md()
                            .border_1()
                            .border_color(c(BORDER_SUBTLE))
                            .bg(c(BG_INPUT))
                            .cursor_pointer()
                            .hover(|s| s.border_color(c(BORDER_STRONG)))
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(icon(IconName::Terminal, 15.).text_color(c(TEXT_SECONDARY)))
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
                            .on_click(
                                cx.listener(|this, _, window, cx| this.open_cli_picker(window, cx)),
                            ),
                    )
                    .child(
                        Button::new("change-cli")
                            .small()
                            .outline()
                            .h(px(36.))
                            .px_3()
                            .icon(IconName::FolderOpen)
                            .label("修改…")
                            .accessibility_label("修改 CLI 路径")
                            .on_click(
                                cx.listener(|this, _, window, cx| this.open_cli_picker(window, cx)),
                            ),
                    ),
            )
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
        div()
            .flex()
            .flex_col()
            .gap_6()
            .child(self.cli_path_selector(!config.enabled || path_changed, cx))
            .child(div().h_px().bg(c(BORDER_SUBTLE)))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(heading("新会话默认值"))
                            .child(hint(format!(
                                "仅用于新建的 {} 会话，已有和导入的会话保留原参数。",
                                kind.name()
                            ))),
                    )
                    .child(field(
                        "权限与审批",
                        self.setting_choices(Choice::Mode, options.available_modes, cx),
                    ))
                    .when(
                        self.editor.mode.as_deref().is_some_and(|mode| {
                            Some(mode) == self.service.provider(kind).full_access_mode()
                        }),
                        |d| {
                            d.child(div().text_color(c(ACCENT_AMBER)).child(
                                "新会话将自动执行命令和修改文件，请仅在可信环境中启用完全访问。",
                            ))
                        },
                    )
                    .child(field("模型", form_input(&self.editor.model, false)))
                    .child(field(
                        "推理强度",
                        self.setting_choices(Choice::Effort, options.available_thought_levels, cx),
                    )),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .when(path_changed, |d| d.child(hint("保存后将使用新路径")))
                    .when(!dirty && matches!(self.editor.feedback, Some(Ok(_))), |d| {
                        d.child(hint("已保存"))
                    })
                    .child(div().flex_1())
                    .when(dirty, |d| {
                        d.child(
                            Button::new("cancel-settings")
                                .small()
                                .ghost()
                                .label("撤销更改")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.edit_agent(kind, window, cx)
                                })),
                        )
                    })
                    .child(
                        Button::new("save-agent")
                            .small()
                            .primary()
                            .px_4()
                            .h(px(32.))
                            .disabled(!dirty)
                            .label("保存更改")
                            .on_click(cx.listener(|this, _, _, cx| this.save_parameters(cx))),
                    ),
            )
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

fn heading(label: &'static str) -> gpui::Div {
    div()
        .text_sm()
        .font_weight(FontWeight::SEMIBOLD)
        .child(label)
}

fn field(label: &'static str, input: impl IntoElement) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .gap_3()
        .child(div().w(px(96.)).text_size(px(13.)).child(label))
        .child(div().flex_1().min_w_0().child(input))
}

fn section(title: impl IntoElement) -> gpui::Div {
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
                .child(title),
        )
}

fn hint(text: impl Into<String>) -> gpui::Div {
    div().text_color(c(TEXT_SECONDARY)).child(text.into())
}
