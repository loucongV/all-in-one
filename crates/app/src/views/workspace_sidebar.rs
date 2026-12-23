use aio_workbench::UiPrefs;
use gpui::{
    AnyElement, App, Context, Div, InteractiveElement, IntoElement, MouseButton, ParentElement,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder as _, px,
};

use crate::app_view::{AioApp, DomainTab, ResizeTarget};
use crate::theme::{
    ACCENT_BLUE, BG_CARD, BG_HOVER, BORDER_STRONG, BORDER_SUBTLE, INSPECTOR_MAX_WIDTH,
    INSPECTOR_MIN_WIDTH, IconName, SIDEBAR_MAX_WIDTH, SIDEBAR_MIN_WIDTH, SIDEBAR_WIDTH,
    STAGE_MIN_WIDTH, STATUSBAR_HEIGHT, TEXT_PRIMARY, c, icon, tip,
};

pub(crate) struct Sidebars {
    pub agent_open: bool,
    pub settings_open: bool,
    pub ssh_open: bool,
    pub code_open: bool,
    pub sql_open: bool,
    pub vault_open: bool,
    pub width: f32,
    hovered: bool,
}

impl Sidebars {
    pub fn from_prefs(prefs: &UiPrefs) -> Self {
        Self {
            agent_open: prefs.sidebar_open.unwrap_or(true),
            settings_open: prefs.settings_sidebar_open.unwrap_or(true),
            ssh_open: prefs.ssh_sidebar_open.unwrap_or(true),
            code_open: prefs.code_sidebar_open.unwrap_or(true),
            sql_open: prefs.sql_sidebar_open.unwrap_or(true),
            vault_open: prefs.vault_sidebar_open.unwrap_or(true),
            width: prefs
                .sidebar_width
                .unwrap_or(SIDEBAR_WIDTH)
                .clamp(SIDEBAR_MIN_WIDTH, SIDEBAR_MAX_WIDTH),
            hovered: false,
        }
    }

    fn toggle(&mut self, domain: DomainTab) {
        let open = match domain {
            DomainTab::Agent => &mut self.agent_open,
            DomainTab::Settings => &mut self.settings_open,
            DomainTab::Ssh => &mut self.ssh_open,
            DomainTab::Code => &mut self.code_open,
            DomainTab::Sql => &mut self.sql_open,
            DomainTab::Vault => &mut self.vault_open,
            DomainTab::Terminal => return,
        };
        *open = !*open;
        self.hovered = false;
    }

    pub fn max_width(workspace_width: f32) -> f32 {
        (workspace_width - STAGE_MIN_WIDTH).clamp(SIDEBAR_MIN_WIDTH, SIDEBAR_MAX_WIDTH)
    }

    pub fn is_open(&self, domain: DomainTab) -> bool {
        match domain {
            DomainTab::Agent => self.agent_open,
            DomainTab::Settings => self.settings_open,
            DomainTab::Ssh => self.ssh_open,
            DomainTab::Code => self.code_open,
            DomainTab::Sql => self.sql_open,
            DomainTab::Vault => self.vault_open,
            DomainTab::Terminal => false,
        }
    }

    pub fn layout(
        &self,
        domain: DomainTab,
        workspace_width: f32,
        resizing: bool,
    ) -> Option<SidebarLayout> {
        let open = self.is_open(domain);
        // 窗口缩小时只限制显示宽度，恢复窗口后继续使用上次拖动的宽度。
        open.then_some(SidebarLayout {
            width: self.width.min(Self::max_width(workspace_width)),
            resizing,
        })
    }
}

#[derive(Clone, Copy)]
pub(crate) struct SidebarLayout {
    pub width: f32,
    resizing: bool,
}

impl SidebarLayout {
    pub fn panel(self) -> Div {
        div()
            .w(px(self.width))
            .flex_shrink_0()
            .h_full()
            .min_h_0()
            .bg(c(crate::theme::BG_CHROME))
            .when(self.resizing, |d| {
                d.border_r_1().border_color(c(ACCENT_BLUE))
            })
            .flex()
            .flex_col()
    }
}

/// Unified single-column sidebar frame shared by all non-Agent domains (`Code`, `Ssh`, `Sql`,
/// `Vault`, `Settings`): renders the compact 1-row domain quick-switcher at top, the domain's
/// own tree body in the middle, and the pinned Settings footer at bottom.
pub(crate) struct SidebarFrame {
    pub layout: SidebarLayout,
    top: AnyElement,
    bottom: AnyElement,
}

impl SidebarFrame {
    pub fn new(layout: SidebarLayout, top: AnyElement, bottom: AnyElement) -> Self {
        Self {
            layout,
            top,
            bottom,
        }
    }

    pub fn wrap(self, body: impl IntoElement) -> Div {
        self.layout
            .panel()
            .overflow_hidden()
            .child(self.top)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .child(body),
            )
            .child(self.bottom)
    }
}

#[derive(Clone, Copy)]
pub(crate) struct InspectorLayout {
    pub width: f32,
    pub overlay: bool,
    resizing: bool,
}

impl InspectorLayout {
    pub fn new(stage_width: f32, preferred: f32, resizing: bool) -> Self {
        // 窗口放不下三栏时，只覆盖主区，保留左侧导航。
        let overlay = stage_width < STAGE_MIN_WIDTH + INSPECTOR_MIN_WIDTH;
        let limit = if overlay {
            stage_width
        } else {
            Self::max_width(stage_width)
        };
        Self {
            width: preferred.min(limit),
            overlay,
            resizing,
        }
    }

    pub fn occupied_width(self) -> f32 {
        if self.overlay { 0. } else { self.width }
    }

    pub fn panel(self) -> Div {
        div()
            .relative()
            .when(self.overlay, |d| d.absolute().top_0().right_0().occlude())
            .w(px(self.width))
            .flex_shrink_0()
            .h_full()
            .min_h_0()
            .min_w_0()
            .border_l_1()
            .border_color(c(if self.resizing {
                ACCENT_BLUE
            } else {
                BORDER_SUBTLE
            }))
            .flex()
            .flex_col()
    }

    pub fn max_width(stage_width: f32) -> f32 {
        (stage_width - STAGE_MIN_WIDTH).clamp(INSPECTOR_MIN_WIDTH, INSPECTOR_MAX_WIDTH)
    }
}

impl AioApp {
    pub fn sidebar_layout(&self, workspace_width: f32) -> Option<SidebarLayout> {
        self.sidebars.layout(
            self.domain,
            workspace_width,
            self.resizing == Some(ResizeTarget::Sidebar),
        )
    }

    pub fn can_toggle_sidebar(&self, cx: &App) -> bool {
        self.active_modal.is_none()
            && match self.domain {
                DomainTab::Agent | DomainTab::Settings | DomainTab::Vault => true,
                DomainTab::Code => !self.code.read(cx).has_overlay(),
                DomainTab::Sql => !self.sql.read(cx).has_overlay(),
                DomainTab::Ssh => self.hosts.read(cx).sidebar_available(),
                DomainTab::Terminal => false,
            }
    }

    pub fn toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        self.sidebars.toggle(self.domain);
        self.save_ui_prefs();
        cx.notify();
    }

    pub fn render_sidebar_seam(
        &self,
        sidebar: Option<SidebarLayout>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let expanded = sidebar.is_some();
        let divider = sidebar.map_or(0., |s| s.width);
        let (label, arrow) = match (self.domain == DomainTab::Code, expanded) {
            (true, true) => ("收起左侧面板 (Alt+1)", IconName::ChevronLeft),
            (true, false) => ("展开左侧面板 (Alt+1)", IconName::ChevronRight),
            (false, true) => ("收起侧栏 (Ctrl+B)", IconName::ChevronLeft),
            (false, false) => ("展开侧栏 (Ctrl+B)", IconName::ChevronRight),
        };
        let show_toggle = self.resizing.is_none() && (!expanded || self.sidebars.hovered);
        div()
            .id("sidebar-seam-trigger")
            .absolute()
            .top_0()
            .bottom(px(if matches!(self.domain, DomainTab::Ssh | DomainTab::Code) {
                STATUSBAR_HEIGHT
            } else {
                0.
            }))
            .left(px((divider - 5.).max(0.)))
            .w(px(10.))
            .when(expanded, |d| {
                d.cursor_col_resize()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.resizing = Some(ResizeTarget::Sidebar);
                            cx.stop_propagation();
                            cx.notify();
                        }),
                    )
                    .on_hover(cx.listener(|this, hovered, _, cx| {
                        this.sidebars.hovered = *hovered;
                        cx.notify();
                    }))
            })
            .flex()
            .items_center()
            .justify_center()
            .when(show_toggle, |d| {
                d.child(
                    div()
                        .id("sidebar-seam-toggle-btn")
                        .flex_shrink_0()
                        .w(px(18.))
                        .h(px(36.))
                        .rounded_md()
                        .bg(c(BG_CARD))
                        .border_1()
                        .border_color(c(BORDER_STRONG))
                        .hover(|s| s.bg(c(BG_HOVER)).border_color(c(ACCENT_BLUE)))
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .justify_center()
                        .tooltip(tip(label))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_sidebar(cx)))
                        .child(icon(arrow, 13.).text_color(c(TEXT_PRIMARY))),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::INSPECTOR_WIDTH;

    fn width(sidebars: &Sidebars, domain: DomainTab, workspace_width: f32) -> Option<f32> {
        sidebars
            .layout(domain, workspace_width, false)
            .map(|s| s.width)
    }

    #[test]
    fn shared_width_and_independent_visibility() {
        let mut bars = Sidebars::from_prefs(&UiPrefs::default());
        for page in [DomainTab::Agent, DomainTab::Settings, DomainTab::Ssh] {
            assert_eq!(width(&bars, page, 1200.), Some(SIDEBAR_WIDTH));
        }
        bars.width = 320.;
        bars.toggle(DomainTab::Settings);
        assert_eq!(width(&bars, DomainTab::Agent, 1200.), Some(320.));
        assert_eq!(width(&bars, DomainTab::Settings, 1200.), None);
        assert_eq!(width(&bars, DomainTab::Ssh, 1200.), Some(320.));
        bars.toggle(DomainTab::Ssh);
        bars.toggle(DomainTab::Settings);
        assert_eq!(width(&bars, DomainTab::Settings, 1200.), Some(320.));
        assert_eq!(width(&bars, DomainTab::Ssh, 1200.), None);
        assert_eq!(width(&bars, DomainTab::Terminal, 1200.), None);
        assert_eq!(width(&bars, DomainTab::Sql, 1200.), Some(320.));
        bars.toggle(DomainTab::Sql);
        assert_eq!(width(&bars, DomainTab::Sql, 1200.), None);
        assert_eq!(width(&bars, DomainTab::Vault, 1200.), Some(320.));
        bars.toggle(DomainTab::Vault);
        assert_eq!(width(&bars, DomainTab::Vault, 1200.), None);
    }

    #[test]
    fn existing_preferences_keep_agent_state_and_bound_saved_width() {
        let prefs = serde_json::from_str(r#"{"sidebar_open":false,"sidebar_width":312}"#).unwrap();
        let mut bars = Sidebars::from_prefs(&prefs);
        assert_eq!(width(&bars, DomainTab::Agent, 1200.), None);
        assert_eq!(width(&bars, DomainTab::Ssh, 1200.), Some(312.));
        assert_eq!(width(&bars, DomainTab::Settings, 1200.), Some(312.));
        bars.toggle(DomainTab::Agent);
        assert_eq!(width(&bars, DomainTab::Agent, 1200.), Some(312.));
        for (saved, expected) in [(90., SIDEBAR_MIN_WIDTH), (900., SIDEBAR_MAX_WIDTH)] {
            let prefs = UiPrefs {
                sidebar_width: Some(saved),
                ..UiPrefs::default()
            };
            assert_eq!(Sidebars::from_prefs(&prefs).width, expected);
        }
    }

    #[test]
    fn agent_and_ssh_reserve_the_same_width_at_default_and_after_resizing() {
        let bars = Sidebars::from_prefs(&UiPrefs::default());
        for page in [DomainTab::Agent, DomainTab::Ssh] {
            let stage = 1480. - width(&bars, page, 1480.).unwrap();
            for preferred in [INSPECTOR_WIDTH, 675.] {
                let layout = InspectorLayout::new(stage, preferred, false);
                assert_eq!(layout.width, preferred);
                assert_eq!(layout.occupied_width(), preferred);
            }
        }
    }

    #[test]
    fn overlay_does_not_reserve_space_in_the_host_list() {
        let threshold = STAGE_MIN_WIDTH + INSPECTOR_MIN_WIDTH;
        let overlay = InspectorLayout::new(threshold - 1., INSPECTOR_WIDTH, false);
        assert!(overlay.overlay);
        assert_eq!(overlay.occupied_width(), 0.);
        let inline = InspectorLayout::new(threshold, INSPECTOR_WIDTH, false);
        assert!(!inline.overlay);
        assert_eq!(threshold - inline.occupied_width(), STAGE_MIN_WIDTH);
    }

    #[test]
    fn narrow_windows_preserve_preferred_width_and_keep_the_divider_clear() {
        let bars = Sidebars::from_prefs(&UiPrefs {
            sidebar_width: Some(420.),
            ..UiPrefs::default()
        });
        let narrow = 720.;
        let left = width(&bars, DomainTab::Agent, narrow).unwrap();
        assert_eq!(narrow - left, STAGE_MIN_WIDTH);
        let inspector = InspectorLayout::new(narrow - left, INSPECTOR_WIDTH, false);
        assert!(inspector.overlay);
        assert_eq!(inspector.width, narrow - left);
        assert_eq!(width(&bars, DomainTab::Agent, 1200.), Some(420.));
        let inspector = InspectorLayout::new(780., INSPECTOR_WIDTH, false);
        assert!(!inspector.overlay);
        assert_eq!(inspector.width, 780. - STAGE_MIN_WIDTH);
    }
}
