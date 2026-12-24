//! Unified UI component primitives for All-in-One (Single Source of Truth).
//!
//! All floating menus, dropdown panels, menu rows, dividers, section headers, semantic badges,
//! and form select triggers should be composed from these helpers rather than hand-coding
//! ad-hoc padding, border radii, widths, or `BoxShadow` specs in individual views.
//!
//! Design baseline: the Composer `+` menu rhythm (`p_2 rounded_xl BG_CARD BORDER_STRONG`,
//! rows `px_3 py_2 rounded_lg gap_4`, icon `13.5px` + `gap_2p5` + `text_xs`).

use gpui::prelude::FluentBuilder as _;
use gpui::{
    BoxShadow, Div, ElementId, FontWeight, InteractiveElement, IntoElement, ParentElement,
    SharedString, Stateful, Styled, div, hsla, point, px,
};
use gpui_component::button::{Button, ButtonVariants as _};

use crate::theme::{
    ACCENT_AMBER, ACCENT_AMBER_BG, ACCENT_BLUE, ACCENT_BLUE_BG, ACCENT_GREEN, ACCENT_GREEN_BG,
    ACCENT_RED, ACCENT_RED_BG, BG_ACTIVE, BG_CANVAS, BG_CARD, BG_HOVER, BG_INPUT, BG_PANEL,
    BORDER_STRONG, BORDER_SUBTLE, IconName, RADIUS_LG, RADIUS_MD, RADIUS_SM, TEXT_MUTED,
    TEXT_PRIMARY, TEXT_SECONDARY, c, icon, is_light_theme, text_caption, text_micro, text_ui,
};

/// Canonical elevated shadow for floating popovers, dropdown menus, and context menus
/// (adapts cleanly between Graphite Dark deep shadow and Warm Paper Light soft shadow).
pub fn popover_shadow() -> Vec<BoxShadow> {
    if is_light_theme() {
        vec![
            BoxShadow {
                color: hsla(0.0, 0.0, 0.0, 0.08),
                offset: point(px(0.0), px(6.0)),
                blur_radius: px(20.0),
                spread_radius: px(0.0),
                inset: false,
            },
            BoxShadow {
                color: hsla(0.0, 0.0, 0.0, 0.04),
                offset: point(px(0.0), px(1.0)),
                blur_radius: px(3.0),
                spread_radius: px(0.0),
                inset: false,
            },
        ]
    } else {
        vec![BoxShadow {
            color: hsla(0.0, 0.0, 0.0, 0.45),
            offset: point(px(0.0), px(8.0)),
            blur_radius: px(24.0),
            spread_radius: px(0.0),
            inset: false,
        }]
    }
}

/// Canonical elevated shadow for modal dialogs and command overlays.
/// Uses a smooth two-layer optical falloff (ambient + contact) so GPUI's box-shadow shader
/// fades naturally without leaving a visible rectangular halo ring on Light backdrops.
pub fn modal_shadow() -> Vec<BoxShadow> {
    if is_light_theme() {
        vec![
            BoxShadow {
                color: hsla(0.0, 0.0, 0.0, 0.08),
                offset: point(px(0.0), px(8.0)),
                blur_radius: px(20.0),
                spread_radius: px(0.0),
                inset: false,
            },
            BoxShadow {
                color: hsla(0.0, 0.0, 0.0, 0.04),
                offset: point(px(0.0), px(2.0)),
                blur_radius: px(4.0),
                spread_radius: px(0.0),
                inset: false,
            },
        ]
    } else {
        vec![
            BoxShadow {
                color: hsla(0.0, 0.0, 0.0, 0.42),
                offset: point(px(0.0), px(10.0)),
                blur_radius: px(24.0),
                spread_radius: px(0.0),
                inset: false,
            },
            BoxShadow {
                color: hsla(0.0, 0.0, 0.0, 0.24),
                offset: point(px(0.0), px(2.0)),
                blur_radius: px(6.0),
                spread_radius: px(0.0),
                inset: false,
            },
        ]
    }
}

/// Tactile micro-elevation shadow for active segmented thumbs and raised controls.
/// Uses integer blur/offset only (never sub-pixel 0.5px rings) so edges stay razor-sharp on 1x DPI.
pub fn tactile_shadow() -> Vec<BoxShadow> {
    if is_light_theme() {
        vec![BoxShadow {
            color: hsla(0.0, 0.0, 0.0, 0.06),
            offset: point(px(0.0), px(1.0)),
            blur_radius: px(2.0),
            spread_radius: px(0.0),
            inset: false,
        }]
    } else {
        vec![BoxShadow {
            color: hsla(0.0, 0.0, 0.0, 0.32),
            offset: point(px(0.0), px(1.0)),
            blur_radius: px(3.0),
            spread_radius: px(0.0),
            inset: false,
        }]
    }
}

/// Soft elevation shadow for primary floating cards such as the Agent/Bot Composer.
pub fn card_shadow() -> Vec<BoxShadow> {
    if is_light_theme() {
        vec![
            BoxShadow {
                color: hsla(0.0, 0.0, 0.0, 0.07),
                offset: point(px(0.0), px(6.0)),
                blur_radius: px(20.0),
                spread_radius: px(0.0),
                inset: false,
            },
            BoxShadow {
                color: hsla(0.0, 0.0, 0.0, 0.04),
                offset: point(px(0.0), px(1.0)),
                blur_radius: px(3.0),
                spread_radius: px(0.0),
                inset: false,
            },
        ]
    } else {
        vec![
            BoxShadow {
                color: hsla(0.0, 0.0, 0.0, 0.36),
                offset: point(px(0.0), px(8.0)),
                blur_radius: px(22.0),
                spread_radius: px(0.0),
                inset: false,
            },
            BoxShadow {
                color: hsla(0.0, 0.0, 0.0, 0.22),
                offset: point(px(0.0), px(1.0)),
                blur_radius: px(2.0),
                spread_radius: px(0.0),
                inset: false,
            },
        ]
    }
}

/// Quiet neutral metadata chip for workspace subbars (Worktree branch, environment tag, etc.).
/// Keeps headers calm and monochrome instead of loud colored rectangles.
pub fn subtle_chip() -> Div {
    div()
        .flex_shrink_0()
        .h(px(24.0))
        .px_2()
        .rounded(px(RADIUS_SM))
        .bg(c(BG_PANEL))
        .border_1()
        .border_color(c(BORDER_SUBTLE))
        .flex()
        .items_center()
        .gap_1p5()
        .text_size(text_caption())
        .text_color(c(TEXT_SECONDARY))
}

/// Flat-to-Surface borderless interactive trigger used across titlebar, status bar,
/// subbars, and composer telemetry. Invisible at rest; reveals a soft pill on hover/active.
pub fn ghost_pill_trigger(id: impl Into<ElementId>, active: bool) -> Stateful<Div> {
    div()
        .id(id)
        .rounded(px(RADIUS_MD))
        .cursor_pointer()
        .flex()
        .items_center()
        .gap_1p5()
        .when(active, |d| d.bg(c(BG_ACTIVE)))
        .hover(move |s| {
            s.bg(if active { c(BG_ACTIVE) } else { c(BG_HOVER) })
                .text_color(c(TEXT_PRIMARY))
        })
        .text_color(c(if active { TEXT_PRIMARY } else { TEXT_SECONDARY }))
}

/// Compact square icon-only Flat-to-Surface trigger (`28x28px`, `RADIUS_MD`) for subbar
/// and toolbar action clusters (always pair with a descriptive tooltip and `16px` integer icon).
pub fn icon_action_trigger(id: impl Into<ElementId>, active: bool) -> Stateful<Div> {
    ghost_pill_trigger(id, active)
        .w(px(28.0))
        .h(px(28.0))
        .justify_center()
}

/// Recessed bordered utility capsule (`28px` height, `RADIUS_MD`) grouping related subbar icon
/// actions (e.g. Terminal / Diff / Workspace) into a single cohesive instrument bar.
pub fn toolbar_group() -> Div {
    div()
        .flex_shrink_0()
        .h(px(28.0))
        .p(px(2.0))
        .rounded(px(RADIUS_MD))
        .bg(c(BG_PANEL))
        .border_1()
        .border_color(c(BORDER_SUBTLE))
        .flex()
        .items_center()
        .gap(px(2.0))
}

/// Individual action segment inside a [`toolbar_group`] (`22px` height, `RADIUS_SM`).
pub fn toolbar_group_item(id: impl Into<ElementId>, active: bool) -> Stateful<Div> {
    let light = is_light_theme();
    div()
        .id(id)
        .h(px(22.0))
        .rounded(px(RADIUS_SM))
        .cursor_pointer()
        .flex()
        .items_center()
        .justify_center()
        .gap_1()
        .text_color(c(if active { TEXT_PRIMARY } else { TEXT_SECONDARY }))
        .when(active && light, |d| {
            d.bg(c(BG_CARD)).shadow(tactile_shadow())
        })
        .when(active && !light, |d| d.bg(c(BG_ACTIVE)))
        .when(!active, |d| {
            d.hover(|s| s.bg(c(BG_HOVER)).text_color(c(TEXT_PRIMARY)))
        })
}

/// Delicate vertical hairline divider inside a [`toolbar_group`].
pub fn toolbar_group_divider() -> Div {
    div().w_px().h(px(12.0)).bg(c(BORDER_SUBTLE))
}

/// Precision pure-icon Activity Rail button (`32x32px`, `8px` radius, exact 1:2 ratio with `16px` icons).
/// Active state elevates to a floating white tactile keycap in Pure Light or bordered graphite pill in Dark.
pub fn rail_icon_button(id: impl Into<ElementId>, active: bool) -> Stateful<Div> {
    let light = is_light_theme();
    div()
        .id(id)
        .relative()
        .w(px(32.0))
        .h(px(32.0))
        .rounded(px(RADIUS_MD))
        .cursor_pointer()
        .flex()
        .items_center()
        .justify_center()
        .text_color(c(if active { TEXT_PRIMARY } else { TEXT_MUTED }))
        .when(active && light, |d| {
            d.bg(c(BG_CARD))
                .border_1()
                .border_color(c(BORDER_SUBTLE))
                .shadow(tactile_shadow())
        })
        .when(active && !light, |d| {
            d.bg(c(BG_ACTIVE))
                .border_1()
                .border_color(c(BORDER_STRONG))
        })
        .when(!active, |d| {
            d.hover(|s| s.bg(c(BG_HOVER)).text_color(c(TEXT_PRIMARY)))
        })
}

/// Borderless selectable sidebar row sharing the exact tactile elevation language as the
/// Activity Rail (crisp white card with real 1px hairline + soft lift in Pure Light, graphite pill in Dark).
pub fn sidebar_selectable_row(id: impl Into<ElementId>, selected: bool) -> Stateful<Div> {
    let light = is_light_theme();
    div()
        .id(id)
        .rounded(px(RADIUS_MD))
        .cursor_pointer()
        .when(selected && light, |d| {
            d.bg(c(BG_CARD))
                .border_1()
                .border_color(c(BORDER_SUBTLE))
                .shadow(tactile_shadow())
        })
        .when(selected && !light, |d| d.bg(c(BG_ACTIVE)))
        .when(!selected, |d| d.hover(|s| s.bg(c(BG_HOVER))))
}

/// Recessed Segmented Control track (macOS / Linear / Vercel Geist style).
/// Pair with [`segmented_item`] for concentric floating active thumbs.
pub fn segmented_track() -> Div {
    div()
        .p(px(3.0))
        .rounded(px(RADIUS_MD + 2.0))
        .bg(c(BG_HOVER))
        .flex()
        .items_center()
        .gap(px(2.0))
}

/// Individual option inside a [`segmented_track`]. Active option elevates to `BG_CARD`
/// with a subtle [`tactile_shadow`]; inactive options stay borderless and transparent.
pub fn segmented_item(id: impl Into<ElementId>, active: bool) -> Stateful<Div> {
    div()
        .id(id)
        .h(px(24.0))
        .px_2p5()
        .rounded(px(RADIUS_SM + 1.0))
        .cursor_pointer()
        .flex()
        .items_center()
        .justify_center()
        .gap_1()
        .text_size(text_caption())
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
        .when(active, |d| {
            d.bg(c(BG_CARD))
                .when(is_light_theme(), |d| {
                    d.border_1().border_color(c(BORDER_SUBTLE))
                })
                .shadow(tactile_shadow())
        })
        .when(!active, |d| d.hover(|s| s.text_color(c(TEXT_PRIMARY))))
}

/// Borderless monospace keyboard shortcut pill (`Ctrl K`, `Enter`, etc.).
pub fn kbd_hint(keys: impl Into<SharedString>) -> Div {
    div()
        .flex_shrink_0()
        .px_1p5()
        .py(px(1.5))
        .rounded(px(RADIUS_SM))
        .bg(c(BG_PANEL))
        .font_family("JetBrains Mono")
        .text_size(text_micro())
        .text_color(c(TEXT_MUTED))
        .child(keys.into())
}

/// Subtle ambient lift for primary floating workspace islands on the continuous `BG_CHROME` shell.
pub fn island_shadow() -> Vec<BoxShadow> {
    if is_light_theme() {
        vec![BoxShadow {
            color: hsla(0.0, 0.0, 0.0, 0.04),
            offset: point(px(0.0), px(2.0)),
            blur_radius: px(6.0),
            spread_radius: px(0.0),
            inset: false,
        }]
    } else {
        Vec::new()
    }
}

/// Elevated rounded main workspace island (Linear / Arc / IntelliJ Islands architecture).
/// Floats cleanly on the continuous `BG_CHROME` outer shell with a single 1px hairline
/// silhouette, eliminating stacked top/bottom/side partition lines.
///
/// Note: GPUI's `overflow_hidden()` clips to a rectangular `content_mask` (not rounded
/// corners), so direct children must leave their background transparent to inherit
/// `BG_CANVAS` or use concentric `RADIUS_LG - 1.0` corners when painting distinct edge fills.
pub fn island_surface() -> Div {
    div()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .h_full()
        .mr_2()
        .rounded(px(RADIUS_LG))
        .bg(c(BG_CANVAS))
        .border_1()
        .border_color(c(BORDER_SUBTLE))
        .when(is_light_theme(), |d| d.shadow(island_shadow()))
        .overflow_hidden()
        .flex()
        .flex_col()
}

/// Standard settings / panel grouped surface card (`12px` radius, hairline border).
pub fn surface_card() -> Div {
    div()
        .w_full()
        .rounded(px(RADIUS_LG))
        .bg(c(BG_PANEL))
        .border_1()
        .border_color(c(BORDER_SUBTLE))
        .overflow_hidden()
        .flex()
        .flex_col()
}

/// Standard floating menu / dropdown surface container (`p_1p5 rounded_xl BG_CARD BORDER_STRONG`).
/// Concentric with `RADIUS_MD` (`8px`) menu rows inside `RADIUS_LG` (`12px`) shell.
pub fn menu_panel() -> Div {
    div()
        .p_1p5()
        .rounded(px(RADIUS_LG))
        .bg(c(BG_CARD))
        .border_1()
        .border_color(c(BORDER_STRONG))
        .shadow(popover_shadow())
        .flex()
        .flex_col()
        .gap(px(2.0))
}

/// Standard interactive menu row (`px_2p5 py_1p5 rounded(8px) gap_4`, `BG_HOVER` on hover).
pub fn menu_item_row(id: impl Into<ElementId>, selected: bool) -> Stateful<Div> {
    div()
        .id(id)
        .px_2p5()
        .py_1p5()
        .rounded(px(RADIUS_MD))
        .cursor_pointer()
        .bg(if selected { c(BG_ACTIVE) } else { c(BG_CARD) })
        .hover(|s| s.bg(c(BG_HOVER)))
        .flex()
        .items_center()
        .justify_between()
        .gap_4()
        .whitespace_nowrap()
        .text_size(text_ui())
        .text_color(c(TEXT_PRIMARY))
}

/// Destructive menu row (`ACCENT_RED` text, `ACCENT_RED_BG` on hover).
pub fn menu_danger_row(id: impl Into<ElementId>) -> Stateful<Div> {
    div()
        .id(id)
        .px_2p5()
        .py_1p5()
        .rounded(px(RADIUS_MD))
        .cursor_pointer()
        .bg(c(BG_CARD))
        .hover(|s| s.bg(c(ACCENT_RED_BG)))
        .flex()
        .items_center()
        .justify_between()
        .gap_4()
        .whitespace_nowrap()
        .text_size(text_ui())
        .text_color(c(ACCENT_RED))
}

/// Standard left-side icon + text cluster inside a menu row (`14px` integer icon + `gap_2p5`).
pub fn menu_label(icon_name: IconName, icon_color: u32, text: impl IntoElement) -> Div {
    div()
        .min_w_0()
        .flex()
        .items_center()
        .gap_2p5()
        .child(icon(icon_name, 14.0).flex_shrink_0().text_color(c(icon_color)))
        .child(text)
}

/// Standard right-side shortcut or subtle hint inside a menu row (`11px` monospace, `TEXT_MUTED`).
pub fn menu_hint(text: impl Into<SharedString>) -> Div {
    div()
        .flex_shrink_0()
        .font_family("JetBrains Mono")
        .text_size(text_micro())
        .text_color(c(TEXT_MUTED))
        .child(text.into())
}

/// Standard horizontal separator between menu groups.
pub fn menu_divider() -> Div {
    div().mx_1().my_1().h_px().bg(c(BORDER_SUBTLE))
}

/// Standard muted group header inside a menu or dropdown list (Swiss Editorial monospace metadata).
pub fn menu_section_header(title: impl Into<SharedString>, count: Option<usize>) -> Div {
    div()
        .px_3()
        .pt_1p5()
        .pb_0p5()
        .flex()
        .items_center()
        .justify_between()
        .gap_2()
        .font_family("JetBrains Mono")
        .text_size(text_micro())
        .font_weight(FontWeight::MEDIUM)
        .text_color(c(TEXT_MUTED))
        .child(title.into())
        .when_some(count, |d, n| {
            d.child(div().text_size(text_micro()).child(n.to_string()))
        })
}

/// Semantic tone for compact inline badges (full design-system token palette).
#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BadgeTone {
    Neutral,
    Blue,
    Green,
    Amber,
    Red,
}

impl BadgeTone {
    pub const fn colors(self) -> (u32, u32) {
        match self {
            Self::Neutral => (BG_PANEL, TEXT_SECONDARY),
            Self::Blue => (ACCENT_BLUE_BG, ACCENT_BLUE),
            Self::Green => (ACCENT_GREEN_BG, ACCENT_GREEN),
            Self::Amber => (ACCENT_AMBER_BG, ACCENT_AMBER),
            Self::Red => (ACCENT_RED_BG, ACCENT_RED),
        }
    }
}

/// Unified compact inline badge (`px_1p5 py(1.5px) rounded(6px) 12px`).
pub fn badge(label: impl Into<SharedString>, tone: BadgeTone) -> Div {
    let (bg, fg) = tone.colors();
    div()
        .flex_shrink_0()
        .px_1p5()
        .py(px(1.5))
        .rounded(px(RADIUS_SM))
        .bg(c(bg))
        .text_size(text_caption())
        .text_color(c(fg))
        .child(label.into())
}

/// Full-width form select trigger matching `form_input` (`34px` height, `BG_INPUT`, `8px` radius).
/// Note: never chain `.hover(...)` on `gpui_component::Button`.
pub fn select_trigger_button(id: impl Into<ElementId>) -> Button {
    Button::new(id)
        .ghost()
        .compact()
        .w_full()
        .h(px(34.0))
        .px_3()
        .rounded(px(RADIUS_MD))
        .bg(c(BG_INPUT))
        .border_1()
        .border_color(c(BORDER_SUBTLE))
}

/// Consistent form field label row (`12px` normal weight for crisp 1x DPI CJK rendering),
/// with an optional right-aligned muted hint (e.g. `"可选"`, `"0–15"`).
pub fn form_field_label(label: impl Into<SharedString>, hint: Option<&'static str>) -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap_2()
        .child(
            div()
                .text_size(text_caption())
                .font_weight(FontWeight::NORMAL)
                .text_color(c(TEXT_SECONDARY))
                .child(label.into()),
        )
        .when_some(hint, |d, h| {
            d.child(
                div()
                    .text_size(text_caption())
                    .text_color(c(TEXT_MUTED))
                    .child(h),
            )
        })
}

/// Vertical form field wrapper pairing [`form_field_label`] with a single control (`gap_1p5`).
pub fn form_field(
    label: impl Into<SharedString>,
    hint: Option<&'static str>,
    control: impl IntoElement,
) -> Div {
    div()
        .min_w_0()
        .flex()
        .flex_col()
        .gap_1p5()
        .child(form_field_label(label, hint))
        .child(control)
}

/// Quiet muted helper caption placed below a form control instead of cramming instructions
/// into the field label.
pub fn form_helper(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(text_caption())
        .text_color(c(TEXT_MUTED))
        .child(text.into())
}

/// Hairline separator dividing logical sections inside a form modal.
pub fn form_section_divider() -> Div {
    div().w_full().h_px().bg(c(BORDER_SUBTLE))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn badge_tones_map_to_distinct_semantic_surfaces() {
        assert_eq!(BadgeTone::Amber.colors(), (ACCENT_AMBER_BG, ACCENT_AMBER));
        assert_eq!(BadgeTone::Blue.colors(), (ACCENT_BLUE_BG, ACCENT_BLUE));
        assert_eq!(BadgeTone::Green.colors(), (ACCENT_GREEN_BG, ACCENT_GREEN));
        assert_eq!(BadgeTone::Red.colors(), (ACCENT_RED_BG, ACCENT_RED));
        assert_eq!(BadgeTone::Neutral.colors(), (BG_PANEL, TEXT_SECONDARY));
    }
}
