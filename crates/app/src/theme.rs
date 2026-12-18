use aio_workbench::SessionStatus;
use gpui::{Hsla, rgb};

pub const BG_VOID: u32 = 0x070B12;
pub const BG_SURFACE: u32 = 0x0C121D;
pub const BG_ELEVATED: u32 = 0x111927;
pub const BG_CARD: u32 = 0x141E2E;
pub const BG_HOVER: u32 = 0x1A273B;
pub const BG_SELECTED: u32 = 0x1B2B44;

pub const BORDER_SUBTLE: u32 = 0x1F2D42;
pub const BORDER_STRONG: u32 = 0x2E425F;

pub const TEXT_PRIMARY: u32 = 0xE6EEF8;
pub const TEXT_SECONDARY: u32 = 0x9FB0C7;
pub const TEXT_MUTED: u32 = 0x677992;

pub const ACCENT_CYAN: u32 = 0x38BDF8;
pub const ACCENT_GREEN: u32 = 0x34D399;
pub const ACCENT_AMBER: u32 = 0xF59E0B;
pub const ACCENT_ROSE: u32 = 0xFB7185;
pub const ACCENT_INDIGO: u32 = 0x818CF8;

pub const DIFF_ADD_BG: u32 = 0x102822;
pub const DIFF_DEL_BG: u32 = 0x2D141C;

pub fn c(hex: u32) -> Hsla {
    rgb(hex).into()
}

pub fn status_color(status: SessionStatus) -> Hsla {
    match status {
        SessionStatus::Idle => c(TEXT_MUTED),
        SessionStatus::Connecting => c(ACCENT_INDIGO),
        SessionStatus::Running => c(ACCENT_CYAN),
        SessionStatus::WaitingPermission => c(ACCENT_AMBER),
        SessionStatus::Interrupted => c(ACCENT_AMBER),
        SessionStatus::Error => c(ACCENT_ROSE),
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
    format!("{}%", (fraction.clamp(0.0, 1.0) * 100.0).round() as u32)
}
