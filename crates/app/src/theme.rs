use aio_workbench::SessionStatus;
use gpui::{AnyView, App, ElementId, Hsla, Styled, Window, px, rgb};
use gpui_component::tooltip::Tooltip;
use gpui_component::{
    Icon, Sizable,
    button::{Button, ButtonVariants},
    theme::Theme,
};
pub use gpui_kit_assets::IconName;

// Neutral Carbon Surface Hierarchy (Single Source of Truth)
pub const BG_CANVAS: u32 = 0x0E0F12;
pub const BG_CHROME: u32 = 0x121316;
pub const BG_PANEL: u32 = 0x15161A;
pub const BG_CARD: u32 = 0x1C1E23;
pub const BG_INPUT: u32 = 0x181A1F;
pub const BG_HOVER: u32 = 0x23262D;
pub const BG_ACTIVE: u32 = 0x2A2E37;

// Hairline Borders
pub const BORDER_SUBTLE: u32 = 0x24262C;
pub const BORDER_STRONG: u32 = 0x323640;

// Typography Hierarchy
pub const TEXT_PRIMARY: u32 = 0xECEEF2;
pub const TEXT_SECONDARY: u32 = 0x9CA3AF;
pub const TEXT_MUTED: u32 = 0x6B7280;

// Restrained Semantic Accents
pub const ACCENT_BLUE: u32 = 0x3B82F6;
pub const ACCENT_BLUE_BG: u32 = 0x17253B;
pub const ACCENT_GREEN: u32 = 0x22C55E;
pub const ACCENT_GREEN_BG: u32 = 0x12291D;
pub const ACCENT_AMBER: u32 = 0xEAB308;
pub const ACCENT_AMBER_BG: u32 = 0x2B2311;
pub const ACCENT_RED: u32 = 0xEF4444;
pub const ACCENT_RED_BG: u32 = 0x2C1518;

pub fn apply_button_colors(theme: &mut Theme) {
    theme.button_primary = c(ACCENT_BLUE_BG);
    theme.button_primary_hover = c(0x203657);
    theme.button_primary_active = c(0x25416B);
    theme.button_primary_foreground = c(0x97C4FF);
    theme.button_secondary = c(BG_HOVER);
    theme.button_secondary_hover = c(BG_ACTIVE);
    theme.button_secondary_active = c(BORDER_STRONG);
    theme.button_secondary_foreground = c(0xCFD4DD);
    theme.button_danger = c(ACCENT_RED_BG);
    theme.button_danger_hover = c(0x421F25);
    theme.button_danger_active = c(0x53242A);
    theme.button_danger_foreground = c(0xFF9DA5);
    theme.button_success = c(ACCENT_GREEN_BG);
    theme.button_success_hover = c(0x173B29);
    theme.button_success_active = c(0x1C4934);
    theme.button_success_foreground = c(0x86E3AD);
    // Ghost buttons inherit the secondary foreground and accent hover colors.
    theme.secondary_foreground = c(0xB1B8C4);
    theme.accent_foreground = c(TEXT_PRIMARY);
}

pub fn action_button(id: impl Into<ElementId>) -> Button {
    Button::new(id)
        .small()
        .ghost()
        .h(px(28.))
        .px_2p5()
        .rounded(px(6.))
}

// Layout Metrics
pub const TITLEBAR_HEIGHT: f32 = 38.0;
pub const SUBBAR_HEIGHT: f32 = 38.0;
pub const STATUSBAR_HEIGHT: f32 = 26.0;
pub const RAIL_WIDTH: f32 = 46.0;
pub const STAGE_MIN_WIDTH: f32 = 360.0;
pub const SIDEBAR_WIDTH: f32 = 252.0;
pub const SIDEBAR_MIN_WIDTH: f32 = 200.0;
pub const SIDEBAR_MAX_WIDTH: f32 = 420.0;
pub const INSPECTOR_WIDTH: f32 = 560.0;
pub const INSPECTOR_MIN_WIDTH: f32 = 380.0;
pub const INSPECTOR_MAX_WIDTH: f32 = 960.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModalSize {
    /// Compact confirmations and single-field inputs.
    #[allow(dead_code)]
    Sm,
    /// Standard forms and command palette (e.g. New Session, Ctrl+K).
    Md,
    /// Content-rich pickers and configuration dialogs (e.g. Add Workspace, Import, SSH/SQL).
    Lg,
}

impl ModalSize {
    pub const fn width_px(self) -> f32 {
        match self {
            Self::Sm => 480.0,
            Self::Md => 640.0,
            Self::Lg => 780.0,
        }
    }
}

pub fn c(hex: u32) -> Hsla {
    rgb(hex).into()
}

pub fn icon(name: IconName, size_px: f32) -> Icon {
    Icon::new(name).size(px(size_px))
}

pub fn tip(text: &'static str) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    move |window, cx| Tooltip::new(text).build(window, cx)
}

pub fn status_color(status: SessionStatus) -> Hsla {
    match status {
        SessionStatus::Idle => c(ACCENT_GREEN),
        SessionStatus::Connecting => c(ACCENT_BLUE),
        SessionStatus::Running => c(ACCENT_BLUE),
        SessionStatus::WaitingPermission => c(ACCENT_AMBER),
        SessionStatus::Interrupted => c(ACCENT_AMBER),
        SessionStatus::Error => c(ACCENT_RED),
    }
}

pub fn format_tokens(count: u64) -> String {
    if count >= 1_000_000 {
        format!("{:.2}M", count as f64 / 1_000_000.0)
    } else if count >= 1_000 {
        format!("{:.1}K", count as f64 / 1_000.0)
    } else {
        count.to_string()
    }
}

pub fn format_pct(fraction: f64) -> String {
    format!("{:.1}%", fraction.clamp(0.0, 1.0) * 100.0)
}

pub fn format_pct_int(fraction: f64) -> String {
    format!("{}%", (fraction.clamp(0.0, 1.0) * 100.0).round() as u32)
}

pub fn agent_icon(kind: aio_agent::AgentKind, size: f32) -> gpui::Img {
    use gpui::{Image, ImageFormat};
    use std::sync::{Arc, LazyLock};
    static AGY: LazyLock<Arc<Image>> = LazyLock::new(|| {
        Arc::new(Image::from_bytes(
            ImageFormat::Png,
            include_bytes!("../assets/agents/antigravity.png").to_vec(),
        ))
    });
    static CODEX: LazyLock<Arc<Image>> = LazyLock::new(|| {
        Arc::new(Image::from_bytes(
            ImageFormat::Png,
            include_bytes!("../assets/agents/codex.png").to_vec(),
        ))
    });
    let image = match kind {
        aio_agent::AgentKind::Agy => &*AGY,
        aio_agent::AgentKind::Codex => &*CODEX,
    };
    gpui::img(image.clone()).size(px(size)).flex_shrink_0()
}

// Terminal palette, indexed by ANSI color number.
pub const TERMINAL_ANSI: [u32; 16] = [
    0x1C1E24, 0xF47882, 0x7FD6A4, 0xE7C776, 0x66ABFF, 0xC599F6, 0x6CCED8, 0xD3DAE4, 0x707888,
    0xFF959B, 0x9DE5B6, 0xF8DFA0, 0x8CC2FF, 0xD9B4FF, 0x91E8EC, 0xF4F6FB,
];
pub const TERMINAL_SELECTION: u32 = 0x264A76;
