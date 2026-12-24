use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

use aio_workbench::{SessionStatus, UiThemeMode};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyView, App, Context, Div, ElementId, Entity, Hsla, IntoElement, ParentElement, Rems, Styled,
    Window, canvas, div, px, rems, rgb,
};
use gpui_component::highlighter::{FontStyle, FontWeightContent, HighlightTheme, ThemeStyle};
use gpui_component::input::{Input, InputState};
use gpui_component::menu::{DropdownMenu as _, PopupMenu};
use gpui_component::text::TextViewStyle;
use gpui_component::theme::{Theme, ThemeMode};
use gpui_component::tooltip::Tooltip;
use gpui_component::{
    Icon, Sizable,
    button::{Button, ButtonVariants},
};
pub use gpui_kit_assets::IconName;

// ---------------------------------------------------------------------------
// Dynamic Dual-Theme Semantic Color Token Engine (Single Source of Truth)
// ---------------------------------------------------------------------------
// Semantic tokens use top-byte tag `0x01` (`0x0100_0000 | id`), which never
// collides with 24-bit RGB hex literals (`0x00RRGGBB`). `c(token)` resolves
// every token in O(1) against the active theme palette (Graphite Dark or
// Warm Paper Light) so the entire app switches themes atomically.

const TOKEN_TAG: u32 = 0x0100_0000;
const TOKEN_TAG_MASK: u32 = 0xFF00_0000;

const fn tok(id: u32) -> u32 {
    TOKEN_TAG | id
}

static ACTIVE_THEME_MODE: AtomicU8 = AtomicU8::new(0); // 0 = Dark, 1 = Light

pub fn active_theme_mode() -> UiThemeMode {
    match ACTIVE_THEME_MODE.load(Ordering::Relaxed) {
        1 => UiThemeMode::Light,
        _ => UiThemeMode::Dark,
    }
}

pub fn is_light_theme() -> bool {
    active_theme_mode() == UiThemeMode::Light
}

pub fn set_active_theme_mode_raw(mode: UiThemeMode) {
    let val = match mode {
        UiThemeMode::Dark => 0,
        UiThemeMode::Light => 1,
    };
    ACTIVE_THEME_MODE.store(val, Ordering::Relaxed);
}

// Surface Hierarchy
pub const BG_CANVAS: u32 = tok(0);
pub const BG_CHROME: u32 = tok(1);
pub const BG_PANEL: u32 = tok(2);
pub const BG_CARD: u32 = tok(3);
pub const BG_INPUT: u32 = tok(4);
pub const BG_HOVER: u32 = tok(5);
pub const BG_ACTIVE: u32 = tok(6);

// High-Contrast Monochrome CTA (Quire charcoal in Light / refined mist in Dark)
pub const CTA_BG: u32 = tok(7);
pub const CTA_HOVER: u32 = tok(8);
pub const CTA_FG: u32 = tok(9);

// Hairline Borders
pub const BORDER_SUBTLE: u32 = tok(10);
pub const BORDER_STRONG: u32 = tok(11);

// Typography Hierarchy
pub const TEXT_PRIMARY: u32 = tok(12);
pub const TEXT_SECONDARY: u32 = tok(13);
pub const TEXT_MUTED: u32 = tok(14);
pub const TEXT_ON_PRIMARY: u32 = tok(15);

// Restrained Semantic Accents
pub const ACCENT_BLUE: u32 = tok(16);
pub const ACCENT_BLUE_BG: u32 = tok(17);
pub const ACCENT_BLUE_BORDER: u32 = tok(18);
pub const ACCENT_BLUE_TEXT: u32 = tok(19);
pub const ACCENT_GREEN: u32 = tok(20);
pub const ACCENT_GREEN_BG: u32 = tok(21);
pub const ACCENT_GREEN_BORDER: u32 = tok(22);
pub const ACCENT_GREEN_TEXT: u32 = tok(23);
pub const ACCENT_AMBER: u32 = tok(24);
pub const ACCENT_AMBER_BG: u32 = tok(25);
pub const ACCENT_AMBER_BORDER: u32 = tok(26);
pub const ACCENT_RED: u32 = tok(27);
pub const ACCENT_RED_BG: u32 = tok(28);
pub const ACCENT_RED_BORDER: u32 = tok(29);
pub const ACCENT_RED_TEXT: u32 = tok(30);
pub const ACCENT_PURPLE: u32 = tok(31);
pub const ACCENT_PURPLE_BG: u32 = tok(32);
pub const ACCENT_PURPLE_BORDER: u32 = tok(33);

// Code Editor Surfaces
pub const EDITOR_BG: u32 = tok(34);
pub const EDITOR_GUTTER_BG: u32 = tok(35);
pub const EDITOR_ACTIVE_LINE: u32 = tok(36);
pub const EDITOR_FG: u32 = tok(37);
pub const EDITOR_FG_STRONG: u32 = tok(38);
pub const EDITOR_CARET: u32 = tok(39);
pub const EDITOR_LINE_NUMBER: u32 = tok(40);
pub const EDITOR_ACTIVE_LINE_NUMBER: u32 = tok(41);
pub const EDITOR_INVISIBLE: u32 = tok(42);
pub const EDITOR_SELECTION: u32 = tok(43);
pub const EDITOR_LINK: u32 = tok(44);
pub const EDITOR_LINK_HOVER: u32 = tok(45);

// Syntax Tokens (Islands Dark & Islands Light)
pub const SYN_KEYWORD: u32 = tok(46);
pub const SYN_STRING: u32 = tok(47);
pub const SYN_ESCAPE: u32 = tok(48);
pub const SYN_REGEXP: u32 = tok(49);
pub const SYN_NUMBER: u32 = tok(50);
pub const SYN_TYPE: u32 = tok(51);
pub const SYN_FUNCTION: u32 = tok(52);
pub const SYN_FUNCTION_CALL: u32 = tok(53);
pub const SYN_ANNOTATION: u32 = tok(54);
pub const SYN_PROPERTY: u32 = tok(55);
pub const SYN_CONSTANT: u32 = tok(56);
pub const SYN_BUILTIN: u32 = tok(57);
pub const SYN_SELF: u32 = tok(58);
pub const SYN_COMMENT: u32 = tok(59);
pub const SYN_DOC_COMMENT: u32 = tok(60);
pub const SYN_TAG: u32 = tok(61);
pub const SYN_VARIABLE: u32 = tok(62);
pub const SYN_PUNCT: u32 = tok(63);

// Project Tree Semantic Colors
pub const TREE_BG: u32 = BG_CHROME;
pub const TREE_INDENT_GUIDE: u32 = BORDER_SUBTLE;
pub const TREE_ROW_HOVER_BG: u32 = BG_HOVER;
pub const TREE_ROW_SELECTED_BG: u32 = tok(64);
pub const TREE_ROW_EXCLUDED_BG: u32 = tok(65);
pub const TREE_ROW_EXCLUDED_HOVER_BG: u32 = tok(66);
pub const TREE_TEXT_EXCLUDED: u32 = tok(67);
pub const TREE_TEXT_DOTFILE: u32 = tok(68);
pub const TREE_TEXT_MODULE: u32 = tok(69);
pub const TREE_TEXT_NORMAL: u32 = tok(70);
pub const TREE_DIR_NORMAL: u32 = tok(71);
pub const TREE_DIR_MODULE: u32 = tok(72);
pub const TREE_DIR_MODULE_BADGE: u32 = tok(73);
pub const TREE_DIR_SOURCE_ROOT: u32 = tok(74);
pub const TREE_DIR_TEST_ROOT: u32 = tok(75);
pub const TREE_DIR_RESOURCES_ROOT: u32 = tok(76);
pub const TREE_DIR_RESOURCES_BADGE: u32 = tok(77);
pub const TREE_DIR_EXCLUDED: u32 = tok(78);
pub const TREE_FILE_MAVEN: u32 = tok(79);
pub const TREE_FILE_SPRING_CONFIG: u32 = tok(80);
pub const TREE_FILE_JVM: u32 = tok(81);
pub const TREE_FILE_MARKUP: u32 = tok(82);
pub const TREE_FILE_GO: u32 = tok(83);
pub const TREE_FILE_RUST: u32 = tok(84);
pub const TREE_FILE_JS_TS: u32 = tok(85);
pub const TREE_FILE_PYTHON: u32 = tok(86);
pub const TREE_FILE_DATA: u32 = tok(87);
pub const TREE_FILE_IMAGE: u32 = tok(88);
pub const TREE_FILE_TEXT: u32 = tok(89);

// IntelliJ IDEA Diff Palette (Dark & Light)
pub const DIFF_MOD_LINE_BG: u32 = tok(90);
pub const DIFF_MOD_INLINE_BG: u32 = tok(91);
pub const DIFF_MOD_GUTTER_BG: u32 = tok(92);
pub const DIFF_MOD_ACCENT: u32 = tok(93);
pub const DIFF_ADD_LINE_BG: u32 = tok(94);
pub const DIFF_ADD_INLINE_BG: u32 = tok(95);
pub const DIFF_ADD_GUTTER_BG: u32 = tok(96);
pub const DIFF_ADD_ACCENT: u32 = tok(97);
pub const DIFF_DEL_LINE_BG: u32 = tok(98);
pub const DIFF_DEL_INLINE_BG: u32 = tok(99);
pub const DIFF_DEL_GUTTER_BG: u32 = tok(100);
pub const DIFF_DEL_ACCENT: u32 = tok(101);
pub const DIFF_EMPTY_SLOT_BG: u32 = tok(102);
pub const DIFF_SPINE_BG: u32 = tok(103);
pub const DIFF_FOLD_ROW_BG: u32 = tok(104);

const TOKEN_COUNT: usize = 105;

/// Graphite Dark — inspired by Precision Telemetry (Pulse) + JetBrains Islands Dark.
const DARK_PALETTE: [u32; TOKEN_COUNT] = [
    // 0..7 Surfaces (Linear / IntelliJ Islands: deep outer shell -> elevated graphite island)
    0x16171B, // BG_CANVAS (elevated main workspace island)
    0x111215, // BG_CHROME (continuous outer shell: titlebar, rail, sidebar, statusbar)
    0x1B1D23, // BG_PANEL (grouped cards & secondary surfaces inside island)
    0x20232B, // BG_CARD (composer, floating popovers, elevated items)
    0x191B21, // BG_INPUT
    0x242730, // BG_HOVER
    0x2C303A, // BG_ACTIVE
    // 7..10 Monochrome CTA
    0xE8EAF0, // CTA_BG
    0xF5F6FA, // CTA_HOVER
    0x131417, // CTA_FG
    // 10..12 Borders
    0x25272E, // BORDER_SUBTLE
    0x343844, // BORDER_STRONG
    // 12..16 Typography
    0xECEEF2, // TEXT_PRIMARY
    0x9CA2AE, // TEXT_SECONDARY
    0x69707E, // TEXT_MUTED
    0xF8FAFC, // TEXT_ON_PRIMARY
    // 16..34 Accents
    0x5A92E8, // ACCENT_BLUE
    0x1A2538, // ACCENT_BLUE_BG
    0x2B4266, // ACCENT_BLUE_BORDER
    0x9BC2F8, // ACCENT_BLUE_TEXT
    0x5EC293, // ACCENT_GREEN (calm Pulse mint)
    0x162922, // ACCENT_GREEN_BG
    0x24473A, // ACCENT_GREEN_BORDER
    0x8FE0B9, // ACCENT_GREEN_TEXT
    0xE2AE4B, // ACCENT_AMBER
    0x292214, // ACCENT_AMBER_BG
    0x4A3A1B, // ACCENT_AMBER_BORDER
    0xE06C75, // ACCENT_RED (calm coral)
    0x2C1A1D, // ACCENT_RED_BG
    0x522930, // ACCENT_RED_BORDER
    0xF5A4AA, // ACCENT_RED_TEXT
    0xA88BF5, // ACCENT_PURPLE
    0x221C35, // ACCENT_PURPLE_BG
    0x43356E, // ACCENT_PURPLE_BORDER
    // 34..46 Editor Surfaces
    0x17181C, // EDITOR_BG
    0x17181C, // EDITOR_GUTTER_BG
    0x1F2127, // EDITOR_ACTIVE_LINE
    0xBCBEC4, // EDITOR_FG
    0xDFE1E5, // EDITOR_FG_STRONG
    0xCED0D6, // EDITOR_CARET
    0x4B5059, // EDITOR_LINE_NUMBER
    0xA1A3AB, // EDITOR_ACTIVE_LINE_NUMBER
    0x323438, // EDITOR_INVISIBLE
    0x214283, // EDITOR_SELECTION
    0x5A92E8, // EDITOR_LINK
    0x78AAFA, // EDITOR_LINK_HOVER
    // 46..64 Syntax (Islands Dark)
    0xCF8E6D, // SYN_KEYWORD
    0x6AAB73, // SYN_STRING
    0xCF8E6D, // SYN_ESCAPE
    0x42C3D4, // SYN_REGEXP
    0x2AACB8, // SYN_NUMBER
    0xBCBEC4, // SYN_TYPE
    0x56A8F5, // SYN_FUNCTION
    0xBCBEC4, // SYN_FUNCTION_CALL
    0xB3AE60, // SYN_ANNOTATION
    0xC77DBB, // SYN_PROPERTY
    0xC77DBB, // SYN_CONSTANT
    0x8888C6, // SYN_BUILTIN
    0x94558D, // SYN_SELF
    0x7A7E85, // SYN_COMMENT
    0x5F826B, // SYN_DOC_COMMENT
    0xD5B778, // SYN_TAG
    0xBCBEC4, // SYN_VARIABLE
    0xBCBEC4, // SYN_PUNCT
    // 64..90 Project Tree
    0x232C3D, // TREE_ROW_SELECTED_BG
    0x1E1A14, // TREE_ROW_EXCLUDED_BG
    0x262018, // TREE_ROW_EXCLUDED_HOVER_BG
    0xC49A6C, // TREE_TEXT_EXCLUDED
    0xB88A52, // TREE_TEXT_DOTFILE
    0xDFE1E5, // TREE_TEXT_MODULE
    0xCED0D6, // TREE_TEXT_NORMAL
    0x868A91, // TREE_DIR_NORMAL
    0x9DA0A8, // TREE_DIR_MODULE
    0x5A92E8, // TREE_DIR_MODULE_BADGE
    0x4A85E0, // TREE_DIR_SOURCE_ROOT
    0x5EC293, // TREE_DIR_TEST_ROOT
    0x868A91, // TREE_DIR_RESOURCES_ROOT
    0xD4A754, // TREE_DIR_RESOURCES_BADGE
    0xC78D46, // TREE_DIR_EXCLUDED
    0x5A92E8, // TREE_FILE_MAVEN
    0x5EC293, // TREE_FILE_SPRING_CONFIG
    0x5A92E8, // TREE_FILE_JVM
    0xE09145, // TREE_FILE_MARKUP
    0x4DB8D9, // TREE_FILE_GO
    0xDE7E4F, // TREE_FILE_RUST
    0x4A85E0, // TREE_FILE_JS_TS
    0x56A8F5, // TREE_FILE_PYTHON
    0xC77DBB, // TREE_FILE_DATA
    0x5A92E8, // TREE_FILE_IMAGE
    0x9DA0A8, // TREE_FILE_TEXT
    // 90..105 IDEA Diff Dark
    0x1F3144, // DIFF_MOD_LINE_BG
    0x35587E, // DIFF_MOD_INLINE_BG
    0x263B52, // DIFF_MOD_GUTTER_BG
    0x4A88C7, // DIFF_MOD_ACCENT
    0x1B3126, // DIFF_ADD_LINE_BG
    0x2C5640, // DIFF_ADD_INLINE_BG
    0x20392C, // DIFF_ADD_GUTTER_BG
    0x5EC293, // DIFF_ADD_ACCENT
    0x302024, // DIFF_DEL_LINE_BG
    0x572B33, // DIFF_DEL_INLINE_BG
    0x382429, // DIFF_DEL_GUTTER_BG
    0xC95B63, // DIFF_DEL_ACCENT
    0x191B20, // DIFF_EMPTY_SLOT_BG
    0x1C1E24, // DIFF_SPINE_BG
    0x21242C, // DIFF_FOLD_ROW_BG
];

/// Pure Light — inspired by ChatGPT Desktop & IntelliJ New UI Light.
/// Pure airy white canvas (`#FFFFFF`) paired with crisp neutral zinc chrome (`#F7F7F8` / `#F9F9FA`),
/// zero yellow/warm cast, obsidian CTA (`#0D0D0D`), and WCAG AA+ neutral ink contrast.
const LIGHT_PALETTE: [u32; TOKEN_COUNT] = [
    // 0..7 Surfaces (Linear / IntelliJ Islands: quiet neutral shell -> pure white island)
    0xFFFFFF, // BG_CANVAS (pure airy white workspace island)
    0xF3F4F6, // BG_CHROME (continuous outer shell: titlebar, rail, sidebar, statusbar)
    0xF7F8FA, // BG_PANEL (grouped cards & secondary surfaces inside island)
    0xFFFFFF, // BG_CARD (composer, floating popovers, tactile active keycaps)
    0xFFFFFF, // BG_INPUT
    0xEAECEF, // BG_HOVER
    0xE2E5EA, // BG_ACTIVE (clean neutral selection pill)
    // 7..10 Monochrome CTA (ChatGPT signature obsidian)
    0x0D0D0D, // CTA_BG
    0x27272A, // CTA_HOVER
    0xFFFFFF, // CTA_FG
    // 10..12 Borders (whisper-light modern hairlines)
    0xE5E7EB, // BORDER_SUBTLE
    0xD1D5DB, // BORDER_STRONG
    // 12..16 Typography (pure neutral ink — zero brown/yellow cast)
    0x0D0D0D, // TEXT_PRIMARY (~19.5:1 on white)
    0x4B4B52, // TEXT_SECONDARY (~8.6:1 on white)
    0x6B6B76, // TEXT_MUTED (~5.3:1 on white, WCAG AA+)
    0xFFFFFF, // TEXT_ON_PRIMARY
    // 16..34 Accents (clean modern palette on pure white)
    0x2563EB, // ACCENT_BLUE
    0xEFF6FF, // ACCENT_BLUE_BG
    0xBFDBFE, // ACCENT_BLUE_BORDER
    0x1D4ED8, // ACCENT_BLUE_TEXT
    0x10A37F, // ACCENT_GREEN (clean emerald)
    0xECFDF5, // ACCENT_GREEN_BG
    0xA7F3D0, // ACCENT_GREEN_BORDER
    0x047857, // ACCENT_GREEN_TEXT
    0xB45309, // ACCENT_AMBER
    0xFEF3C7, // ACCENT_AMBER_BG
    0xFDE68A, // ACCENT_AMBER_BORDER
    0xDC2626, // ACCENT_RED
    0xFEF2F2, // ACCENT_RED_BG
    0xFECACA, // ACCENT_RED_BORDER
    0xB91C1C, // ACCENT_RED_TEXT
    0x7C3AED, // ACCENT_PURPLE
    0xF5F3FF, // ACCENT_PURPLE_BG
    0xDDD6FE, // ACCENT_PURPLE_BORDER
    // 34..46 Editor Surfaces (Pure Light / GitHub + IntelliJ Light)
    0xFFFFFF, // EDITOR_BG
    0xFAFAFB, // EDITOR_GUTTER_BG
    0xF4F6FA, // EDITOR_ACTIVE_LINE
    0x1F2328, // EDITOR_FG
    0x0D0D0D, // EDITOR_FG_STRONG
    0x0D0D0D, // EDITOR_CARET
    0x8C959F, // EDITOR_LINE_NUMBER
    0x24292F, // EDITOR_ACTIVE_LINE_NUMBER
    0xD8DEE4, // EDITOR_INVISIBLE
    0xD0E4FF, // EDITOR_SELECTION
    0x2563EB, // EDITOR_LINK
    0x1D4ED8, // EDITOR_LINK_HOVER
    // 46..64 Syntax (JetBrains Light / Islands Light)
    0x0033B3, // SYN_KEYWORD
    0x067D17, // SYN_STRING
    0x0037A6, // SYN_ESCAPE
    0x264EFF, // SYN_REGEXP
    0x1750EB, // SYN_NUMBER
    0x1F2328, // SYN_TYPE
    0x00627A, // SYN_FUNCTION
    0x1F2328, // SYN_FUNCTION_CALL
    0x8C7300, // SYN_ANNOTATION
    0x871094, // SYN_PROPERTY
    0x871094, // SYN_CONSTANT
    0x5A3E99, // SYN_BUILTIN
    0x7A2E7A, // SYN_SELF
    0x6E7781, // SYN_COMMENT
    0x57755C, // SYN_DOC_COMMENT
    0x0033B3, // SYN_TAG
    0x1F2328, // SYN_VARIABLE
    0x3B4048, // SYN_PUNCT
    // 64..90 Project Tree
    0xE8F0FE, // TREE_ROW_SELECTED_BG
    0xF6F1E6, // TREE_ROW_EXCLUDED_BG
    0xEEE7D8, // TREE_ROW_EXCLUDED_HOVER_BG
    0x8C622B, // TREE_TEXT_EXCLUDED
    0x6E7781, // TREE_TEXT_DOTFILE
    0x0D0D0D, // TREE_TEXT_MODULE
    0x24292F, // TREE_TEXT_NORMAL
    0x6E7781, // TREE_DIR_NORMAL
    0x4B5563, // TREE_DIR_MODULE
    0x2563EB, // TREE_DIR_MODULE_BADGE
    0x2563EB, // TREE_DIR_SOURCE_ROOT
    0x10A37F, // TREE_DIR_TEST_ROOT
    0x6E7781, // TREE_DIR_RESOURCES_ROOT
    0xB45309, // TREE_DIR_RESOURCES_BADGE
    0x9C6B28, // TREE_DIR_EXCLUDED
    0x2563EB, // TREE_FILE_MAVEN
    0x10A37F, // TREE_FILE_SPRING_CONFIG
    0x2563EB, // TREE_FILE_JVM
    0xC25E00, // TREE_FILE_MARKUP
    0x0284C7, // TREE_FILE_GO
    0xC2410C, // TREE_FILE_RUST
    0x2563EB, // TREE_FILE_JS_TS
    0x1D65A6, // TREE_FILE_PYTHON
    0x7C3AED, // TREE_FILE_DATA
    0x2563EB, // TREE_FILE_IMAGE
    0x4B5563, // TREE_FILE_TEXT
    // 90..105 IDEA Diff Light (crisp neutral tones on pure white)
    0xE6F0FC, // DIFF_MOD_LINE_BG
    0xBED8F8, // DIFF_MOD_INLINE_BG
    0xDAE8FA, // DIFF_MOD_GUTTER_BG
    0x2563EB, // DIFF_MOD_ACCENT
    0xE6F7ED, // DIFF_ADD_LINE_BG
    0xBCEAD0, // DIFF_ADD_INLINE_BG
    0xD7F2E2, // DIFF_ADD_GUTTER_BG
    0x10A37F, // DIFF_ADD_ACCENT
    0xFCEBEC, // DIFF_DEL_LINE_BG
    0xF7C6CA, // DIFF_DEL_INLINE_BG
    0xF9DCE0, // DIFF_DEL_GUTTER_BG
    0xDC2626, // DIFF_DEL_ACCENT
    0xF6F6F8, // DIFF_EMPTY_SLOT_BG
    0xF3F4F6, // DIFF_SPINE_BG
    0xEFF1F5, // DIFF_FOLD_ROW_BG
];

#[inline]
pub fn resolve_hex(token_or_hex: u32) -> u32 {
    if (token_or_hex & TOKEN_TAG_MASK) == TOKEN_TAG {
        let idx = (token_or_hex & 0x00FF_FFFF) as usize;
        let table = if is_light_theme() {
            &LIGHT_PALETTE
        } else {
            &DARK_PALETTE
        };
        table.get(idx).copied().unwrap_or(0xFF00FF)
    } else {
        token_or_hex
    }
}

pub fn c(token_or_hex: u32) -> Hsla {
    rgb(resolve_hex(token_or_hex)).into()
}

pub fn apply_button_colors(theme: &mut Theme) {
    theme.shadow = false;
    let light = is_light_theme();
    theme.button = c(BG_CARD);
    theme.button_hover = c(BG_HOVER);
    theme.button_active = c(BG_ACTIVE);
    theme.button_foreground = c(TEXT_PRIMARY);

    // Primary CTA: Quire charcoal in Warm Paper Light, crisp cobalt in Graphite Dark.
    if light {
        theme.primary = c(CTA_BG);
        theme.primary_hover = c(CTA_HOVER);
        theme.primary_active = c(0x111110);
        theme.primary_foreground = c(CTA_FG);
        theme.button_primary = c(CTA_BG);
        theme.button_primary_hover = c(CTA_HOVER);
        theme.button_primary_active = c(0x111110);
        theme.button_primary_foreground = c(CTA_FG);
    } else {
        theme.primary = c(0x3B76E1);
        theme.primary_hover = c(0x4D86EC);
        theme.primary_active = c(0x2F64C7);
        theme.primary_foreground = c(TEXT_ON_PRIMARY);
        theme.button_primary = c(0x326AD2);
        theme.button_primary_hover = c(0x3E78E3);
        theme.button_primary_active = c(0x295BB8);
        theme.button_primary_foreground = c(TEXT_ON_PRIMARY);
    }

    let secondary_bg = if light { c(BG_CHROME) } else { c(BG_CARD) };
    theme.secondary = secondary_bg;
    theme.secondary_hover = c(BG_HOVER);
    theme.secondary_active = c(BG_ACTIVE);
    theme.secondary_foreground = c(TEXT_SECONDARY);
    theme.button_secondary = secondary_bg;
    theme.button_secondary_hover = c(BG_HOVER);
    theme.button_secondary_active = c(BG_ACTIVE);
    theme.button_secondary_foreground = c(TEXT_PRIMARY);

    theme.danger = c(ACCENT_RED);
    theme.button_danger = c(ACCENT_RED_BG);
    theme.button_danger_hover = if light { c(0xF6D8DB) } else { c(0x442228) };
    theme.button_danger_active = if light { c(0xEFC5CA) } else { c(0x552B33) };
    theme.button_danger_foreground = c(ACCENT_RED_TEXT);
    theme.button_success = c(ACCENT_GREEN_BG);
    theme.button_success_hover = if light { c(0xD3ECDF) } else { c(0x1D3B2E) };
    theme.button_success_active = if light { c(0xBFE2D0) } else { c(0x234A39) };
    theme.button_success_foreground = c(ACCENT_GREEN_TEXT);

    theme.accent = c(BG_HOVER);
    theme.accent_foreground = c(TEXT_PRIMARY);
}

/// Applies active theme styling to all `gpui-component` inputs, textareas, lists, and popovers globally.
pub fn apply_input_theme(theme: &mut Theme) {
    let light = is_light_theme();
    theme.focus_ring = false;
    theme.radius = px(RADIUS_MD);
    theme.colors.background = c(BG_CANVAS);
    theme.colors.foreground = c(TEXT_PRIMARY);
    theme.colors.secondary = if light { c(BG_CHROME) } else { c(BG_CARD) };
    theme.colors.secondary_foreground = c(TEXT_SECONDARY);
    theme.colors.muted = c(BG_ACTIVE);
    theme.colors.muted_foreground = c(TEXT_MUTED);
    theme.colors.border = c(BORDER_SUBTLE);
    theme.colors.input = c(BORDER_STRONG);
    theme.colors.ring = c(ACCENT_BLUE);
    theme.colors.popover = c(BG_CARD);
    theme.colors.popover_foreground = c(TEXT_PRIMARY);
    theme.colors.list = c(BG_PANEL);
    theme.colors.list_hover = c(BG_HOVER);
    theme.colors.list_active = c(BG_ACTIVE);
    theme.colors.list_active_border = c(BORDER_STRONG);
    theme.colors.link = c(ACCENT_BLUE);
    theme.colors.link_hover = c(ACCENT_BLUE_TEXT);
    theme.colors.scrollbar_thumb = if light { c(0xD4D4D8) } else { c(0x3A3E4A) };
    theme.colors.scrollbar_thumb_hover = if light { c(0xA1A1AA) } else { c(0x525766) };
}

/// Atomically switches the entire app (`theme.rs` tokens + `gpui_component::Theme` +
/// code editor syntax highlight theme) to `mode`, preserving configured UI/mono fonts and sizes.
pub fn apply_theme_mode(mode: UiThemeMode, cx: &mut App) {
    set_active_theme_mode_raw(mode);
    let (prev_font, prev_mono_font, prev_font_size, prev_mono_size) = {
        let cur = Theme::global(cx);
        (
            cur.font_family.clone(),
            cur.mono_font_family.clone(),
            cur.font_size,
            cur.mono_font_size,
        )
    };
    let gpui_mode = match mode {
        UiThemeMode::Dark => ThemeMode::Dark,
        UiThemeMode::Light => ThemeMode::Light,
    };
    Theme::change(gpui_mode, None, cx);
    Theme::update(cx, |theme| {
        if !prev_font.is_empty() {
            theme.font_family = prev_font;
        }
        if !prev_mono_font.is_empty() {
            theme.mono_font_family = prev_mono_font;
        }
        if f32::from(prev_font_size) >= f32::from(UI_FONT_SIZE_MIN) {
            theme.font_size = prev_font_size;
            theme.mono_font_size = prev_mono_size;
        }
        theme.window_radius = px(10.0);
        theme.colors.window_border = c(BORDER_SUBTLE);
        apply_button_colors(theme);
        apply_code_editor_theme(theme);
        apply_input_theme(theme);
    });
}

/// Primary CTA button (`30px` height).
pub fn primary_button(id: impl Into<ElementId>) -> Button {
    Button::new(id)
        .small()
        .primary()
        .h(px(30.))
        .px_3()
        .rounded(px(RADIUS_MD))
        .text_size(text_ui())
}

/// Compact toolbar ghost button (`28px` height, borderless Flat-to-Surface).
pub fn compact_ghost_button(id: impl Into<ElementId>) -> Button {
    Button::new(id)
        .xsmall()
        .ghost()
        .h(px(28.))
        .px_2p5()
        .rounded(px(RADIUS_MD))
        .text_size(text_caption())
        .text_color(c(TEXT_SECONDARY))
}

/// Compact toolbar secondary button (`28px` height).
pub fn compact_button(id: impl Into<ElementId>) -> Button {
    Button::new(id)
        .xsmall()
        .secondary()
        .h(px(28.))
        .px_2p5()
        .rounded(px(RADIUS_MD))
        .border_1()
        .border_color(c(BORDER_SUBTLE))
        .text_size(text_caption())
}

/// Compact toolbar primary button (`28px` height, restrained tint).
pub fn compact_primary_button(id: impl Into<ElementId>) -> Button {
    Button::new(id)
        .xsmall()
        .ghost()
        .h(px(28.))
        .px_2p5()
        .rounded(px(RADIUS_MD))
        .bg(c(ACCENT_BLUE_BG))
        .text_size(text_caption())
        .text_color(c(ACCENT_BLUE_TEXT))
}

/// Compact inline danger button (`28px` height, restrained crimson tint).
pub fn compact_danger_button(id: impl Into<ElementId>) -> Button {
    Button::new(id)
        .xsmall()
        .danger()
        .h(px(28.))
        .px_2p5()
        .rounded(px(RADIUS_MD))
        .text_size(text_caption())
}

/// Labeled ghost action button (`30px` height with horizontal text padding).
pub fn action_button(id: impl Into<ElementId>) -> Button {
    Button::new(id)
        .small()
        .ghost()
        .h(px(30.))
        .px_3()
        .rounded(px(RADIUS_MD))
        .text_size(text_ui())
}

/// Square ghost icon-only button (`28x28`, zero horizontal padding).
pub fn icon_button(id: impl Into<ElementId>) -> Button {
    Button::new(id)
        .small()
        .ghost()
        .w(px(28.))
        .h(px(28.))
        .px_0()
        .rounded(px(RADIUS_MD))
}

/// Unified recessed search input (`34px` height, subtle hairline border, clear button).
pub fn search_input(state: &Entity<InputState>) -> Input {
    Input::new(state)
        .small()
        .h(px(34.))
        .px_3()
        .rounded(px(RADIUS_MD))
        .bg(c(BG_INPUT))
        .border_color(c(BORDER_SUBTLE))
        .text_size(text_ui())
        .cleanable(true)
        .prefix(icon(IconName::Search, 14.0).text_color(c(TEXT_MUTED)))
}

// Concentric Border-Radius Scale (Single Source of Truth — zero ad-hoc 2px sharp corners)
pub const RADIUS_SM: f32 = 6.0;
pub const RADIUS_MD: f32 = 8.0;
pub const RADIUS_LG: f32 = 12.0;
pub const RADIUS_XL: f32 = 20.0;

// Layout Metrics
pub const TITLEBAR_HEIGHT: f32 = 40.0;
pub const SUBBAR_HEIGHT: f32 = 40.0;
pub const STATUSBAR_HEIGHT: f32 = 28.0;
pub const RAIL_WIDTH: f32 = 46.0;
pub const STAGE_MIN_WIDTH: f32 = 360.0;
pub const SIDEBAR_WIDTH: f32 = 284.0;
pub const SIDEBAR_MIN_WIDTH: f32 = 208.0;
pub const SIDEBAR_MAX_WIDTH: f32 = 560.0;
pub const CODE_BOTTOM_PANEL_HEIGHT: f32 = 300.0;
pub const CODE_BOTTOM_PANEL_MIN_HEIGHT: f32 = 140.0;

/// Closed 3-tier right-side auxiliary panel width standard (Single Source of Truth).
///
/// Replaces scattered ad-hoc right-drawer constants across SSH, Code, SQL, Terminal SFTP,
/// Wiki AI, Agent Inspector, and Global Bot Dock with three predictable semantic tiers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RightPaneSize {
    /// Detail / tool / history drawers: SSH Host Details, Code Build / Maven,
    /// Git Log right details, SQL History Drawer.
    Compact,
    /// Side-by-side AI conversation panes: Code Agent Split, Wiki AI Assistant,
    /// Global Bot Dock.
    Conversation,
    /// Wide preview / file / data panes: Agent File Inspector, Terminal SFTP
    /// right dock, SQL right-docked Result Table.
    Preview,
}

impl RightPaneSize {
    pub const fn default_width(self) -> f32 {
        match self {
            Self::Compact => 340.0,
            Self::Conversation => 460.0,
            Self::Preview => 520.0,
        }
    }

    pub const fn min_width(self) -> f32 {
        match self {
            Self::Compact => 280.0,
            Self::Conversation => 360.0,
            Self::Preview => 380.0,
        }
    }

    pub const fn max_width(self) -> f32 {
        match self {
            Self::Compact => 520.0,
            Self::Conversation => 860.0,
            Self::Preview => 960.0,
        }
    }

    /// Clamps a persisted preferred width into this tier's valid `[min, max]` range.
    pub fn clamp_preferred(self, width: f32) -> f32 {
        width.clamp(self.min_width(), self.max_width())
    }

    /// Dynamic max width for a given available stage width, always preserving at least
    /// `STAGE_MIN_WIDTH` for the primary stage and capping ratio against viewport width.
    pub fn max_for_stage(self, stage_width: f32) -> f32 {
        let min_w = self.min_width();
        let stage_cap = stage_width - STAGE_MIN_WIDTH;
        let ratio_cap = match self {
            Self::Compact => stage_width * 0.45,
            Self::Conversation | Self::Preview => stage_width * 0.62,
        };
        stage_cap.min(ratio_cap).clamp(min_w, self.max_width())
    }

    /// Computes `(min, max)` bounds for a given available stage/workspace width.
    pub fn bounds_for_stage(self, stage_width: f32) -> (f32, f32) {
        let max_w = self.max_for_stage(stage_width);
        (self.min_width().min(max_w), max_w)
    }
}

pub const UI_FONT_SIZE_MIN: u8 = 14;
pub const UI_FONT_SIZE_MAX: u8 = 19;
pub const UI_FONT_SIZE_DEFAULT: u8 = 16;

/// Comfortable reading measure (`50rem` = `800px` at 16px root) for editorial prose columns
/// (AI replies, Wiki articles, composer shell), keeping line length optimal on ultrawide displays.
pub const PROSE_MAX_WIDTH_REMS: f32 = 50.0;

/// Converts a design-time pixel font size (authored against 16px root) into `Rems`
/// so all text scales proportionally when `Theme::font_size` / `window.rem_size()` changes.
///
/// Kept private to `theme.rs` so view code must use the 6-tier semantic typography helpers
/// (`text_micro`..`text_title` / `TypographyExt`) rather than ad-hoc fractional sizes.
fn fs(base_px: f32) -> Rems {
    rems(base_px / 16.0)
}

// ---------------------------------------------------------------------------
// Harmonic 6-Tier Semantic Typography Scale (Paired Font Size + Line Height)
// ---------------------------------------------------------------------------
// Desktop standard (WinUI 3 / Apple HIG / MD3): fixed 16px logical root (never
// scaled by screen resolution or window width — HiDPI is handled by OS DPI).
// Shell chrome (`Ui` 14/20) stays crisp and compact while reading prose (`Body`
// 15/24) breathes at 1.6x line height; CJK never drops below the 12px floor.

/// ASCII/numeric micro badges only (`DEV`, `Ctrl K`, unread counts, keycaps) — `11px / 13px`.
pub fn text_micro() -> Rems {
    fs(11.0)
}

pub fn lh_micro() -> Rems {
    fs(13.0)
}

/// CJK legibility floor: rail labels, status bar, metadata, telemetry pills, trace rows — `12px / 17px`.
pub fn text_caption() -> Rems {
    fs(12.0)
}

pub fn lh_caption() -> Rems {
    fs(17.0)
}

/// Primary interactive chrome: sidebar rows, buttons, inputs, pickers, menu rows, tabs — `14px / 20px`.
/// Matches WinUI 3 Fluent 2 `14epx / 20px` and hits Microsoft YaHei UI's 96-DPI hinting grid.
pub fn text_ui() -> Rems {
    fs(14.0)
}

pub fn lh_ui() -> Rems {
    fs(20.0)
}

/// Reading and writing prose: AI Markdown replies, Wiki reader, user bubbles, composer — `15px / 24px` (`1.6x`).
pub fn text_body() -> Rems {
    fs(15.0)
}

pub fn lh_body() -> Rems {
    fs(24.0)
}

/// Section, card, and modal headings — `16px / 22px`.
pub fn text_subtitle() -> Rems {
    fs(16.0)
}

pub fn lh_subtitle() -> Rems {
    fs(22.0)
}

/// Top-level page titles — `20px / 26px`.
pub fn text_title() -> Rems {
    fs(20.0)
}

pub fn lh_title() -> Rems {
    fs(26.0)
}

/// Atomic paired typography helpers (`font-size` + `line-height`) for any GPUI `Styled` element.
pub trait TypographyExt: Styled + Sized {
    /// `11px / 13px` — ASCII/numeric micro badges only.
    fn typo_micro(self) -> Self {
        self.text_size(text_micro()).line_height(lh_micro())
    }

    /// `12px / 17px` — CJK floor for metadata, hints, status bar, and compact labels.
    fn typo_caption(self) -> Self {
        self.text_size(text_caption()).line_height(lh_caption())
    }

    /// `14px / 20px` — Primary UI chrome (sidebar, buttons, tabs, form fields, list items).
    fn typo_ui(self) -> Self {
        self.text_size(text_ui()).line_height(lh_ui())
    }

    /// `15px / 24px` — Editorial reading & writing prose (AI replies, Wiki, composer).
    fn typo_body(self) -> Self {
        self.text_size(text_body()).line_height(lh_body())
    }

    /// `16px / 22px` — Card, section, and modal titles.
    fn typo_subtitle(self) -> Self {
        self.text_size(text_subtitle()).line_height(lh_subtitle())
    }

    /// `20px / 26px` — Top-level page titles.
    fn typo_title(self) -> Self {
        self.text_size(text_title()).line_height(lh_title())
    }
}

impl<T: Styled> TypographyExt for T {}

/// Shared editorial `TextViewStyle` for Markdown surfaces (AI replies, Wiki, Inspector, Code preview).
pub fn markdown_prose_style() -> TextViewStyle {
    let mut style = TextViewStyle::default().paragraph_gap(rems(0.875));
    style.highlight_theme = islands_highlight_theme();
    style
}

pub fn apply_ui_font_size(size: u8, cx: &mut App) {
    let clamped = size.clamp(UI_FONT_SIZE_MIN, UI_FONT_SIZE_MAX);
    let base = f32::from(clamped);
    let mono = (base * 0.88).round();
    Theme::update(cx, |theme| {
        theme.font_size = px(base);
        theme.mono_font_size = px(mono);
    });
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModalSize {
    /// Compact confirmations and single-field inputs.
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

pub fn icon(name: IconName, size_px: f32) -> Icon {
    Icon::new(name).size(px(size_px))
}

pub fn tip(text: &'static str) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    move |window, cx| Tooltip::new(text).build(window, cx)
}

/// Captures the rendered pixel width of its `relative()` parent container during prepaint so
/// attached dropdown popups always match the dropdown box's exact width.
pub fn width_probe(slot: Rc<Cell<f32>>) -> impl IntoElement {
    canvas(
        move |bounds, _, _| {
            slot.set(f32::from(bounds.size.width));
        },
        |_, _, _, _| {},
    )
    .absolute()
    .inset_0()
}

/// Wraps a `Button` with a `PopupMenu` whose width automatically matches the button's exact
/// rendered width (with `fallback_width` used only before the first prepaint).
pub fn matched_dropdown_menu(
    button: Button,
    full_width: bool,
    fallback_width: f32,
    build: impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static,
) -> Div {
    let measured = Rc::new(Cell::new(0.0_f32));
    let probe_slot = Rc::clone(&measured);
    div()
        .relative()
        .when(full_width, |d| d.w_full())
        .child(width_probe(probe_slot))
        .child(button.dropdown_menu(move |menu, window, cx| {
            let w = measured.get();
            let width = px(if w > 1.0 { w } else { fallback_width });
            build(menu, window, cx).min_w(width).max_w(width)
        }))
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

pub fn format_tok_per_sec(tps: f64) -> String {
    if tps >= 100.0 {
        format!("{} tok/s", tps.round() as u64)
    } else {
        format!("{tps:.1} tok/s")
    }
}

pub fn agent_icon(kind: aio_agent::AgentKind, size: f32) -> gpui::Img {
    use gpui::{Image, ImageFormat};
    use std::sync::{Arc, LazyLock};
    // Pre-filtered area-averaged mipmaps prevent Nyquist shimmering/aliasing when GPUI
    // downscales high-res PNGs to 12–24px on 1x DPI monitors without hardware mipmaps.
    static AGY_32: LazyLock<Arc<Image>> = LazyLock::new(|| {
        Arc::new(Image::from_bytes(
            ImageFormat::Png,
            include_bytes!("../assets/agents/antigravity_32.png").to_vec(),
        ))
    });
    static AGY_64: LazyLock<Arc<Image>> = LazyLock::new(|| {
        Arc::new(Image::from_bytes(
            ImageFormat::Png,
            include_bytes!("../assets/agents/antigravity_64.png").to_vec(),
        ))
    });
    static AGY_FULL: LazyLock<Arc<Image>> = LazyLock::new(|| {
        Arc::new(Image::from_bytes(
            ImageFormat::Png,
            include_bytes!("../assets/agents/antigravity.png").to_vec(),
        ))
    });
    static CODEX_32: LazyLock<Arc<Image>> = LazyLock::new(|| {
        Arc::new(Image::from_bytes(
            ImageFormat::Png,
            include_bytes!("../assets/agents/codex_32.png").to_vec(),
        ))
    });
    static CODEX_64: LazyLock<Arc<Image>> = LazyLock::new(|| {
        Arc::new(Image::from_bytes(
            ImageFormat::Png,
            include_bytes!("../assets/agents/codex_64.png").to_vec(),
        ))
    });
    static CODEX_FULL: LazyLock<Arc<Image>> = LazyLock::new(|| {
        Arc::new(Image::from_bytes(
            ImageFormat::Png,
            include_bytes!("../assets/agents/codex.png").to_vec(),
        ))
    });
    let snapped = size.round().max(12.0);
    let image = match (kind, snapped <= 16.0, snapped <= 32.0) {
        (aio_agent::AgentKind::Agy, true, _) => &*AGY_32,
        (aio_agent::AgentKind::Agy, false, true) => &*AGY_64,
        (aio_agent::AgentKind::Agy, false, false) => &*AGY_FULL,
        (aio_agent::AgentKind::Codex, true, _) => &*CODEX_32,
        (aio_agent::AgentKind::Codex, false, true) => &*CODEX_64,
        (aio_agent::AgentKind::Codex, false, false) => &*CODEX_FULL,
    };
    gpui::img(image.clone()).size(px(snapped)).flex_shrink_0()
}

// Terminal palette — intentionally stays deep charcoal in BOTH Dark & Light themes so standard
// ANSI escape colors remain crisp and legible.
pub const TERMINAL_BG: u32 = 0x131417;
pub const TERMINAL_FG: u32 = 0xE5E7EB;
pub const TERMINAL_MUTED: u32 = 0x707888;
pub const TERMINAL_ANSI: [u32; 16] = [
    0x1C1E24, 0xF47882, 0x7FD6A4, 0xE7C776, 0x66ABFF, 0xC599F6, 0x6CCED8, 0xD3DAE4, 0x707888,
    0xFF959B, 0x9DE5B6, 0xF8DFA0, 0x8CC2FF, 0xD9B4FF, 0x91E8EC, 0xF4F6FB,
];
pub const TERMINAL_SELECTION: u32 = 0x264A76;

fn syn_style(token: u32, italic: bool, bold: bool) -> ThemeStyle {
    let mut style: ThemeStyle =
        serde_json::from_str("{}").expect("empty ThemeStyle must deserialize");
    style.color = Some(c(token));
    if italic {
        style.font_style = Some(FontStyle::Italic);
    }
    if bold {
        style.font_weight = Some(FontWeightContent::Bold);
    }
    style
}

/// Builds the active JetBrains Islands `HighlightTheme` (Dark or Light) for GPUI editors & diffs.
pub fn islands_highlight_theme() -> Arc<HighlightTheme> {
    let light = is_light_theme();
    let mut hl = if light {
        (*HighlightTheme::default_light()).clone()
    } else {
        (*HighlightTheme::default_dark()).clone()
    };
    hl.name = if light {
        "Islands Light".to_owned()
    } else {
        "Islands Dark".to_owned()
    };
    hl.style.editor_background = Some(c(EDITOR_BG));
    hl.style.editor_foreground = Some(c(EDITOR_FG));
    hl.style.editor_active_line = Some(c(EDITOR_ACTIVE_LINE));
    hl.style.editor_line_number = Some(c(EDITOR_LINE_NUMBER));
    hl.style.editor_active_line_number = Some(c(EDITOR_ACTIVE_LINE_NUMBER));
    hl.style.editor_invisible = Some(c(EDITOR_INVISIBLE));
    hl.style.editor_gutter_background = Some(c(EDITOR_GUTTER_BG));

    let s = &mut hl.style.syntax;
    s.keyword = Some(syn_style(SYN_KEYWORD, false, false));
    s.boolean = Some(syn_style(SYN_KEYWORD, false, false));
    s.string = Some(syn_style(SYN_STRING, false, false));
    s.string_escape = Some(syn_style(SYN_ESCAPE, false, false));
    s.string_regex = Some(syn_style(SYN_REGEXP, false, false));
    s.string_special = Some(syn_style(SYN_STRING, false, false));
    s.string_special_symbol = Some(syn_style(SYN_NUMBER, false, false));
    s.number = Some(syn_style(SYN_NUMBER, false, false));
    s.type_ = Some(syn_style(SYN_TYPE, false, false));
    s.enum_ = Some(syn_style(SYN_TYPE, false, false));
    s.function = Some(syn_style(SYN_FUNCTION, false, false));
    s.primary = Some(syn_style(SYN_FUNCTION_CALL, false, false));
    s.constructor = Some(syn_style(SYN_BUILTIN, false, false));
    s.attribute = Some(syn_style(SYN_ANNOTATION, false, false));
    s.preproc = Some(syn_style(SYN_ANNOTATION, false, false));
    s.property = Some(syn_style(SYN_PROPERTY, false, false));
    s.constant = Some(syn_style(SYN_CONSTANT, true, false));
    s.variant = Some(syn_style(SYN_CONSTANT, true, false));
    s.label = Some(syn_style(SYN_CONSTANT, false, false));
    s.comment = Some(syn_style(SYN_COMMENT, false, false));
    s.comment_doc = Some(syn_style(SYN_DOC_COMMENT, true, false));
    s.tag = Some(syn_style(SYN_TAG, false, false));
    s.tag_doctype = Some(syn_style(EDITOR_FG, false, false));
    s.variable = Some(syn_style(SYN_VARIABLE, false, false));
    s.variable_special = Some(syn_style(SYN_SELF, false, false));
    s.operator = Some(syn_style(SYN_PUNCT, false, false));
    s.punctuation = Some(syn_style(SYN_PUNCT, false, false));
    s.punctuation_bracket = Some(syn_style(SYN_PUNCT, false, false));
    s.punctuation_delimiter = Some(syn_style(SYN_PUNCT, false, false));
    s.punctuation_special = Some(syn_style(SYN_KEYWORD, false, false));
    s.embedded = Some(syn_style(EDITOR_FG, false, false));
    s.text_literal = Some(syn_style(SYN_STRING, false, false));
    s.text_code_span = Some(syn_style(SYN_STRING, false, false));
    s.title = Some(syn_style(SYN_KEYWORD, false, true));
    s.link_text = Some(syn_style(EDITOR_LINK, false, false));
    s.link_uri = Some(syn_style(SYN_FUNCTION, true, false));

    Arc::new(hl)
}

/// Applies the active editor surface, selection, caret, and syntax highlight theme.
pub fn apply_code_editor_theme(theme: &mut Theme) {
    theme.highlight_theme = islands_highlight_theme();
    theme.colors.foreground = c(EDITOR_FG_STRONG);
    theme.colors.muted_foreground = c(TEXT_MUTED);
    theme.colors.caret = c(EDITOR_CARET);
    theme.colors.selection = c(EDITOR_SELECTION);
    theme.colors.link = c(EDITOR_LINK);
    theme.colors.link_hover = c(EDITOR_LINK_HOVER);
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_base::input::HighlightStyleResolver as _;

    #[test]
    fn islands_dark_theme_populates_editor_and_syntax_tokens() {
        set_active_theme_mode_raw(UiThemeMode::Dark);
        let theme = islands_highlight_theme();
        assert_eq!(theme.style.editor_background, Some(c(EDITOR_BG)));
        assert_eq!(theme.style.editor_active_line, Some(c(EDITOR_ACTIVE_LINE)));
        assert_eq!(theme.style.editor_gutter_background, Some(c(EDITOR_GUTTER_BG)));

        assert_eq!(theme.style("keyword").and_then(|s| s.color), Some(c(SYN_KEYWORD)));
        assert_eq!(theme.style("boolean").and_then(|s| s.color), Some(c(SYN_KEYWORD)));
        assert_eq!(theme.style("attribute").and_then(|s| s.color), Some(c(SYN_ANNOTATION)));
        assert_eq!(theme.style("function").and_then(|s| s.color), Some(c(SYN_FUNCTION)));
        assert_eq!(theme.style("primary").and_then(|s| s.color), Some(c(SYN_FUNCTION_CALL)));
        assert_eq!(theme.style("type").and_then(|s| s.color), Some(c(SYN_TYPE)));
        assert_eq!(theme.style("string").and_then(|s| s.color), Some(c(SYN_STRING)));
        assert_eq!(theme.style("number").and_then(|s| s.color), Some(c(SYN_NUMBER)));
        assert_eq!(theme.style("property").and_then(|s| s.color), Some(c(SYN_PROPERTY)));
        assert_eq!(theme.style("tag").and_then(|s| s.color), Some(c(SYN_TAG)));
    }

    #[test]
    fn dual_theme_tokens_resolve_distinct_dark_and_light_palettes() {
        set_active_theme_mode_raw(UiThemeMode::Dark);
        let dark_canvas = resolve_hex(BG_CANVAS);
        let dark_cta = resolve_hex(CTA_BG);
        set_active_theme_mode_raw(UiThemeMode::Light);
        let light_canvas = resolve_hex(BG_CANVAS);
        let light_cta = resolve_hex(CTA_BG);
        set_active_theme_mode_raw(UiThemeMode::Dark);

        assert_eq!(dark_canvas, 0x16171B);
        assert_eq!(light_canvas, 0xFFFFFF);
        assert_ne!(dark_cta, light_cta);
        assert_eq!(light_cta, 0x0D0D0D);
    }

    #[test]
    fn semantic_typography_scale_maintains_cjk_floor_and_paired_line_heights() {
        assert_eq!(fs(16.0), rems(1.0));
        assert_eq!(fs(12.0), rems(0.75));
        assert_eq!(text_micro(), fs(11.0));
        assert_eq!(lh_micro(), fs(13.0));
        assert_eq!(text_caption(), fs(12.0));
        assert_eq!(lh_caption(), fs(17.0));
        assert_eq!(text_ui(), fs(14.0));
        assert_eq!(lh_ui(), fs(20.0));
        assert_eq!(text_body(), fs(15.0));
        assert_eq!(lh_body(), fs(24.0));
        assert_eq!(text_subtitle(), fs(16.0));
        assert_eq!(lh_subtitle(), fs(22.0));
        assert_eq!(text_title(), fs(20.0));
        assert_eq!(lh_title(), fs(26.0));
    }
}
