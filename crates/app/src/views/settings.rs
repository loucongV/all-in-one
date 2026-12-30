mod agent;
mod appearance;
mod cli_picker;
mod extensions;
pub(crate) mod roles;
mod workflow_canvas;
pub(crate) mod workflows;

pub use extensions::ExtensionsEditorState;

use aio_agent::AgentKind;
use aio_platform::ExecutionEnv;
use aio_workbench::{AgentProxyPolicy, ProxyMode};
use gpui::{
    AppContext as _, Context, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, Subscription, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::input::{InputEvent, InputState};

use super::workspace_sidebar::SidebarLayout;
use crate::app_view::{AioApp, DomainTab, SettingsSection};
use crate::theme::{
    ACCENT_BLUE, IconName, SUBBAR_HEIGHT, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, c, icon,
    text_caption, text_ui,
};
pub(super) use crate::ui::{setting_row, setting_row_divider as row_divider};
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
    pub(super) agent_proxy_policy: AgentProxyPolicy,
    pub(super) agent_proxy_url_input: Entity<InputState>,
    pub(super) global_proxy_mode: ProxyMode,
    pub(super) global_proxy_url_input: Entity<InputState>,
    pub(super) global_proxy_wsl_url_input: Entity<InputState>,
    pub(super) global_proxy_no_proxy_input: Entity<InputState>,
    pub(super) proxy_feedback: Option<Result<(), String>>,
    pub(super) proxy_detecting: bool,
    pub(super) proxy_detect_seq: u64,
    _proxy_input_subs: Vec<Subscription>,
}

impl AgentEditor {
    pub fn new(kind: AgentKind, window: &mut Window, cx: &mut Context<AioApp>) -> Self {
        let agent_proxy_url_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("http://127.0.0.1:7897"));
        let global_proxy_url_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("http://127.0.0.1:7897"));
        let global_proxy_wsl_url_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("留空则共用上方地址"));
        let global_proxy_no_proxy_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("可选，如 .corp.local"));
        let mut subs = Vec::with_capacity(4);
        subs.push(cx.subscribe(
            &agent_proxy_url_input,
            |this, _, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change) {
                    this.editor.feedback = None;
                    cx.notify();
                }
            },
        ));
        for input in [
            &global_proxy_url_input,
            &global_proxy_wsl_url_input,
            &global_proxy_no_proxy_input,
        ] {
            subs.push(cx.subscribe(input, |this, _, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change) {
                    this.editor.proxy_feedback = None;
                    cx.notify();
                }
            }));
        }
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
            agent_proxy_policy: AgentProxyPolicy::Inherit,
            agent_proxy_url_input,
            global_proxy_mode: ProxyMode::System,
            global_proxy_url_input,
            global_proxy_wsl_url_input,
            global_proxy_no_proxy_input,
            proxy_feedback: None,
            proxy_detecting: false,
            proxy_detect_seq: 0,
            _proxy_input_subs: subs,
        }
    }

    pub(super) fn env(&self) -> ExecutionEnv {
        self.env.clone()
    }

    pub(super) fn displayed_path(&self) -> Option<&str> {
        self.path
            .as_deref()
            .or_else(|| self.detected.as_ref()?.as_deref().ok())
    }

    pub fn close_picker(&mut self) {
        self.picker = None;
    }
}

impl AioApp {
    pub fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_modal(cx);
        self.settings_section = SettingsSection::Agent;
        self.transition_domain_to(DomainTab::Settings, cx);
        let (kind, _) = self.current_scope();
        let env = self.current_project_env();
        self.editor.env = env.clone();
        for enabled in self.service.agent_settings().enabled() {
            self.service
                .refresh_agent_for_env(enabled, env.clone(), false);
        }
        let settings = self.service.agent_settings();
        self.sync_global_proxy_editor(&settings.proxy, &env, window, cx);
        self.edit_agent(kind, window, cx);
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
                .pl_3()
                .pr_2p5()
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
                    } else if section == SettingsSection::Extensions {
                        this.open_extensions_settings(cx);
                    } else if section == SettingsSection::RolesAndWorkflows {
                        this.sync_team_settings_scope(cx);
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
                        "settings-nav-extensions",
                        IconName::Sparkles,
                        "MCP 与 Skills",
                        SettingsSection::Extensions,
                    ))
                    .child(nav_item(
                        "settings-nav-roles-workflows",
                        IconName::ListTree,
                        "角色与流程",
                        SettingsSection::RolesAndWorkflows,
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
        let scroll_id = match self.settings_section {
            SettingsSection::Agent => {
                SharedString::from(format!("settings-scroll-Agent-{}", self.editor.kind.id()))
            }
            section => SharedString::from(format!("settings-scroll-{section:?}")),
        };
        let page = match self.settings_section {
            SettingsSection::Agent => self.render_agent_settings_page(cx),
            SettingsSection::Extensions => self.render_extensions_settings_page(cx),
            SettingsSection::RolesAndWorkflows => {
                self.render_roles_and_workflows_settings_page(cx)
            }
            SettingsSection::Remote => self.render_remote_settings_page(cx),
            SettingsSection::Terminal => self.terminal_options(cx),
            SettingsSection::Appearance => self.render_appearance_settings_page(cx),
            SettingsSection::Shortcuts => self.render_shortcuts_settings_page(cx),
        };

        let is_full_bleed = self.settings_section == SettingsSection::RolesAndWorkflows
            && self.extensions.is_team_studio_open();

        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
            .text_color(c(TEXT_PRIMARY))
            .when_some(sidebar, |d, layout| {
                d.child(self.settings_navigation(layout, cx))
            })
            .child(crate::ui::island_surface().child(if is_full_bleed {
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .child(page)
                    .into_any_element()
            } else {
                div()
                    .id(scroll_id)
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .overflow_y_scroll()
                    .child(page)
                    .into_any_element()
            }))
    }
}

pub(super) fn path_tooltip(path: String) -> impl Fn(&mut Window, &mut gpui::App) -> gpui::AnyView {
    move |window, cx| {
        gpui_component::tooltip::Tooltip::new(path.clone())
            .max_w(px(460.))
            .build(window, cx)
    }
}
