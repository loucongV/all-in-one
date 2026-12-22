use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use aio_workbench::SessionStatus;
use gpui::prelude::FluentBuilder as _;
use gpui::{AnyView, App, Context, Div, ElementId, Entity, Hsla, IntoElement, ParentElement, Rems, Styled, Window, canvas, div, px, rems, rgb};
use gpui_component::highlighter::{FontStyle, FontWeightContent, HighlightTheme, ThemeStyle};
use gpui_component::input::{Input, InputState};
use gpui_component::menu::{DropdownMenu as _, PopupMenu};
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
    theme.shadow = false;
    // Default / Outline buttons share the subtle Carbon elevated surface instead of hollow wireframes.
    theme.button = c(BG_CARD);
    theme.button_hover = c(BG_HOVER);
    theme.button_active = c(BG_ACTIVE);
    theme.button_foreground = c(0xD8DCE4);
    // Primary CTA: crisp JetBrains/Linear cobalt that stands out cleanly without harsh glare.
    theme.primary = c(0x3574F0);
    theme.primary_hover = c(0x4682F6);
    theme.primary_active = c(0x2B62D1);
    theme.primary_foreground = c(0xF8FAFC);
    theme.button_primary = c(0x2B67D9);
    theme.button_primary_hover = c(0x3774E8);
    theme.button_primary_active = c(0x2458BD);
    theme.button_primary_foreground = c(0xF8FAFC);
    // Secondary / subtle buttons: soft elevated Carbon fill with restrained contrast.
    theme.secondary = c(BG_CARD);
    theme.secondary_hover = c(BG_HOVER);
    theme.secondary_active = c(BG_ACTIVE);
    theme.secondary_foreground = c(0xA6AEBC);
    theme.button_secondary = c(BG_CARD);
    theme.button_secondary_hover = c(BG_HOVER);
    theme.button_secondary_active = c(BG_ACTIVE);
    theme.button_secondary_foreground = c(0xD6DAE2);
    // Semantic danger & success buttons: restrained dark tints with crisp legibility.
    theme.danger = c(0xE0525E);
    theme.button_danger = c(0x36181D);
    theme.button_danger_hover = c(0x481F26);
    theme.button_danger_active = c(0x59262F);
    theme.button_danger_foreground = c(0xFF9EA6);
    theme.button_success = c(ACCENT_GREEN_BG);
    theme.button_success_hover = c(0x173B29);
    theme.button_success_active = c(0x1C4934);
    theme.button_success_foreground = c(0x86E3AD);
    // Ghost buttons and menu items inherit accent hover surface and primary text.
    theme.accent = c(BG_HOVER);
    theme.accent_foreground = c(TEXT_PRIMARY);
}

/// Applies refined Carbon dark styling to all `gpui-component` inputs, textareas, and popovers
/// globally: removes the thick muddy outer focus halo in favor of a crisp 1px accent border,
/// calibrates the dark recessed input surface and hairline border, and unifies corner radii at 6px.
pub fn apply_input_theme(theme: &mut Theme) {
    theme.focus_ring = false;
    theme.radius = px(6.0);
    theme.colors.background = c(BG_CANVAS);
    theme.colors.border = c(BORDER_SUBTLE);
    theme.colors.input = c(0x242832);
    theme.colors.ring = c(ACCENT_BLUE);
    theme.colors.popover = c(BG_CARD);
    theme.colors.popover_foreground = c(TEXT_PRIMARY);
    theme.colors.muted_foreground = c(0x646C7A);
}

/// Primary CTA button (`28px` height, cobalt accent fill, crisp white label).
pub fn primary_button(id: impl Into<ElementId>) -> Button {
    Button::new(id)
        .small()
        .primary()
        .h(px(28.))
        .px_3()
        .rounded(px(6.))
        .text_size(fs(12.5))
}

/// Secondary Carbon button (`28px` height, subtle `BG_CARD` fill + hairline border).
pub fn secondary_button(id: impl Into<ElementId>) -> Button {
    Button::new(id)
        .small()
        .secondary()
        .h(px(28.))
        .px_3()
        .rounded(px(6.))
        .border_1()
        .border_color(c(BORDER_SUBTLE))
        .text_size(fs(12.5))
}

/// Compact toolbar ghost button (`26px` height, matches `compact_button` baseline).
pub fn compact_ghost_button(id: impl Into<ElementId>) -> Button {
    Button::new(id)
        .xsmall()
        .ghost()
        .h(px(26.))
        .px_2()
        .rounded(px(6.))
        .text_size(fs(12.0))
        .text_color(c(TEXT_SECONDARY))
}

/// Compact toolbar secondary button (`26px` height, generous padding for CJK labels).
pub fn compact_button(id: impl Into<ElementId>) -> Button {
    Button::new(id)
        .xsmall()
        .secondary()
        .h(px(26.))
        .px_2p5()
        .rounded(px(6.))
        .border_1()
        .border_color(c(BORDER_SUBTLE))
        .text_size(fs(12.0))
}

/// Compact toolbar primary button (`26px` height, restrained low-luminance blue tint + hairline
/// border so inline `38px` toolbars stay calm and cohesive with Carbon surfaces).
pub fn compact_primary_button(id: impl Into<ElementId>) -> Button {
    Button::new(id)
        .xsmall()
        .ghost()
        .h(px(26.))
        .px_2p5()
        .rounded(px(6.))
        .bg(c(ACCENT_BLUE_BG))
        .border_1()
        .border_color(c(0x264470))
        .text_size(fs(12.0))
        .text_color(c(0x97C4FF))
}

/// Compact inline danger button (`26px` height, restrained crimson tint + hairline border).
pub fn compact_danger_button(id: impl Into<ElementId>) -> Button {
    Button::new(id)
        .xsmall()
        .danger()
        .h(px(26.))
        .px_2p5()
        .rounded(px(6.))
        .border_1()
        .border_color(c(0x52232B))
        .text_size(fs(12.0))
}

/// Labeled ghost action button (`28px` height with horizontal text padding).
/// For icon-only buttons, use [`icon_button`] instead so horizontal padding does not clip the icon.
pub fn action_button(id: impl Into<ElementId>) -> Button {
    Button::new(id)
        .small()
        .ghost()
        .h(px(28.))
        .px_2p5()
        .rounded(px(6.))
        .text_size(fs(12.5))
}

/// Square ghost icon-only button (`28x28`, zero horizontal padding) so the icon is centered
/// and never clipped by `Button`'s inner `overflow_hidden`.
pub fn icon_button(id: impl Into<ElementId>) -> Button {
    Button::new(id)
        .small()
        .ghost()
        .w(px(28.))
        .h(px(28.))
        .px_0()
        .rounded(px(6.))
}

/// Unified Carbon recessed search input (`30px` height, subtle hairline border, clear button).
pub fn search_input(state: &Entity<InputState>) -> Input {
    Input::new(state)
        .small()
        .h(px(30.))
        .px_2p5()
        .rounded(px(6.))
        .bg(c(BG_INPUT))
        .border_color(c(BORDER_SUBTLE))
        .text_size(fs(12.5))
        .cleanable(true)
        .prefix(icon(IconName::Search, 12.5).text_color(c(TEXT_MUTED)))
}

/// Unified Carbon form text input (`32px` height, recessed `BG_INPUT` fill + hairline border).
pub fn field_input(state: &Entity<InputState>) -> Input {
    Input::new(state)
        .small()
        .h(px(32.))
        .px_2p5()
        .rounded(px(6.))
        .bg(c(BG_INPUT))
        .border_color(c(BORDER_SUBTLE))
        .text_size(fs(12.5))
}

// Layout Metrics
pub const TITLEBAR_HEIGHT: f32 = 38.0;
pub const SUBBAR_HEIGHT: f32 = 38.0;
pub const STATUSBAR_HEIGHT: f32 = 26.0;
pub const RAIL_WIDTH: f32 = 56.0;
pub const STAGE_MIN_WIDTH: f32 = 360.0;
pub const SIDEBAR_WIDTH: f32 = 280.0;
pub const SIDEBAR_MIN_WIDTH: f32 = 200.0;
pub const SIDEBAR_MAX_WIDTH: f32 = 560.0;
pub const CODE_SPLIT_PANEL_WIDTH: f32 = 340.0;
pub const CODE_SPLIT_PANEL_MIN_WIDTH: f32 = 220.0;
pub const CODE_AGENT_SPLIT_WIDTH: f32 = 480.0;
pub const CODE_AGENT_SPLIT_MIN_WIDTH: f32 = 360.0;
pub const CODE_BOTTOM_PANEL_HEIGHT: f32 = 300.0;
pub const CODE_BOTTOM_PANEL_MIN_HEIGHT: f32 = 140.0;
pub const INSPECTOR_WIDTH: f32 = 560.0;
pub const INSPECTOR_MIN_WIDTH: f32 = 380.0;
pub const INSPECTOR_MAX_WIDTH: f32 = 960.0;

pub const UI_FONT_SIZE_MIN: u8 = 12;
pub const UI_FONT_SIZE_MAX: u8 = 24;
pub const UI_FONT_SIZE_DEFAULT: u8 = 16;

/// Converts a design-time pixel font size (authored against 16px root) into `Rems`
/// so all text scales proportionally when `Theme::font_size` / `window.rem_size()` changes.
pub fn fs(base_px: f32) -> Rems {
    rems(base_px / 16.0)
}

/// Picks a comfortable UI font size from the current logical window/display width
/// when the user has not saved an explicit override (`ui_font_size = None`).
pub fn recommended_ui_font_size(logical_width_px: f32) -> u8 {
    if logical_width_px >= 2300.0 {
        18
    } else if logical_width_px >= 1800.0 {
        16
    } else if logical_width_px >= 1480.0 {
        15
    } else if logical_width_px >= 1220.0 {
        14
    } else {
        13
    }
}

pub fn apply_ui_font_size(size: u8, cx: &mut App) {
    let clamped = size.clamp(UI_FONT_SIZE_MIN, UI_FONT_SIZE_MAX);
    let base = f32::from(clamped);
    let mono = (base * 0.84).round();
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

pub fn c(hex: u32) -> Hsla {
    rgb(hex).into()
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

// Code Editor Palette — JetBrains New UI "Islands Dark"
pub const EDITOR_BG: u32 = 0x191A1C;
pub const EDITOR_GUTTER_BG: u32 = 0x191A1C;
pub const EDITOR_ACTIVE_LINE: u32 = 0x1F2024;
pub const EDITOR_FG: u32 = 0xBCBEC4;
pub const EDITOR_FG_STRONG: u32 = 0xDFE1E5;
pub const EDITOR_CARET: u32 = 0xCED0D6;
pub const EDITOR_LINE_NUMBER: u32 = 0x4B5059;
pub const EDITOR_ACTIVE_LINE_NUMBER: u32 = 0xA1A3AB;
pub const EDITOR_INVISIBLE: u32 = 0x323438;
pub const EDITOR_SELECTION: u32 = 0x214283;
pub const EDITOR_LINK: u32 = 0x548AF7;
pub const EDITOR_LINK_HOVER: u32 = 0x71A1FE;

// Islands Dark Syntax Tokens
pub const SYN_KEYWORD: u32 = 0xCF8E6D;
pub const SYN_STRING: u32 = 0x6AAB73;
pub const SYN_ESCAPE: u32 = 0xCF8E6D;
pub const SYN_REGEXP: u32 = 0x42C3D4;
pub const SYN_NUMBER: u32 = 0x2AACB8;
pub const SYN_TYPE: u32 = 0xBCBEC4;
pub const SYN_FUNCTION: u32 = 0x56A8F5;
pub const SYN_FUNCTION_CALL: u32 = 0xBCBEC4;
pub const SYN_ANNOTATION: u32 = 0xB3AE60;
pub const SYN_PROPERTY: u32 = 0xC77DBB;
pub const SYN_CONSTANT: u32 = 0xC77DBB;
pub const SYN_BUILTIN: u32 = 0x8888C6;
pub const SYN_SELF: u32 = 0x94558D;
pub const SYN_COMMENT: u32 = 0x7A7E85;
pub const SYN_DOC_COMMENT: u32 = 0x5F826B;
pub const SYN_TAG: u32 = 0xD5B778;
pub const SYN_VARIABLE: u32 = 0xBCBEC4;
pub const SYN_PUNCT: u32 = 0xBCBEC4;

// Project Tree Semantic Colors (aligned with AIO Carbon BG_PANEL surface + Islands Dark icons)
pub const TREE_BG: u32 = BG_PANEL;
pub const TREE_INDENT_GUIDE: u32 = BORDER_SUBTLE;
pub const TREE_ROW_HOVER_BG: u32 = BG_HOVER;
pub const TREE_ROW_SELECTED_BG: u32 = 0x1E314F;
pub const TREE_ROW_EXCLUDED_BG: u32 = 0x1E1A14;
pub const TREE_ROW_EXCLUDED_HOVER_BG: u32 = 0x262018;
pub const TREE_TEXT_EXCLUDED: u32 = 0xC49A6C;
pub const TREE_TEXT_DOTFILE: u32 = 0xB88A52;
pub const TREE_TEXT_MODULE: u32 = 0xDFE1E5;
pub const TREE_TEXT_NORMAL: u32 = 0xCED0D6;
pub const TREE_DIR_NORMAL: u32 = 0x868A91;
pub const TREE_DIR_MODULE: u32 = 0x9DA0A8;
pub const TREE_DIR_MODULE_BADGE: u32 = 0x548AF7;
pub const TREE_DIR_SOURCE_ROOT: u32 = 0x3574F0;
pub const TREE_DIR_TEST_ROOT: u32 = 0x57965C;
pub const TREE_DIR_RESOURCES_ROOT: u32 = 0x868A91;
pub const TREE_DIR_RESOURCES_BADGE: u32 = 0xD4A754;
pub const TREE_DIR_EXCLUDED: u32 = 0xC78D46;
pub const TREE_FILE_MAVEN: u32 = 0x548AF7;
pub const TREE_FILE_SPRING_CONFIG: u32 = 0x57965C;
pub const TREE_FILE_JVM: u32 = 0x548AF7;
pub const TREE_FILE_MARKUP: u32 = 0xE09145;
pub const TREE_FILE_GO: u32 = 0x4DB8D9;
pub const TREE_FILE_RUST: u32 = 0xDE7E4F;
pub const TREE_FILE_JS_TS: u32 = 0x3574F0;
pub const TREE_FILE_PYTHON: u32 = 0x56A8F5;
pub const TREE_FILE_DATA: u32 = 0xC77DBB;
pub const TREE_FILE_IMAGE: u32 = 0x548AF7;
pub const TREE_FILE_TEXT: u32 = 0x9DA0A8;

fn syn_style(hex: u32, italic: bool, bold: bool) -> ThemeStyle {
    let mut style: ThemeStyle =
        serde_json::from_str("{}").expect("empty ThemeStyle must deserialize");
    style.color = Some(c(hex));
    if italic {
        style.font_style = Some(FontStyle::Italic);
    }
    if bold {
        style.font_weight = Some(FontWeightContent::Bold);
    }
    style
}

/// Builds the JetBrains New UI "Islands Dark" `HighlightTheme` for GPUI editors and code blocks.
pub fn islands_dark_highlight_theme() -> Arc<HighlightTheme> {
    let mut hl = (*HighlightTheme::default_dark()).clone();
    hl.name = "Islands Dark".to_owned();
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

/// Applies the Islands Dark editor surface, selection, caret, and syntax highlight theme.
pub fn apply_code_editor_theme(theme: &mut Theme) {
    theme.highlight_theme = islands_dark_highlight_theme();
    theme.colors.foreground = c(EDITOR_FG_STRONG);
    theme.colors.muted_foreground = c(0x5C6370);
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
        let theme = islands_dark_highlight_theme();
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

        let doc_comment = theme.style("comment.doc").expect("comment.doc style");
        assert_eq!(doc_comment.color, Some(c(SYN_DOC_COMMENT)));
        assert_eq!(doc_comment.font_style, Some(gpui::FontStyle::Italic));

        let constant = theme.style("constant").expect("constant style");
        assert_eq!(constant.color, Some(c(SYN_CONSTANT)));
        assert_eq!(constant.font_style, Some(gpui::FontStyle::Italic));
    }

    #[test]
    fn scales_ui_font_size_for_large_displays_and_converts_base_px_to_rems() {
        assert_eq!(recommended_ui_font_size(1100.0), 13);
        assert_eq!(recommended_ui_font_size(1360.0), 14);
        assert_eq!(recommended_ui_font_size(1600.0), 15);
        assert_eq!(recommended_ui_font_size(1920.0), 16);
        assert_eq!(recommended_ui_font_size(2560.0), 18);
        assert!((fs(16.0).0 - 1.0).abs() < f32::EPSILON);
        assert!((fs(12.0).0 - 0.75).abs() < f32::EPSILON);
    }
}
