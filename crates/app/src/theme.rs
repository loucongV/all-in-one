use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

use aio_workbench::{SessionStatus, UiThemeMode};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyView, App, Background, BoxShadow, Context, Div, ElementId, HighlightStyle, Hsla,
    IntoElement, ParentElement, Rems, StyleRefinement, Styled, Window, canvas, div, hsla,
    linear_color_stop, linear_gradient, point, px, rems, rgba,
};
use gpui_component::highlighter::{FontStyle, FontWeightContent, HighlightTheme, ThemeStyle};
use gpui_component::menu::{DropdownMenu as _, PopupMenu};
use gpui_component::text::{TextView, TextViewStyle};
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
// collides with 24-bit RGB hex literals (`0x00RRGGBB`). Palette entries store
// full 32-bit `0xRRGGBBAA` values so translucent obsidian/mist borders,
// surfaces, controls, and vibrancy shells resolve in O(1) against the active
// theme (`Vibrancy Obsidian` Dark or `Light Mist` Light).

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
pub const TREE_BG: u32 = tok(116);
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

// Vibrancy Shell, Float, Code Header, Prose & Chat Surfaces
pub const BG_SHELL: u32 = tok(105);
pub const BG_FLOAT: u32 = tok(106);
pub const BORDER_FLOAT: u32 = tok(107);
pub const BG_SCRIM: u32 = tok(108);
pub const BG_CODE_HEADER: u32 = tok(109);
pub const BG_INLINE_CODE: u32 = tok(110);
pub const BORDER_QUOTE: u32 = tok(111);
pub const BG_CHAT_USER: u32 = tok(112);
pub const BG_CONTROL_HOVER: u32 = tok(113);
pub const SCROLLBAR_THUMB: u32 = tok(114);
pub const SCROLLBAR_THUMB_HOVER: u32 = tok(115);
pub const TEXT_PROSE: u32 = tok(117);
pub const BG_SIDEBAR: u32 = tok(118);

const TOKEN_COUNT: usize = 119;

/// Vibrancy Obsidian — 4-tier luminance hierarchy:
/// deep obsidian outer shell (`BG_SHELL`) -> recessed left navigation island (`BG_SIDEBAR`)
/// -> lifted main workspace island (`BG_CANVAS`) -> crisp elevated cards (`BG_CARD`).
const DARK_PALETTE: [u32; TOKEN_COUNT] = [
    // 0..7 Surfaces (0xRRGGBBAA)
    0x141418FF, // BG_CANVAS (--ui-surface-bg: elevated obsidian main workspace island)
    0x0E0E11FF, // BG_CHROME (opaque inner obsidian chrome fallback)
    0x18181EFF, // BG_PANEL (grouped cards & secondary surfaces inside island)
    0x1F1F26FF, // BG_CARD (--ui-surface-elevated: composer, active cards)
    0xFFFFFF0D, // BG_INPUT (--ui-control-bg: rgba(255,255,255,0.05))
    0xFFFFFF10, // BG_HOVER (--ui-surface-hover: rgba(255,255,255,0.06))
    0xFFFFFF1A, // BG_ACTIVE (--ui-accent-soft: rgba(255,255,255,0.10))
    // 7..10 Monochrome Obsidian Silver CTA
    0xECECEFFF, // CTA_BG (--ui-accent)
    0xFFFFFFFF, // CTA_HOVER (--ui-accent-hover)
    0x09090BFF, // CTA_FG (--ui-accent-ink)
    // 10..12 Hairline Translucent Borders
    0xFFFFFF14, // BORDER_SUBTLE (--ui-surface-border: rgba(255,255,255,0.08))
    0xFFFFFF29, // BORDER_STRONG (rgba(255,255,255,0.16))
    // 12..16 Neutral Silver Typography
    0xF4F4F6FF, // TEXT_PRIMARY
    0xA6A6B2FF, // TEXT_SECONDARY
    0x7A7A86FF, // TEXT_MUTED (crisp enough for counts, timestamps, and paths)
    0xF8FAFCFF, // TEXT_ON_PRIMARY (white ink on colored semantic badges)
    // 16..34 Restrained Translucent Accents
    0x60A5FAFF, // ACCENT_BLUE
    0x60A5FA24, // ACCENT_BLUE_BG
    0x60A5FA4D, // ACCENT_BLUE_BORDER
    0x93C5FDFF, // ACCENT_BLUE_TEXT
    0x34D399FF, // ACCENT_GREEN (--ui-success)
    0x34D39924, // ACCENT_GREEN_BG (--ui-success-soft: 14%)
    0x34D3994D, // ACCENT_GREEN_BORDER
    0x6EE7B7FF, // ACCENT_GREEN_TEXT
    0xFBBF24FF, // ACCENT_AMBER (--ui-warning)
    0xFBBF2424, // ACCENT_AMBER_BG (--ui-warning-soft: 14%)
    0xFBBF244D, // ACCENT_AMBER_BORDER
    0xF87171FF, // ACCENT_RED (--ui-danger)
    0xF8717126, // ACCENT_RED_BG (--ui-danger-soft: 15%)
    0xF871714D, // ACCENT_RED_BORDER
    0xFCA5A5FF, // ACCENT_RED_TEXT
    0xA78BFAFF, // ACCENT_PURPLE
    0xA78BFA24, // ACCENT_PURPLE_BG
    0xA78BFA4D, // ACCENT_PURPLE_BORDER
    // 34..46 Editor Surfaces (--ui-code-*)
    0x0F1014FF, // EDITOR_BG (--ui-code-bg)
    0x0F1014FF, // EDITOR_GUTTER_BG
    0xFFFFFF0C, // EDITOR_ACTIVE_LINE (--ui-code-active-line: 4.5%)
    0xE4E6ECFF, // EDITOR_FG (--ui-code-text)
    0xF2F2F4FF, // EDITOR_FG_STRONG
    0xECECEFFF, // EDITOR_CARET
    0xA0A6B470, // EDITOR_LINE_NUMBER (--ui-code-gutter: 44%)
    0xD4D6DEFF, // EDITOR_ACTIVE_LINE_NUMBER
    0xFFFFFF1A, // EDITOR_INVISIBLE
    0x60A5FA38, // EDITOR_SELECTION
    0x7BB4FCFF, // EDITOR_LINK
    0xA5CCFEFF, // EDITOR_LINK_HOVER
    // 46..64 Syntax (Islands Dark refined for Obsidian #0F1014)
    0xCF8E6DFF, // SYN_KEYWORD
    0x6AAB73FF, // SYN_STRING
    0xCF8E6DFF, // SYN_ESCAPE
    0x42C3D4FF, // SYN_REGEXP
    0x2AACB8FF, // SYN_NUMBER
    0xD4D7E0FF, // SYN_TYPE
    0x66B0F8FF, // SYN_FUNCTION
    0xD4D7E0FF, // SYN_FUNCTION_CALL
    0xC4BE6AFF, // SYN_ANNOTATION
    0xCF86C4FF, // SYN_PROPERTY
    0xCF86C4FF, // SYN_CONSTANT
    0x9898D6FF, // SYN_BUILTIN
    0xA6659EFF, // SYN_SELF
    0x787C86FF, // SYN_COMMENT
    0x648A72FF, // SYN_DOC_COMMENT
    0xDEC080FF, // SYN_TAG
    0xE4E6ECFF, // SYN_VARIABLE
    0xB6BAC4FF, // SYN_PUNCT
    // 64..90 Project Tree
    0xFFFFFF18, // TREE_ROW_SELECTED_BG
    0xFBBF2410, // TREE_ROW_EXCLUDED_BG
    0xFBBF2418, // TREE_ROW_EXCLUDED_HOVER_BG
    0xC49A6CFF, // TREE_TEXT_EXCLUDED
    0xB88A52FF, // TREE_TEXT_DOTFILE
    0xF2F2F4FF, // TREE_TEXT_MODULE
    0xD4D6DEFF, // TREE_TEXT_NORMAL
    0x8C8E98FF, // TREE_DIR_NORMAL
    0xA8AAB4FF, // TREE_DIR_MODULE
    0x60A5FAFF, // TREE_DIR_MODULE_BADGE
    0x60A5FAFF, // TREE_DIR_SOURCE_ROOT
    0x34D399FF, // TREE_DIR_TEST_ROOT
    0x8C8E98FF, // TREE_DIR_RESOURCES_ROOT
    0xFBBF24FF, // TREE_DIR_RESOURCES_BADGE
    0xC78D46FF, // TREE_DIR_EXCLUDED
    0x60A5FAFF, // TREE_FILE_MAVEN
    0x34D399FF, // TREE_FILE_SPRING_CONFIG
    0x60A5FAFF, // TREE_FILE_JVM
    0xE09145FF, // TREE_FILE_MARKUP
    0x4DB8D9FF, // TREE_FILE_GO
    0xDE7E4FFF, // TREE_FILE_RUST
    0x60A5FAFF, // TREE_FILE_JS_TS
    0x66B0F8FF, // TREE_FILE_PYTHON
    0xCF86C4FF, // TREE_FILE_DATA
    0x60A5FAFF, // TREE_FILE_IMAGE
    0x9D9DA6FF, // TREE_FILE_TEXT
    // 90..105 Diff Dark (--ui-diff-*)
    0x60A5FA1A, // DIFF_MOD_LINE_BG
    0x60A5FA36, // DIFF_MOD_INLINE_BG
    0x60A5FA22, // DIFF_MOD_GUTTER_BG
    0x60A5FAFF, // DIFF_MOD_ACCENT
    0x34D3991C, // DIFF_ADD_LINE_BG (--ui-diff-add-bg: 11%)
    0x34D39938, // DIFF_ADD_INLINE_BG
    0x34D39924, // DIFF_ADD_GUTTER_BG
    0x34D399FF, // DIFF_ADD_ACCENT (--ui-diff-add-rail)
    0xF871711C, // DIFF_DEL_LINE_BG (--ui-diff-del-bg: 11%)
    0xF8717138, // DIFF_DEL_INLINE_BG
    0xF8717124, // DIFF_DEL_GUTTER_BG
    0xF87171FF, // DIFF_DEL_ACCENT (--ui-diff-del-rail)
    0x131316FF, // DIFF_EMPTY_SLOT_BG
    0x15161CFF, // DIFF_SPINE_BG
    0x1A1A1EFF, // DIFF_FOLD_ROW_BG
    // 105..119 Vibrancy Shell, Float, Code Header, Prose, Scrollbar & Sidebar Island
    0x09090CE8, // BG_SHELL (deepest obsidian outer trough & gutter over MicaAlt / Blurred)
    0x17171CF7, // BG_FLOAT (high-legibility floating surface rgba(23,23,28,0.97))
    0xFFFFFF24, // BORDER_FLOAT (--ui-float-border: rgba(255,255,255,0.14))
    0x0404087A, // BG_SCRIM (--ui-scrim-bg: rgba(4,4,8,0.48))
    0x15161CFF, // BG_CODE_HEADER (--ui-code-header-bg)
    0xFFFFFF10, // BG_INLINE_CODE (whisper-soft single-layer inline code tint: 6.3%)
    0xFFFFFF57, // BORDER_QUOTE (--ui-quote-border: 34%)
    0xFFFFFF14, // BG_CHAT_USER (--ui-chat-user-bg: 8%)
    0xFFFFFF18, // BG_CONTROL_HOVER (--ui-control-hover: 9.5%)
    0xFFFFFF29, // SCROLLBAR_THUMB (--ui-scrollbar-thumb: 16%)
    0xFFFFFF4D, // SCROLLBAR_THUMB_HOVER (--ui-scrollbar-thumb-hover: 30%)
    0x00000000, // TREE_BG (transparent — inherits recessed BG_SIDEBAR island)
    0xCFCFD8FF, // TEXT_PROSE (calm editorial body silver, contrasting bright TEXT_PRIMARY headings)
    0x0E0E12FF, // BG_SIDEBAR (recessed left navigation island, visibly darker than BG_CANVAS)
];

/// Neutral Alabaster — eye-comfort 4-tier neutral luminance hierarchy:
/// calm neutral stone trough (`BG_SHELL`) -> soft alabaster sidebar (`BG_SIDEBAR`)
/// -> glare-free gypsum main workspace island (`BG_CANVAS`) -> gently lifted cards (`BG_CARD`).
const LIGHT_PALETTE: [u32; TOKEN_COUNT] = [
    // 0..7 Surfaces (0xRRGGBBAA)
    0xF5F6F8FF, // BG_CANVAS (glare-free neutral alabaster workspace island)
    0xE5E7EBFF, // BG_CHROME (opaque neutral stone inner chrome fallback)
    0xEFEFF3FF, // BG_PANEL (calm grouped cards inside island)
    0xFAFAFCFF, // BG_CARD (gently lifted surface without harsh pure-white glare)
    0xE6E8ED99, // BG_INPUT (recessed neutral control fill: rgba(230,232,237,0.60))
    0x1F23290D, // BG_HOVER (neutral charcoal hover: rgba(31,35,41,0.05))
    0x2D68D61C, // BG_ACTIVE (restrained cobalt active wash: rgba(45,104,214,0.11))
    // 7..10 Restrained Cobalt CTA
    0x2D68D6FF, // CTA_BG (--ui-accent)
    0x2356B8FF, // CTA_HOVER (--ui-accent-hover)
    0xFFFFFFFF, // CTA_FG (--ui-accent-ink)
    // 10..12 Neutral Graphite Hairline Borders
    0x1F23291A, // BORDER_SUBTLE (rgba(31,35,41,0.10))
    0x1F232930, // BORDER_STRONG (rgba(31,35,41,0.19))
    // 12..16 Balanced Charcoal Typography (matte ink contrast for long reading sessions)
    0x272C35FF, // TEXT_PRIMARY (~12.5:1 soft charcoal headings & controls)
    0x4B5360FF, // TEXT_SECONDARY (~6.8:1 clear metadata & labels)
    0x5E6775FF, // TEXT_MUTED (>=4.5:1 legible on canvas, sidebar, and recessed inputs)
    0xFFFFFFFF, // TEXT_ON_PRIMARY
    // 16..34 Restrained Translucent Accents
    0x2D68D6FF, // ACCENT_BLUE (--ui-accent)
    0x2D68D61C, // ACCENT_BLUE_BG (11%)
    0x2D68D64D, // ACCENT_BLUE_BORDER (30%)
    0x2356B8FF, // ACCENT_BLUE_TEXT
    0x15855EFF, // ACCENT_GREEN (--ui-success)
    0x15855E1C, // ACCENT_GREEN_BG (11%)
    0x15855E47, // ACCENT_GREEN_BORDER
    0x116B4AFF, // ACCENT_GREEN_TEXT
    0x9A5B08FF, // ACCENT_AMBER (--ui-warning: grounded deep amber ink on light alabaster)
    0xB8730E1C, // ACCENT_AMBER_BG (11%)
    0xB8730E47, // ACCENT_AMBER_BORDER
    0xCC3B48FF, // ACCENT_RED (--ui-danger)
    0xCC3B481A, // ACCENT_RED_BG (10%)
    0xCC3B4847, // ACCENT_RED_BORDER
    0xAE2B37FF, // ACCENT_RED_TEXT
    0x6446E6FF, // ACCENT_PURPLE
    0x6446E61A, // ACCENT_PURPLE_BG
    0x6446E647, // ACCENT_PURPLE_BORDER
    // 34..46 Editor Surfaces (matched to glare-free BG_CANVAS; gutter matches EDITOR_BG so rounded island corners stay clean)
    0xF5F6F8FF, // EDITOR_BG (--ui-code-bg)
    0xF5F6F8FF, // EDITOR_GUTTER_BG
    0x2D68D60D, // EDITOR_ACTIVE_LINE (5%)
    0x2B313BFF, // EDITOR_FG (--ui-code-text)
    0x22272FFF, // EDITOR_FG_STRONG
    0x272C35FF, // EDITOR_CARET
    0x5E677594, // EDITOR_LINE_NUMBER (58%)
    0x2B313BFF, // EDITOR_ACTIVE_LINE_NUMBER
    0x1F232920, // EDITOR_INVISIBLE
    0x2D68D629, // EDITOR_SELECTION
    0x2D68D6FF, // EDITOR_LINK
    0x2356B8FF, // EDITOR_LINK_HOVER
    // 46..64 Syntax (Eye-comfort JetBrains Light tuned for #F5F6F8)
    0x1747A6FF, // SYN_KEYWORD
    0x157347FF, // SYN_STRING
    0x1A499EFF, // SYN_ESCAPE
    0x2952CCFF, // SYN_REGEXP
    0x1D56C8FF, // SYN_NUMBER
    0x262C36FF, // SYN_TYPE
    0x0E6378FF, // SYN_FUNCTION
    0x262C36FF, // SYN_FUNCTION_CALL
    0x8A6D14FF, // SYN_ANNOTATION
    0x80248CFF, // SYN_PROPERTY
    0x80248CFF, // SYN_CONSTANT
    0x5A3F96FF, // SYN_BUILTIN
    0x783578FF, // SYN_SELF
    0x6B7482FF, // SYN_COMMENT
    0x4F7058FF, // SYN_DOC_COMMENT
    0x1747A6FF, // SYN_TAG
    0x262C36FF, // SYN_VARIABLE
    0x4E5663FF, // SYN_PUNCT
    // 64..90 Project Tree
    0x2D68D61C, // TREE_ROW_SELECTED_BG
    0xB8730E12, // TREE_ROW_EXCLUDED_BG
    0xB8730E1C, // TREE_ROW_EXCLUDED_HOVER_BG
    0x85602BFF, // TREE_TEXT_EXCLUDED
    0x5E6775FF, // TREE_TEXT_DOTFILE
    0x272C35FF, // TREE_TEXT_MODULE
    0x333944FF, // TREE_TEXT_NORMAL
    0x68717EFF, // TREE_DIR_NORMAL
    0x4E5663FF, // TREE_DIR_MODULE
    0x2D68D6FF, // TREE_DIR_MODULE_BADGE
    0x2D68D6FF, // TREE_DIR_SOURCE_ROOT
    0x15855EFF, // TREE_DIR_TEST_ROOT
    0x68717EFF, // TREE_DIR_RESOURCES_ROOT
    0xB8730EFF, // TREE_DIR_RESOURCES_BADGE
    0x946628FF, // TREE_DIR_EXCLUDED
    0x2D68D6FF, // TREE_FILE_MAVEN
    0x15855EFF, // TREE_FILE_SPRING_CONFIG
    0x2D68D6FF, // TREE_FILE_JVM
    0xB85A08FF, // TREE_FILE_MARKUP
    0x0E7AB5FF, // TREE_FILE_GO
    0xB84214FF, // TREE_FILE_RUST
    0x2D68D6FF, // TREE_FILE_JS_TS
    0x24639EFF, // TREE_FILE_PYTHON
    0x703FD9FF, // TREE_FILE_DATA
    0x2D68D6FF, // TREE_FILE_IMAGE
    0x4E5663FF, // TREE_FILE_TEXT
    // 90..105 Diff Light (--ui-diff-*)
    0x2D68D614, // DIFF_MOD_LINE_BG
    0x2D68D62A, // DIFF_MOD_INLINE_BG
    0x2D68D61A, // DIFF_MOD_GUTTER_BG
    0x2D68D6FF, // DIFF_MOD_ACCENT
    0x15855E15, // DIFF_ADD_LINE_BG
    0x15855E2C, // DIFF_ADD_INLINE_BG
    0x15855E1E, // DIFF_ADD_GUTTER_BG
    0x15855EFF, // DIFF_ADD_ACCENT
    0xCC3B4812, // DIFF_DEL_LINE_BG
    0xCC3B4829, // DIFF_DEL_INLINE_BG
    0xCC3B481A, // DIFF_DEL_GUTTER_BG
    0xCC3B48FF, // DIFF_DEL_ACCENT
    0xEFF1F4FF, // DIFF_EMPTY_SLOT_BG
    0xE8EAEEFF, // DIFF_SPINE_BG
    0xE4E7ECFF, // DIFF_FOLD_ROW_BG
    // 105..119 Vibrancy Shell, Float, Code Header, Prose, Scrollbar & Sidebar Island
    0xE2E4E8E8, // BG_SHELL (calm neutral stone outer trough over MicaAlt / Blurred)
    0xFAFAFCF7, // BG_FLOAT (soft frosted popover rgba(250,250,252,0.97))
    0x1F232924, // BORDER_FLOAT (neutral hairline border)
    0x14171D33, // BG_SCRIM (neutral scrim rgba(20,23,29,0.20))
    0xECEEF2FF, // BG_CODE_HEADER
    0x1F232910, // BG_INLINE_CODE (6.3% neutral graphite tint)
    0x2D68D6FF, // BORDER_QUOTE
    0xE8EAEFCC, // BG_CHAT_USER (calm neutral user bubble)
    0xDDE0E6C8, // BG_CONTROL_HOVER
    0x1F232929, // SCROLLBAR_THUMB
    0x1F23294D, // SCROLLBAR_THUMB_HOVER
    0x00000000, // TREE_BG (transparent — inherits recessed BG_SIDEBAR island)
    0x3B414CFF, // TEXT_PROSE (~9.0:1 matte editorial graphite for calm long-form reading)
    0xECEDF0FF, // BG_SIDEBAR (recessed neutral alabaster left navigation island)
];

#[inline]
pub fn resolve_rgba(token_or_hex: u32) -> u32 {
    if (token_or_hex & TOKEN_TAG_MASK) == TOKEN_TAG {
        let idx = (token_or_hex & 0x00FF_FFFF) as usize;
        let table = if is_light_theme() {
            &LIGHT_PALETTE
        } else {
            &DARK_PALETTE
        };
        table.get(idx).copied().unwrap_or(0xFF00FFFF)
    } else {
        (token_or_hex << 8) | 0xFF
    }
}

#[cfg(test)]
#[inline]
pub fn resolve_hex(token_or_hex: u32) -> u32 {
    (resolve_rgba(token_or_hex) >> 8) & 0x00FF_FFFF
}

pub fn c(token_or_hex: u32) -> Hsla {
    rgba(resolve_rgba(token_or_hex)).into()
}

/// Translucent smoked-glass / ice-mist outer shell gradient layered over Windows 11
/// `MicaAltBackdrop` or macOS `Blurred`. Kept strictly darker (in Dark) or cooler/deeper
/// (in Light) than both `BG_SIDEBAR` and `BG_CANVAS` so the twin rounded islands lift cleanly
/// out of the outer trough.
pub fn shell_background() -> Background {
    let base = c(BG_SHELL);
    if is_light_theme() {
        linear_gradient(
            150.0,
            linear_color_stop(rgba(0xE7E9EDE6), 0.0),
            linear_color_stop(base, 1.0),
        )
    } else {
        linear_gradient(
            145.0,
            linear_color_stop(rgba(0x0C0C10E6), 0.0),
            linear_color_stop(base, 1.0),
        )
    }
}

pub fn apply_button_colors(theme: &mut Theme) {
    theme.shadow = false;
    let light = is_light_theme();
    theme.button = c(BG_INPUT);
    theme.button_hover = c(BG_CONTROL_HOVER);
    theme.button_active = c(BG_ACTIVE);
    theme.button_foreground = c(TEXT_PRIMARY);

    // Primary CTA: Obsidian silver-white (`#ECECEF` / `#09090B`) in Dark,
    // Neutral Alabaster cobalt (`#2D68D6` / `#FFFFFF`) in Light.
    let primary_active = if light { c(0x1D4A9E) } else { c(0xD8D8DF) };
    theme.primary = c(CTA_BG);
    theme.primary_hover = c(CTA_HOVER);
    theme.primary_active = primary_active;
    theme.primary_foreground = c(CTA_FG);
    theme.button_primary = c(CTA_BG);
    theme.button_primary_hover = c(CTA_HOVER);
    theme.button_primary_active = primary_active;
    theme.button_primary_foreground = c(CTA_FG);

    theme.secondary = c(BG_INPUT);
    theme.secondary_hover = c(BG_CONTROL_HOVER);
    theme.secondary_active = c(BG_ACTIVE);
    theme.secondary_foreground = c(TEXT_SECONDARY);
    theme.button_secondary = c(BG_INPUT);
    theme.button_secondary_hover = c(BG_CONTROL_HOVER);
    theme.button_secondary_active = c(BG_ACTIVE);
    theme.button_secondary_foreground = c(TEXT_PRIMARY);

    theme.danger = c(ACCENT_RED);
    theme.button_danger = c(ACCENT_RED_BG);
    theme.button_danger_hover = c(ACCENT_RED).opacity(if light { 0.18 } else { 0.22 });
    theme.button_danger_active = c(ACCENT_RED).opacity(if light { 0.26 } else { 0.30 });
    theme.button_danger_foreground = c(ACCENT_RED_TEXT);
    theme.button_success = c(ACCENT_GREEN_BG);
    theme.button_success_hover = c(ACCENT_GREEN).opacity(if light { 0.18 } else { 0.21 });
    theme.button_success_active = c(ACCENT_GREEN).opacity(if light { 0.25 } else { 0.29 });
    theme.button_success_foreground = c(ACCENT_GREEN_TEXT);

    theme.accent = c(BG_HOVER);
    theme.accent_foreground = c(TEXT_PRIMARY);
}

/// Applies active theme styling to all `gpui-component` inputs, textareas, lists, and popovers globally.
pub fn apply_input_theme(theme: &mut Theme) {
    theme.focus_ring = false;
    theme.radius = px(RADIUS_MD);
    theme.colors.background = c(BG_CANVAS);
    theme.colors.foreground = c(TEXT_PRIMARY);
    theme.colors.secondary = c(BG_INPUT);
    theme.colors.secondary_foreground = c(TEXT_SECONDARY);
    theme.colors.muted = c(BG_ACTIVE);
    theme.colors.muted_foreground = c(TEXT_MUTED);
    theme.colors.border = c(BORDER_SUBTLE);
    theme.colors.input = c(BORDER_SUBTLE);
    theme.colors.ring = if is_light_theme() {
        c(ACCENT_BLUE).opacity(0.42)
    } else {
        rgba(0xFFFFFF38).into()
    };
    theme.colors.popover = c(BG_FLOAT);
    theme.colors.popover_foreground = c(TEXT_PRIMARY);
    theme.tokens.popover = c(BG_FLOAT).into();
    theme.colors.list = c(BG_PANEL);
    theme.colors.list_hover = c(BG_HOVER);
    theme.colors.list_active = c(BG_ACTIVE);
    theme.colors.list_active_border = c(BORDER_STRONG);
    // DataTable surface & hairline tokens aligned with Vibrancy Obsidian / Light Mist.
    // Keep `table` transparent so `DataTable` never paints unrounded 90° corners over
    // its parent `island_frame(BG_CANVAS)` rounded border.
    theme.colors.table = gpui::transparent_black();
    theme.colors.table_head = c(BG_PANEL);
    theme.colors.table_head_foreground = c(TEXT_SECONDARY);
    theme.colors.table_even = if is_light_theme() {
        rgba(0x0F172A06).into()
    } else {
        rgba(0xFFFFFF05).into()
    };
    theme.colors.table_hover = c(BG_HOVER);
    theme.colors.table_active = c(BG_ACTIVE);
    theme.colors.table_active_border = c(ACCENT_BLUE);
    theme.colors.table_row_border = c(BORDER_SUBTLE);
    // Restrained obsidian monochrome links in Dark (`#CBD5E1` -> `#FFFFFF`), crisp cobalt in Light Mist.
    if is_light_theme() {
        theme.colors.link = c(ACCENT_BLUE);
        theme.colors.link_hover = c(ACCENT_BLUE_TEXT);
    } else {
        theme.colors.link = rgba(0xC8D2E3FF).into();
        theme.colors.link_hover = rgba(0xFFFFFFFF).into();
    }
    theme.colors.scrollbar_thumb = c(SCROLLBAR_THUMB);
    theme.colors.scrollbar_thumb_hover = c(SCROLLBAR_THUMB_HOVER);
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
        theme.window_radius = px(16.0);
        theme.colors.window_border = c(BORDER_SUBTLE);
        apply_button_colors(theme);
        apply_code_editor_theme(theme);
        apply_input_theme(theme);
    });
}

fn primary_cta_shadow() -> Vec<BoxShadow> {
    vec![
        BoxShadow {
            color: hsla(0.0, 0.0, 1.0, 0.24),
            offset: point(px(0.0), px(1.0)),
            blur_radius: px(0.0),
            spread_radius: px(0.0),
            inset: true,
        },
        BoxShadow {
            color: hsla(0.0, 0.0, 0.0, if is_light_theme() { 0.14 } else { 0.24 }),
            offset: point(px(0.0), px(2.0)),
            blur_radius: px(6.0),
            spread_radius: px(0.0),
            inset: false,
        },
    ]
}

/// Primary CTA button (`30px` height, specular top highlight + subtle lift).
pub fn primary_button(id: impl Into<ElementId>) -> Button {
    Button::new(id)
        .small()
        .primary()
        .h(px(30.))
        .px_3()
        .rounded(px(RADIUS_MD))
        .shadow(primary_cta_shadow())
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

/// Compact toolbar secondary button (`28px` height, translucent control fill + top rim).
pub fn compact_button(id: impl Into<ElementId>) -> Button {
    Button::new(id)
        .xsmall()
        .secondary()
        .h(px(28.))
        .px_2p5()
        .rounded(px(RADIUS_MD))
        .border_1()
        .border_color(c(BORDER_SUBTLE))
        .shadow(vec![BoxShadow {
            color: hsla(0.0, 0.0, 1.0, if is_light_theme() { 0.85 } else { 0.07 }),
            offset: point(px(0.0), px(1.0)),
            blur_radius: px(0.0),
            spread_radius: px(0.0),
            inset: true,
        }])
        .text_size(text_caption())
}

/// Compact toolbar primary CTA button (`28px` height, Obsidian silver-white in Dark /
/// Neutral Alabaster cobalt in Light, matching [`primary_button`] with top specular highlight).
pub fn compact_primary_button(id: impl Into<ElementId>) -> Button {
    Button::new(id)
        .xsmall()
        .primary()
        .h(px(28.))
        .px_3()
        .rounded(px(RADIUS_MD))
        .shadow(primary_cta_shadow())
        .text_size(text_caption())
        .font_weight(gpui::FontWeight::MEDIUM)
}

/// Compact inline danger button (`28px` height, restrained crimson tint + hairline border).
pub fn compact_danger_button(id: impl Into<ElementId>) -> Button {
    Button::new(id)
        .xsmall()
        .danger()
        .h(px(28.))
        .px_2p5()
        .rounded(px(RADIUS_MD))
        .border_1()
        .border_color(c(ACCENT_RED_BORDER))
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

// Concentric Border-Radius Scale (Single Source of Truth — zero ad-hoc 2px sharp corners)
pub const RADIUS_SM: f32 = 6.0;
pub const RADIUS_MD: f32 = 8.0;
pub const RADIUS_LG: f32 = 14.0;

// Layout Metrics
pub const TITLEBAR_HEIGHT: f32 = 46.0;
pub const SUBBAR_HEIGHT: f32 = 40.0;
pub const STATUSBAR_HEIGHT: f32 = 28.0;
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
            Self::Conversation => 420.0,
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

/// Desktop explorer & navigation item scale: sidebar session rows, file lists — `13px / 18px`.
pub fn text_nav() -> Rems {
    fs(13.0)
}

pub fn lh_nav() -> Rems {
    fs(18.0)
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

    /// `13px / 18px` — Dense navigation trees, file lists, and secondary workspace tabs.
    #[allow(dead_code)]
    fn typo_nav(self) -> Self {
        self.text_size(text_nav()).line_height(lh_nav())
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

/// Shared editorial `TextViewStyle` for Markdown surfaces (AI replies, Wiki, Inspector, Code preview),
/// calibrated to Vibrancy Obsidian / Light Mist `.ui-prose` code blocks, headings, and tables.
pub fn markdown_prose_style() -> TextViewStyle {
    let light = is_light_theme();
    let code_block = StyleRefinement::default()
        .bg(c(if light { BG_PANEL } else { EDITOR_BG }))
        .border_1()
        .border_color(c(BORDER_SUBTLE))
        .rounded(px(RADIUS_MD));
    let table = StyleRefinement::default()
        .border_color(c(BORDER_SUBTLE))
        .rounded(px(RADIUS_MD));
    let table_head = StyleRefinement::default()
        .bg(c(BG_INPUT))
        .text_color(c(TEXT_MUTED));
    let table_cell = StyleRefinement::default().border_color(c(BORDER_SUBTLE));

    let mut style = TextViewStyle::default()
        .paragraph_gap(rems(0.875))
        .heading_font_size(|level, base| {
            let scale = match level {
                1 => 1.35,
                2 => 1.125,
                3 => 0.95,
                _ => 0.90,
            };
            base * scale
        })
        .code_block(code_block)
        .inline_code(HighlightStyle {
            background_color: Some(c(BG_INLINE_CODE)),
            color: Some(c(TEXT_PRIMARY)),
            ..Default::default()
        })
        .table(table)
        .table_head(table_head)
        .table_cell(table_cell);
    style.highlight_theme = islands_highlight_theme();
    style
}

/// Applies the full Vibrancy Obsidian / Light Mist `.ui-prose` styling (headings, code blocks,
/// clean single-layer inline code highlight, blockquote left rail, and tables) to any `TextView`.
pub fn apply_prose_text_view(tv: TextView) -> TextView {
    let blockquote = StyleRefinement::default()
        .bg(c(BG_INPUT))
        .border_l(px(2.5))
        .border_color(c(BORDER_QUOTE))
        .rounded_tr(px(RADIUS_SM))
        .rounded_br(px(RADIUS_SM))
        .px_3()
        .py_2()
        .text_color(c(TEXT_SECONDARY));
    tv.style(markdown_prose_style())
        .blockquote_style(blockquote)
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
    static CLAUDE_32: LazyLock<Arc<Image>> = LazyLock::new(|| {
        Arc::new(Image::from_bytes(
            ImageFormat::Png,
            include_bytes!("../assets/agents/claude_32.png").to_vec(),
        ))
    });
    static CLAUDE_64: LazyLock<Arc<Image>> = LazyLock::new(|| {
        Arc::new(Image::from_bytes(
            ImageFormat::Png,
            include_bytes!("../assets/agents/claude_64.png").to_vec(),
        ))
    });
    static CLAUDE_FULL: LazyLock<Arc<Image>> = LazyLock::new(|| {
        Arc::new(Image::from_bytes(
            ImageFormat::Png,
            include_bytes!("../assets/agents/claude.png").to_vec(),
        ))
    });
    static KIMI_32: LazyLock<Arc<Image>> = LazyLock::new(|| {
        Arc::new(Image::from_bytes(
            ImageFormat::Png,
            include_bytes!("../assets/agents/kimi_32.png").to_vec(),
        ))
    });
    static KIMI_64: LazyLock<Arc<Image>> = LazyLock::new(|| {
        Arc::new(Image::from_bytes(
            ImageFormat::Png,
            include_bytes!("../assets/agents/kimi_64.png").to_vec(),
        ))
    });
    static KIMI_FULL: LazyLock<Arc<Image>> = LazyLock::new(|| {
        Arc::new(Image::from_bytes(
            ImageFormat::Png,
            include_bytes!("../assets/agents/kimi.png").to_vec(),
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
        (aio_agent::AgentKind::Claude, true, _) => &*CLAUDE_32,
        (aio_agent::AgentKind::Claude, false, true) => &*CLAUDE_64,
        (aio_agent::AgentKind::Claude, false, false) => &*CLAUDE_FULL,
        (aio_agent::AgentKind::Kimi, true, _) => &*KIMI_32,
        (aio_agent::AgentKind::Kimi, false, true) => &*KIMI_64,
        (aio_agent::AgentKind::Kimi, false, false) => &*KIMI_FULL,
    };
    gpui::img(image.clone()).size(px(snapped)).flex_shrink_0()
}

/// Brand-aligned accent shared by every per-agent surface (quota rings, badges, headers).
pub const fn agent_accent(kind: aio_agent::AgentKind) -> u32 {
    use aio_agent::AgentKind;
    match kind {
        AgentKind::Codex => ACCENT_BLUE,
        AgentKind::Agy => ACCENT_GREEN,
        AgentKind::Claude => ACCENT_AMBER,
        AgentKind::Kimi => ACCENT_PURPLE,
    }
}

// Terminal palette — shares `--ui-code-bg` (`#0F1014`) in BOTH Dark & Light themes so standard
// ANSI escape colors remain crisp, high-contrast, and unified with code surfaces.
pub const TERMINAL_BG: u32 = 0x0F1014;
pub const TERMINAL_FG: u32 = 0xE4E6EC;
pub const TERMINAL_MUTED: u32 = 0x7A8090;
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
        let dark_sidebar = resolve_hex(BG_SIDEBAR);
        let dark_cta = resolve_hex(CTA_BG);
        let dark_shell_rgba = resolve_rgba(BG_SHELL);
        set_active_theme_mode_raw(UiThemeMode::Light);
        let light_canvas = resolve_hex(BG_CANVAS);
        let light_sidebar = resolve_hex(BG_SIDEBAR);
        let light_cta = resolve_hex(CTA_BG);
        let light_shell_rgba = resolve_rgba(BG_SHELL);
        set_active_theme_mode_raw(UiThemeMode::Dark);

        assert_eq!(dark_canvas, 0x141418);
        assert_eq!(dark_sidebar, 0x0E0E12);
        assert!(dark_sidebar < dark_canvas);
        assert_eq!(dark_cta, 0xECECEF);
        assert_eq!(light_canvas, 0xF5F6F8);
        assert_eq!(light_sidebar, 0xECEDF0);
        assert!(light_sidebar < light_canvas);
        assert_eq!(light_cta, 0x2D68D6);
        assert_ne!(dark_cta, light_cta);
        assert!(dark_shell_rgba & 0xFF < 0xFF);
        assert!(light_shell_rgba & 0xFF < 0xFF);
        assert_eq!(resolve_rgba(0x112233), 0x112233FF);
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
