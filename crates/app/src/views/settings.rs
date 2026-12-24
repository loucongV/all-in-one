mod agent;
mod appearance;
mod cli_picker;

use aio_agent::AgentKind;
use aio_platform::ExecutionEnv;
use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder as _, px,
};

use super::workspace_sidebar::SidebarLayout;
use crate::app_view::{AioApp, DomainTab, SettingsSection};
use crate::theme::{
    ACCENT_BLUE, BG_CHROME, BORDER_SUBTLE, IconName, SUBBAR_HEIGHT, TEXT_MUTED, TEXT_PRIMARY,
    TEXT_SECONDARY, c, icon, text_caption, text_ui,
};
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
        let scroll_id = match self.settings_section {
            SettingsSection::Agent => {
                SharedString::from(format!("settings-scroll-Agent-{}", self.editor.kind.id()))
            }
            section => SharedString::from(format!("settings-scroll-{section:?}")),
        };
        let page = match self.settings_section {
            SettingsSection::Agent => self.render_agent_settings_page(cx),
            SettingsSection::Remote => self.render_remote_settings_page(cx),
            SettingsSection::Terminal => self.terminal_options(cx),
            SettingsSection::Appearance => self.render_appearance_settings_page(cx),
            SettingsSection::Shortcuts => self.render_shortcuts_settings_page(cx),
        };

        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .bg(c(BG_CHROME))
            .flex()
            .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
            .text_color(c(TEXT_PRIMARY))
            .when_some(sidebar, |d, layout| {
                d.child(self.settings_navigation(layout, cx))
            })
            .child(
                crate::ui::island_surface().child(
                    div()
                        .id(scroll_id)
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .overflow_y_scroll()
                        .child(page),
                ),
            )
    }
}

pub(super) fn path_tooltip(path: String) -> impl Fn(&mut Window, &mut gpui::App) -> gpui::AnyView {
    move |window, cx| {
        gpui_component::tooltip::Tooltip::new(path.clone())
            .max_w(px(460.))
            .build(window, cx)
    }
}

pub(super) fn setting_row(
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

pub(super) fn row_divider() -> gpui::Div {
    div().mx_4().h_px().bg(c(BORDER_SUBTLE))
}
