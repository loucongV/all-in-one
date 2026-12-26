use aio_workbench::UiPrefs;
use gpui::{
    App, Context, Div, InteractiveElement, IntoElement, MouseButton, Styled, div,
    prelude::FluentBuilder as _, px,
};

use crate::app_view::{AioApp, DomainTab, ResizeTarget};
use crate::theme::{
    BG_SIDEBAR, BORDER_STRONG, BORDER_SUBTLE, RADIUS_LG, RightPaneSize, SIDEBAR_MAX_WIDTH,
    SIDEBAR_MIN_WIDTH, SIDEBAR_WIDTH, STAGE_MIN_WIDTH, c,
};

pub(crate) struct Sidebars {
    pub agent_open: bool,
    pub settings_open: bool,
    pub ssh_open: bool,
    pub code_open: bool,
    pub sql_open: bool,
    pub vault_open: bool,
    pub width: f32,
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
        }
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

    pub fn set_open(&mut self, domain: DomainTab, open: bool) {
        let slot = match domain {
            DomainTab::Agent => &mut self.agent_open,
            DomainTab::Settings => &mut self.settings_open,
            DomainTab::Ssh => &mut self.ssh_open,
            DomainTab::Code => &mut self.code_open,
            DomainTab::Sql => &mut self.sql_open,
            DomainTab::Vault => &mut self.vault_open,
            DomainTab::Terminal => return,
        };
        *slot = open;
    }

    pub fn set_width(&mut self, width: f32, workspace_width: f32) {
        self.width = width
            .round()
            .clamp(SIDEBAR_MIN_WIDTH, Self::max_width(workspace_width));
    }

    fn toggle(&mut self, domain: DomainTab) {
        let next = !self.is_open(domain);
        self.set_open(domain, next);
    }

    pub fn max_width(workspace_width: f32) -> f32 {
        (workspace_width - STAGE_MIN_WIDTH).clamp(SIDEBAR_MIN_WIDTH, SIDEBAR_MAX_WIDTH)
    }

    pub fn layout(
        &self,
        domain: DomainTab,
        workspace_width: f32,
        resizing: bool,
    ) -> Option<SidebarLayout> {
        // 窗口缩小时只限制显示宽度，恢复窗口后继续使用上次拖动的宽度。
        self.is_open(domain).then_some(SidebarLayout {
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
    /// Recessed rounded left navigation island (twin-island architecture):
    /// sits symmetrically beside `island_surface()` on the deeper `shell_background()` trough
    /// with matching `RADIUS_LG` corners, `ml_3 mb_3` outer inset, and calmer `BG_SIDEBAR`
    /// luminance so visual focus naturally lands on the brighter right workspace island.
    pub fn panel(self) -> Div {
        div()
            .w(px((self.width - 12.0).max(160.0)))
            .flex_shrink_0()
            .min_h_0()
            .ml_3()
            .mb_3()
            .rounded(px(RADIUS_LG))
            .bg(c(BG_SIDEBAR))
            .border_1()
            .border_color(c(if self.resizing {
                BORDER_STRONG
            } else {
                BORDER_SUBTLE
            }))
            .shadow(crate::ui::sidebar_island_shadow())
            .overflow_hidden()
            .flex()
            .flex_col()
    }
}

/// Persisted per-tier preferred widths for all right-side panels managed by `AioApp`.
/// All right-side AI conversation splits (Wiki AI, Code AI, Terminal AI, and Global Bot Dock)
/// share the single `conversation` width so switching workspaces never shifts visual measure.
#[derive(Debug, Clone, Copy)]
pub(crate) struct RightPanes {
    pub compact: f32,
    pub conversation: f32,
    pub preview: f32,
}

impl RightPanes {
    pub fn from_prefs(prefs: &UiPrefs) -> Self {
        Self {
            compact: prefs
                .right_compact_width
                .map(|w| RightPaneSize::Compact.clamp_preferred(w))
                .unwrap_or(RightPaneSize::Compact.default_width()),
            conversation: prefs
                .right_conversation_width
                .or(prefs.code_agent_split_width)
                .or(prefs.bot_dock_width)
                .map(|w| RightPaneSize::Conversation.clamp_preferred(w))
                .unwrap_or(RightPaneSize::Conversation.default_width()),
            preview: prefs
                .right_preview_width
                .map(|w| RightPaneSize::Preview.clamp_preferred(w))
                .unwrap_or(RightPaneSize::Preview.default_width()),
        }
    }

    pub const fn tier_for_domain(domain: DomainTab) -> RightPaneSize {
        match domain {
            DomainTab::Ssh => RightPaneSize::Compact,
            DomainTab::Vault | DomainTab::Code | DomainTab::Terminal => RightPaneSize::Conversation,
            DomainTab::Agent | DomainTab::Sql | DomainTab::Settings => RightPaneSize::Preview,
        }
    }

    pub const fn width(self, size: RightPaneSize) -> f32 {
        match size {
            RightPaneSize::Compact => self.compact,
            RightPaneSize::Conversation => self.conversation,
            RightPaneSize::Preview => self.preview,
        }
    }

    pub fn set_width(&mut self, size: RightPaneSize, width: f32) {
        let clamped = size.clamp_preferred(width);
        match size {
            RightPaneSize::Compact => self.compact = clamped,
            RightPaneSize::Conversation => self.conversation = clamped,
            RightPaneSize::Preview => self.preview = clamped,
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct InspectorLayout {
    pub width: f32,
    pub overlay: bool,
    resizing: bool,
}

impl InspectorLayout {
    pub fn new(size: RightPaneSize, stage_width: f32, preferred: f32, resizing: bool) -> Self {
        // 窗口放不下三栏时，只覆盖主区，保留左侧导航。
        let overlay = stage_width < STAGE_MIN_WIDTH + size.min_width();
        let limit = if overlay {
            stage_width
        } else {
            size.max_for_stage(stage_width)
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

    /// Independent right-side rounded island (Bento multi-island architecture).
    /// Separated from the primary workspace island by an `8px` dark trough (`ml_2`)
    /// when inline, or elevated as a rounded floating drawer when narrow (`overlay`).
    pub fn panel(self, bg_token: u32) -> Div {
        crate::ui::island_frame(bg_token)
            .relative()
            .when(!self.overlay, |d| d.ml_2())
            .when(self.overlay, |d| {
                d.absolute()
                    .top_0()
                    .bottom_0()
                    .right_0()
                    .occlude()
                    .border_color(c(BORDER_STRONG))
                    .shadow(crate::ui::popover_shadow())
            })
            .when(!self.overlay && self.resizing, |d| {
                d.border_color(c(BORDER_STRONG))
            })
            .w(px(self.width))
            .flex_shrink_0()
            .h_full()
            .min_h_0()
            .min_w_0()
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

    /// Pure vertical trough resize seam aligned with the `8px` dark trough between the
    /// left sidebar island and main stage island. Invisible at rest; reveals a centered
    /// `3×40px` pill grip on hover or active drag (matching `ui::vertical_trough_seam`).
    pub fn render_sidebar_seam(
        &self,
        sidebar: SidebarLayout,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        crate::ui::vertical_trough_seam(
            "sidebar-seam-trigger",
            "sidebar-resize-seam",
            sidebar.resizing,
        )
        .absolute()
        .top_0()
        .bottom(px(12.0))
        .left(px(sidebar.width))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, _, _, cx| {
                this.resizing = Some(ResizeTarget::Sidebar);
                cx.stop_propagation();
                cx.notify();
            }),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn right_panes_use_three_tier_defaults_and_independent_domain_widths() {
        let mut panes = RightPanes::from_prefs(&UiPrefs::default());
        assert_eq!(panes.compact, 340.0);
        assert_eq!(panes.conversation, 420.0);
        assert_eq!(panes.preview, 520.0);

        // Legacy persisted bot_dock_width / code_agent_split_width hydrate the unified conversation tier.
        let from_bot = RightPanes::from_prefs(&UiPrefs {
            bot_dock_width: Some(500.0),
            ..UiPrefs::default()
        });
        assert_eq!(from_bot.conversation, 500.0);

        assert_eq!(RightPanes::tier_for_domain(DomainTab::Ssh), RightPaneSize::Compact);
        assert_eq!(
            RightPanes::tier_for_domain(DomainTab::Vault),
            RightPaneSize::Conversation
        );
        assert_eq!(RightPanes::tier_for_domain(DomainTab::Agent), RightPaneSize::Preview);

        // Resizing SSH (Compact) must never widen Agent Inspector (Preview) or Wiki AI.
        panes.set_width(RightPaneSize::Compact, 390.0);
        assert_eq!(panes.width(RightPaneSize::Compact), 390.0);
        assert_eq!(panes.width(RightPaneSize::Conversation), 420.0);
        assert_eq!(panes.width(RightPaneSize::Preview), 520.0);

        let stage = 1480. - SIDEBAR_WIDTH;
        let ssh_layout = InspectorLayout::new(
            RightPaneSize::Compact,
            stage,
            panes.width(RightPaneSize::Compact),
            false,
        );
        assert_eq!(ssh_layout.width, 390.0);
        assert_eq!(ssh_layout.occupied_width(), 390.0);
    }

    #[test]
    fn overlay_threshold_adapts_per_tier_and_does_not_reserve_host_list_space() {
        for tier in [
            RightPaneSize::Compact,
            RightPaneSize::Conversation,
            RightPaneSize::Preview,
        ] {
            let threshold = STAGE_MIN_WIDTH + tier.min_width();
            let overlay = InspectorLayout::new(tier, threshold - 1., tier.default_width(), false);
            assert!(overlay.overlay);
            assert_eq!(overlay.occupied_width(), 0.);
            let inline = InspectorLayout::new(tier, threshold, tier.default_width(), false);
            assert!(!inline.overlay);
            assert_eq!(threshold - inline.occupied_width(), STAGE_MIN_WIDTH);
        }
    }

    #[test]
    fn narrow_windows_preserve_preferred_width_and_keep_the_divider_clear() {
        let bars = Sidebars::from_prefs(&UiPrefs {
            sidebar_width: Some(420.),
            ..UiPrefs::default()
        });
        let narrow = 760.;
        let left = width(&bars, DomainTab::Agent, narrow).unwrap();
        assert_eq!(narrow - left, STAGE_MIN_WIDTH);
        let inspector = InspectorLayout::new(
            RightPaneSize::Preview,
            narrow - left,
            RightPaneSize::Preview.default_width(),
            false,
        );
        assert!(inspector.overlay);
        assert_eq!(inspector.width, narrow - left);
        assert_eq!(width(&bars, DomainTab::Agent, 1200.), Some(420.));
        let inspector = InspectorLayout::new(
            RightPaneSize::Preview,
            780.,
            RightPaneSize::Preview.default_width(),
            false,
        );
        assert!(!inspector.overlay);
        assert_eq!(inspector.width, 780. - STAGE_MIN_WIDTH);
    }
}
