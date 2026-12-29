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
    Anchor, AnyElement, BoxShadow, Context, Div, ElementId, Entity, Focusable as _, FontWeight,
    Hsla, InteractiveElement, IntoElement, MouseButton, ParentElement, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled, Window, div, hsla, point, px,
};
use gpui_component::Sizable as _;
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Input, InputState};
use gpui_component::menu::{DropdownMenu as _, PopupMenuItem};

use crate::theme::{
    ACCENT_AMBER, ACCENT_AMBER_BG, ACCENT_AMBER_BORDER, ACCENT_BLUE, ACCENT_GREEN, ACCENT_PURPLE,
    ACCENT_RED, ACCENT_RED_BG, ACCENT_RED_BORDER, ACCENT_RED_TEXT, BG_ACTIVE, BG_CANVAS, BG_CARD,
    BG_FLOAT,
    BG_HOVER, BG_INPUT, BG_PANEL, BORDER_FLOAT, BORDER_STRONG, BORDER_SUBTLE, CTA_BG, IconName,
    RADIUS_LG, RADIUS_MD, RADIUS_SM, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, c, icon,
    is_light_theme, text_caption, text_micro, text_ui, tip,
};

/// Specular 1px inner top-edge rim highlight (`inset 0 1px 0`), the signature craft detail
/// of Vibrancy Obsidian (`white@6%..14%`) and Neutral Alabaster (`white@72%..90%`).
fn rim_top_shadow(dark_alpha: f32, light_alpha: f32) -> BoxShadow {
    rim_top_shadow_alpha(if is_light_theme() {
        light_alpha
    } else {
        dark_alpha
    })
}

fn rim_top_shadow_alpha(alpha: f32) -> BoxShadow {
    BoxShadow {
        color: hsla(0.0, 0.0, 1.0, alpha),
        offset: point(px(0.0), px(1.0)),
        blur_radius: px(0.0),
        spread_radius: px(0.0),
        inset: true,
    }
}

/// Canonical elevated shadow for floating popovers, dropdown menus, and context menus
/// (`ui-float-surface`: top specular highlight + two-layer optical drop shadow).
pub fn popover_shadow() -> Vec<BoxShadow> {
    if is_light_theme() {
        vec![
            rim_top_shadow(0.14, 0.85),
            BoxShadow {
                color: hsla(220.0 / 360.0, 0.12, 0.14, 0.14),
                offset: point(px(0.0), px(14.0)),
                blur_radius: px(32.0),
                spread_radius: px(-8.0),
                inset: false,
            },
            BoxShadow {
                color: hsla(220.0 / 360.0, 0.12, 0.14, 0.07),
                offset: point(px(0.0), px(3.0)),
                blur_radius: px(10.0),
                spread_radius: px(-2.0),
                inset: false,
            },
        ]
    } else {
        vec![
            rim_top_shadow(0.14, 1.0),
            BoxShadow {
                color: hsla(0.0, 0.0, 0.0, 0.68),
                offset: point(px(0.0), px(16.0)),
                blur_radius: px(40.0),
                spread_radius: px(-8.0),
                inset: false,
            },
            BoxShadow {
                color: hsla(0.0, 0.0, 0.0, 0.44),
                offset: point(px(0.0), px(4.0)),
                blur_radius: px(12.0),
                spread_radius: px(-2.0),
                inset: false,
            },
        ]
    }
}

/// Canonical elevated shadow for modal dialogs and command overlays
/// (`ui-float-surface` with smooth optical falloff + specular top rim).
pub fn modal_shadow() -> Vec<BoxShadow> {
    if is_light_theme() {
        vec![
            rim_top_shadow(0.14, 0.85),
            BoxShadow {
                color: hsla(220.0 / 360.0, 0.12, 0.14, 0.16),
                offset: point(px(0.0), px(18.0)),
                blur_radius: px(40.0),
                spread_radius: px(-10.0),
                inset: false,
            },
            BoxShadow {
                color: hsla(220.0 / 360.0, 0.12, 0.14, 0.07),
                offset: point(px(0.0), px(4.0)),
                blur_radius: px(12.0),
                spread_radius: px(-4.0),
                inset: false,
            },
        ]
    } else {
        vec![
            rim_top_shadow(0.14, 1.0),
            BoxShadow {
                color: hsla(0.0, 0.0, 0.0, 0.72),
                offset: point(px(0.0), px(18.0)),
                blur_radius: px(44.0),
                spread_radius: px(-10.0),
                inset: false,
            },
            BoxShadow {
                color: hsla(0.0, 0.0, 0.0, 0.45),
                offset: point(px(0.0), px(4.0)),
                blur_radius: px(14.0),
                spread_radius: px(-4.0),
                inset: false,
            },
        ]
    }
}

/// Tactile micro-elevation shadow for active segmented thumbs and raised controls
/// (`--ui-control-inset` + crisp integer micro drop shadow).
pub fn tactile_shadow() -> Vec<BoxShadow> {
    if is_light_theme() {
        vec![
            rim_top_shadow(0.07, 0.82),
            BoxShadow {
                color: hsla(220.0 / 360.0, 0.10, 0.14, 0.08),
                offset: point(px(0.0), px(1.0)),
                blur_radius: px(3.0),
                spread_radius: px(0.0),
                inset: false,
            },
        ]
    } else {
        vec![
            rim_top_shadow(0.09, 0.92),
            BoxShadow {
                color: hsla(0.0, 0.0, 0.0, 0.38),
                offset: point(px(0.0), px(1.0)),
                blur_radius: px(3.0),
                spread_radius: px(0.0),
                inset: false,
            },
        ]
    }
}

/// Soft elevation shadow for primary floating cards such as the Agent/Bot Composer
/// (`--ui-surface-rim-top` + `--ui-surface-shadow`).
pub fn card_shadow() -> Vec<BoxShadow> {
    if is_light_theme() {
        vec![
            rim_top_shadow(0.10, 0.85),
            BoxShadow {
                color: hsla(220.0 / 360.0, 0.10, 0.14, 0.11),
                offset: point(px(0.0), px(10.0)),
                blur_radius: px(24.0),
                spread_radius: px(-10.0),
                inset: false,
            },
            BoxShadow {
                color: hsla(220.0 / 360.0, 0.10, 0.14, 0.05),
                offset: point(px(0.0), px(2.0)),
                blur_radius: px(6.0),
                spread_radius: px(0.0),
                inset: false,
            },
        ]
    } else {
        vec![
            rim_top_shadow(0.10, 1.0),
            BoxShadow {
                color: hsla(0.0, 0.0, 0.0, 0.44),
                offset: point(px(0.0), px(8.0)),
                blur_radius: px(22.0),
                spread_radius: px(-4.0),
                inset: false,
            },
            BoxShadow {
                color: hsla(0.0, 0.0, 0.0, 0.28),
                offset: point(px(0.0), px(2.0)),
                blur_radius: px(6.0),
                spread_radius: px(0.0),
                inset: false,
            },
        ]
    }
}

/// Subtle inset highlight + soft contact lift for grouped `surface_card()` containers.
pub fn surface_shadow() -> Vec<BoxShadow> {
    if is_light_theme() {
        vec![
            rim_top_shadow(0.06, 0.80),
            BoxShadow {
                color: hsla(220.0 / 360.0, 0.10, 0.14, 0.08),
                offset: point(px(0.0), px(6.0)),
                blur_radius: px(16.0),
                spread_radius: px(-8.0),
                inset: false,
            },
            BoxShadow {
                color: hsla(220.0 / 360.0, 0.10, 0.14, 0.04),
                offset: point(px(0.0), px(1.0)),
                blur_radius: px(4.0),
                spread_radius: px(0.0),
                inset: false,
            },
        ]
    } else {
        vec![
            rim_top_shadow(0.06, 1.0),
            BoxShadow {
                color: hsla(0.0, 0.0, 0.0, 0.26),
                offset: point(px(0.0), px(2.0)),
                blur_radius: px(10.0),
                spread_radius: px(0.0),
                inset: false,
            },
        ]
    }
}

/// Tactile keycap shadow (`--ui-kbd-shadow`: top specular edge + subtle bottom bevel).
fn kbd_shadow() -> Vec<BoxShadow> {
    if is_light_theme() {
        vec![
            rim_top_shadow(0.09, 0.85),
            BoxShadow {
                color: hsla(220.0 / 360.0, 0.10, 0.14, 0.10),
                offset: point(px(0.0), px(1.0)),
                blur_radius: px(0.0),
                spread_radius: px(0.0),
                inset: false,
            },
        ]
    } else {
        vec![
            rim_top_shadow(0.09, 1.0),
            BoxShadow {
                color: hsla(0.0, 0.0, 0.0, 0.55),
                offset: point(px(0.0), px(1.0)),
                blur_radius: px(0.0),
                spread_radius: px(0.0),
                inset: false,
            },
        ]
    }
}

/// Top specular inner rim for bordered control capsules (`--ui-control-inset`:
/// top navigation menu bar, command palette trigger, action buttons, segmented tracks).
pub fn control_inset_shadow() -> Vec<BoxShadow> {
    vec![rim_top_shadow(0.07, 0.90)]
}

/// Quiet neutral metadata pill for workspace subbars (Worktree branch, environment tag, etc.),
/// aligned with the kit's rounded neutral `Badge` surface (`BG_INPUT` + `BORDER_SUBTLE`).
pub fn subtle_chip() -> Div {
    div()
        .flex_shrink_0()
        .h(px(24.0))
        .px_2p5()
        .rounded_full()
        .bg(c(BG_INPUT))
        .border_1()
        .border_color(c(BORDER_SUBTLE))
        .shadow(vec![rim_top_shadow(0.06, 0.85)])
        .flex()
        .items_center()
        .gap_1p5()
        .text_size(text_caption())
        .text_color(c(TEXT_SECONDARY))
}

/// Compact sidebar count micro-pill (`min-w 20px, h 18px`) using the regular UI font so
/// numeric counters sit harmoniously beside CJK labels without spindly monospace contrast.
pub fn count_pill(count: usize, active: bool) -> Div {
    div()
        .flex_shrink_0()
        .min_w(px(20.0))
        .h(px(18.0))
        .px_1p5()
        .rounded_full()
        .bg(c(if active { BG_CARD } else { BG_INPUT }))
        .border_1()
        .border_color(c(BORDER_SUBTLE))
        .flex()
        .items_center()
        .justify_center()
        .text_size(text_micro())
        .font_weight(FontWeight::MEDIUM)
        .text_color(c(if active { TEXT_PRIMARY } else { TEXT_MUTED }))
        .child(count.to_string())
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
        .bg(c(BG_INPUT))
        .border_1()
        .border_color(c(BORDER_SUBTLE))
        .shadow(vec![rim_top_shadow(0.06, 0.85)])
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

pub type ClickCallback = Box<dyn Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static>;

/// Optional hidden-files toggle spec for [`path_picker_nav_capsule`].
pub struct PathPickerHiddenToggle {
    pub show_hidden: bool,
    pub hide_tip: &'static str,
    pub show_tip: &'static str,
    pub on_toggle: ClickCallback,
}

/// Shared recessed navigation capsule (`Up` / `Home` / optional `Toggle Hidden`) used across
/// directory and file picker modals (Add Project, Attach Image, Build Path Picker).
pub fn path_picker_nav_capsule(
    id_prefix: &'static str,
    on_up: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
    on_home: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
    hidden_toggle: Option<PathPickerHiddenToggle>,
) -> Div {
    let mut group = toolbar_group()
        .h(px(26.0))
        .child(
            toolbar_group_item(SharedString::from(format!("{id_prefix}-up")), false)
                .w(px(24.0))
                .h(px(20.0))
                .tooltip(tip("返回上级目录"))
                .on_click(on_up)
                .child(icon(IconName::ArrowUp, 13.0)),
        )
        .child(toolbar_group_divider())
        .child(
            toolbar_group_item(SharedString::from(format!("{id_prefix}-home")), false)
                .w(px(24.0))
                .h(px(20.0))
                .tooltip(tip("跳转到主目录"))
                .on_click(on_home)
                .child(icon(IconName::House, 13.0)),
        );

    if let Some(toggle) = hidden_toggle {
        let on_toggle = toggle.on_toggle;
        group = group
            .child(toolbar_group_divider())
            .child(
                toolbar_group_item(
                    SharedString::from(format!("{id_prefix}-hidden")),
                    toggle.show_hidden,
                )
                .w(px(24.0))
                .h(px(20.0))
                .tooltip(tip(if toggle.show_hidden {
                    toggle.hide_tip
                } else {
                    toggle.show_tip
                }))
                .on_click(move |ev, window, cx| on_toggle(ev, window, cx))
                .child(icon(
                    if toggle.show_hidden {
                        IconName::Eye
                    } else {
                        IconName::EyeOff
                    },
                    13.0,
                )),
            );
    }

    group
}

/// Compact Windows drive switcher bar (`C:`, `D:`, `E:`...) rendered across Local directory and
/// file pickers whenever multiple or Windows drive roots are available.
pub fn windows_drive_strip(
    id_prefix: &'static str,
    drives: &[String],
    current_path: &str,
    on_select: impl Fn(String, &mut Window, &mut gpui::App) + Clone + 'static,
) -> Option<Div> {
    if drives.is_empty() {
        return None;
    }
    let active_letter = aio_platform::env::windows_drive_letter(current_path);
    let mut track = segmented_track().flex_wrap();
    for drive in drives {
        let drive_letter = aio_platform::env::windows_drive_letter(drive);
        let label = drive_letter
            .map(|ch| format!("{ch}:"))
            .unwrap_or_else(|| drive.clone());
        let active = active_letter.is_some() && active_letter == drive_letter;
        let target = drive.clone();
        let tip_text = format!("切换到磁盘 {drive}");
        let cb = on_select.clone();
        track = track.child(
            segmented_item(
                SharedString::from(format!("{id_prefix}-drive-{label}")),
                active,
            )
            .h(px(22.0))
            .px_2()
            .tooltip(move |window, cx| {
                gpui_component::tooltip::Tooltip::new(tip_text.clone()).build(window, cx)
            })
            .on_click(move |_, window, cx| cb(target.clone(), window, cx))
            .child(label),
        );
    }

    Some(
        div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap_1()
                    .text_size(text_micro())
                    .text_color(c(TEXT_MUTED))
                    .child(icon(IconName::Server, 12.0).text_color(c(TEXT_MUTED)))
                    .child("磁盘"),
            )
            .child(track),
    )
}

/// Selectable sidebar row for the twin-island navigation pane:
/// elevated pill with crisp border and left vertical accent indicator (`2.5px`) when selected,
/// transparent border at rest so toggling selection never shifts layout by 1px.
pub fn sidebar_selectable_row(id: impl Into<ElementId>, selected: bool) -> Stateful<Div> {
    let light = is_light_theme();
    div()
        .id(id)
        .relative()
        .rounded(px(RADIUS_MD))
        .border_1()
        .border_color(gpui::transparent_black())
        .cursor_pointer()
        .when(selected && light, |d| {
            d.bg(c(BG_CARD))
                .border_color(c(BORDER_SUBTLE))
                .shadow(tactile_shadow())
        })
        .when(selected && !light, |d| {
            d.bg(c(BG_ACTIVE))
                .border_color(c(BORDER_STRONG))
                .shadow(control_inset_shadow())
        })
        .when(selected, |d| {
            d.child(
                div()
                    .absolute()
                    .left(px(4.0))
                    .top(px(6.0))
                    .bottom(px(6.0))
                    .w(px(2.5))
                    .rounded_full()
                    .bg(c(if light { ACCENT_BLUE } else { CTA_BG })),
            )
        })
        .when(!selected, |d| d.hover(|s| s.bg(c(BG_HOVER))))
}

/// Recessed Segmented Control track (macOS / Linear / Vibrancy Obsidian style).
/// Pair with [`segmented_item`] for concentric floating active thumbs.
pub fn segmented_track() -> Div {
    div()
        .p(px(3.0))
        .rounded(px(RADIUS_MD + 2.0))
        .bg(c(BG_INPUT))
        .border_1()
        .border_color(c(BORDER_SUBTLE))
        .shadow(vec![rim_top_shadow(0.06, 0.85)])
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

/// Tactile monospace keyboard shortcut keycap (`Ctrl K`, `Enter`, etc.)
/// styled with hairline border, top specular edge, and bottom bevel (`--ui-kbd-shadow`).
pub fn kbd_hint(keys: impl Into<SharedString>) -> Div {
    div()
        .flex_shrink_0()
        .px_1p5()
        .py(px(1.5))
        .rounded(px(RADIUS_SM - 1.0))
        .bg(if is_light_theme() {
            c(BG_CARD)
        } else {
            c(BG_INPUT)
        })
        .border_1()
        .border_color(c(BORDER_STRONG))
        .shadow(kbd_shadow())
        .font_family("JetBrains Mono")
        .text_size(text_micro())
        .text_color(c(TEXT_SECONDARY))
        .child(keys.into())
}

/// Subtle ambient lift + specular top rim for primary floating workspace islands on the
/// continuous translucent `shell_background()` backdrop (`VibrancyShell` architecture).
fn island_shadow() -> Vec<BoxShadow> {
    if is_light_theme() {
        vec![
            rim_top_shadow(0.09, 0.80),
            BoxShadow {
                color: hsla(220.0 / 360.0, 0.10, 0.14, 0.12),
                offset: point(px(0.0), px(10.0)),
                blur_radius: px(24.0),
                spread_radius: px(-12.0),
                inset: false,
            },
            BoxShadow {
                color: hsla(220.0 / 360.0, 0.10, 0.14, 0.05),
                offset: point(px(0.0), px(2.0)),
                blur_radius: px(6.0),
                spread_radius: px(0.0),
                inset: false,
            },
        ]
    } else {
        vec![
            rim_top_shadow(0.08, 1.0),
            BoxShadow {
                color: hsla(0.0, 0.0, 0.0, 0.36),
                offset: point(px(0.0), px(4.0)),
                blur_radius: px(16.0),
                spread_radius: px(0.0),
                inset: false,
            },
        ]
    }
}

/// Quieter recessed shadow for the left navigation island (`BG_SIDEBAR`), keeping the
/// primary right workspace island (`island_shadow`) visually dominant.
pub fn sidebar_island_shadow() -> Vec<BoxShadow> {
    if is_light_theme() {
        vec![
            rim_top_shadow(0.06, 0.72),
            BoxShadow {
                color: hsla(220.0 / 360.0, 0.10, 0.14, 0.07),
                offset: point(px(0.0), px(4.0)),
                blur_radius: px(12.0),
                spread_radius: px(-4.0),
                inset: false,
            },
        ]
    } else {
        vec![
            rim_top_shadow(0.05, 0.85),
            BoxShadow {
                color: hsla(0.0, 0.0, 0.0, 0.26),
                offset: point(px(0.0), px(2.0)),
                blur_radius: px(10.0),
                spread_radius: px(0.0),
                inset: false,
            },
        ]
    }
}

/// Core rounded workspace island shell (no outer margins) shared by single-island views
/// (`island_surface`) and stacked multi-island Bento columns (e.g. Conversation + Terminal,
/// Code Editor + Git Log / Build Output).
///
/// Note: GPUI's `overflow_hidden()` clips to a rectangular `content_mask` (not rounded
/// corners), so direct children must leave their background transparent to inherit
/// `bg_token` or use concentric `RADIUS_LG - 1.0` corners when painting distinct edge fills.
pub fn island_frame(bg_token: u32) -> Div {
    div()
        .rounded(px(RADIUS_LG))
        .bg(c(bg_token))
        .border_1()
        .border_color(c(BORDER_SUBTLE))
        .shadow(island_shadow())
        .overflow_hidden()
        .flex()
        .flex_col()
}

/// Elevated rounded main workspace island (twin-island architecture).
/// Floats cleanly inside the deeper outer shell alongside the recessed rounded left
/// navigation island, separated by an `8px` dark trough with matching `14px` corners.
pub fn island_surface() -> Div {
    island_frame(BG_CANVAS)
        .flex_1()
        .min_w_0()
        .min_h_0()
        .mr_3()
        .mb_3()
        .ml_2()
}

/// Outer stage row holding a primary workspace island alongside optional peer right-side
/// islands (Host Details, Agent Inspector, Wiki AI, SQL History), maintaining symmetrical
/// outer margins (`12px`) and `8px` dark troughs between sibling islands.
pub fn stage_island_row(has_left_sidebar: bool) -> Div {
    div()
        .relative()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .mr_3()
        .mb_3()
        .when(has_left_sidebar, |d| d.ml_2())
        .when(!has_left_sidebar, |d| d.ml_3())
        .flex()
        .flex_row()
}

/// Horizontal `8px` dark trough resize seam separating vertically stacked workspace islands
/// (matching the `8px` horizontal trough between left sidebar and right stage). Invisible
/// at rest; reveals a centered pill grip on hover or active drag.
pub fn horizontal_trough_seam(
    id: impl Into<ElementId>,
    group_name: impl Into<SharedString>,
    active: bool,
) -> Stateful<Div> {
    let group: SharedString = group_name.into();
    div()
        .id(id)
        .group(group.clone())
        .h(px(8.0))
        .w_full()
        .flex_shrink_0()
        .cursor_row_resize()
        .flex()
        .items_center()
        .justify_center()
        .child(
            div()
                .w(px(40.0))
                .h(px(3.0))
                .rounded_full()
                .bg(c(if active { ACCENT_BLUE } else { BORDER_STRONG }))
                .when(!active, |d| {
                    d.opacity(0.0).group_hover(group, |s| s.opacity(1.0))
                }),
        )
}

/// Vertical `8px` dark trough resize seam separating side-by-side workspace islands
/// (e.g. Conversation island + Right Terminal island). Invisible at rest; reveals a
/// centered vertical pill grip on hover or active drag.
pub fn vertical_trough_seam(
    id: impl Into<ElementId>,
    group_name: impl Into<SharedString>,
    active: bool,
) -> Stateful<Div> {
    let group: SharedString = group_name.into();
    div()
        .id(id)
        .group(group.clone())
        .w(px(8.0))
        .h_full()
        .flex_shrink_0()
        .cursor_col_resize()
        .flex()
        .items_center()
        .justify_center()
        .child(
            div()
                .w(px(3.0))
                .h(px(40.0))
                .rounded_full()
                .bg(c(if active { ACCENT_BLUE } else { BORDER_STRONG }))
                .when(!active, |d| {
                    d.opacity(0.0).group_hover(group, |s| s.opacity(1.0))
                }),
        )
}

/// Standard settings / panel grouped surface card (`RADIUS_LG`, hairline border, top rim).
pub fn surface_card() -> Div {
    div()
        .w_full()
        .rounded(px(RADIUS_LG))
        .bg(c(BG_PANEL))
        .border_1()
        .border_color(c(BORDER_SUBTLE))
        .shadow(surface_shadow())
        .overflow_hidden()
        .flex()
        .flex_col()
}

/// Recessed tactile square icon container (`RADIUS_MD`, `BG_INPUT`, `BORDER_SUBTLE`,
/// `control_inset_shadow`) used in settings cards, modal headers, and popovers.
pub fn icon_badge_box(size_px: f32, sym: IconName, icon_size: f32, icon_color: u32) -> Div {
    div()
        .size(px(size_px))
        .flex_shrink_0()
        .rounded(px(RADIUS_MD))
        .bg(c(BG_INPUT))
        .border_1()
        .border_color(c(BORDER_SUBTLE))
        .shadow(control_inset_shadow())
        .flex()
        .items_center()
        .justify_center()
        .child(icon(sym, icon_size).text_color(c(icon_color)))
}

/// Standard two-column setting row (`title + optional subtitle/value | right control`)
/// shared across Agent, Appearance, Remote, and Terminal settings cards.
pub fn setting_row(
    title: &'static str,
    subtitle: Option<AnyElement>,
    control: impl IntoElement,
) -> Div {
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

/// Compact single-line settings row that folds explanatory copy into a subtle `ⓘ` hover tooltip
/// next to the label, keeping settings cards crisp and evenly aligned.
pub fn setting_row_with_tip(
    id: &'static str,
    title: &'static str,
    hint_text: impl Into<String>,
    control: impl IntoElement,
) -> Div {
    let hint_str = hint_text.into();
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
                .items_center()
                .gap_1p5()
                .child(
                    div()
                        .text_size(text_ui())
                        .font_weight(FontWeight::NORMAL)
                        .text_color(c(TEXT_PRIMARY))
                        .child(title),
                )
                .child(
                    div()
                        .id(SharedString::from(format!("setting-tip-{id}")))
                        .size(px(18.0))
                        .rounded_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_default()
                        .text_color(c(TEXT_MUTED))
                        .hover(|s| s.text_color(c(TEXT_SECONDARY)).bg(c(BG_HOVER)))
                        .tooltip(move |window, cx| {
                            gpui_component::tooltip::Tooltip::new(hint_str.clone())
                                .max_w(px(320.0))
                                .build(window, cx)
                        })
                        .child(icon(IconName::Info, 13.0)),
                ),
        )
        .child(div().flex_shrink_0().child(control))
}

/// Inset hairline horizontal divider separating sibling [`setting_row`] entries inside a card.
pub fn setting_row_divider() -> Div {
    div().mx_4().h_px().bg(c(BORDER_SUBTLE))
}

/// Tactile pill toggle switch shared by Code Build Settings, Git Stash options, and modal switches.
pub fn pill_toggle(checked: bool) -> Div {
    div()
        .w(px(36.0))
        .h(px(20.0))
        .p(px(2.0))
        .rounded_full()
        .flex_shrink_0()
        .bg(if checked { c(ACCENT_BLUE) } else { c(BG_INPUT) })
        .border_1()
        .border_color(if checked {
            c(ACCENT_BLUE)
        } else {
            c(BORDER_STRONG)
        })
        .flex()
        .items_center()
        .when(checked, |d| d.justify_end())
        .when(!checked, |d| d.justify_start())
        .child(
            div()
                .w(px(14.0))
                .h(px(14.0))
                .rounded_full()
                .bg(if checked {
                    c(crate::theme::TEXT_ON_PRIMARY)
                } else {
                    c(TEXT_SECONDARY)
                })
                .shadow(tactile_shadow()),
        )
}

/// Standard floating menu / dropdown surface container (`ui-float-surface`: `BG_FLOAT`,
/// `BORDER_FLOAT`, specular top rim + deep optical shadow).
/// Concentric with `RADIUS_MD` (`8px`) menu rows inside `RADIUS_LG` (`14px`) shell.
pub fn menu_panel() -> Div {
    div()
        .p_1p5()
        .rounded(px(RADIUS_LG))
        .bg(c(BG_FLOAT))
        .border_1()
        .border_color(c(BORDER_FLOAT))
        .shadow(popover_shadow())
        .overflow_hidden()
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
        .when(selected, |d| d.bg(c(BG_ACTIVE)))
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
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BadgeTone {
    Neutral,
    Blue,
    Green,
    Amber,
    Red,
    Purple,
}

impl BadgeTone {
    pub const fn fg_token(self) -> u32 {
        match self {
            Self::Neutral => TEXT_SECONDARY,
            Self::Blue => ACCENT_BLUE,
            Self::Green => ACCENT_GREEN,
            Self::Amber => ACCENT_AMBER,
            Self::Red => ACCENT_RED,
            Self::Purple => ACCENT_PURPLE,
        }
    }

    pub fn pill_colors(self) -> (Hsla, Hsla, Hsla) {
        let fg = c(self.fg_token());
        let light = is_light_theme();
        let (bg, border) = match self {
            Self::Neutral => (c(BG_INPUT), c(BORDER_SUBTLE)),
            _ => (
                fg.opacity(if light { 0.10 } else { 0.12 }),
                fg.opacity(if light { 0.24 } else { 0.26 }),
            ),
        };
        (bg, border, fg)
    }
}

/// Badge tone matching [`agent_accent`] so an agent reads as one colour across the app.
pub const fn agent_badge_tone(kind: aio_agent::AgentKind) -> BadgeTone {
    use aio_agent::AgentKind;
    match kind {
        AgentKind::Codex => BadgeTone::Blue,
        AgentKind::Agy => BadgeTone::Green,
        AgentKind::Claude => BadgeTone::Amber,
        AgentKind::Kimi => BadgeTone::Purple,
    }
}

fn pill_badge_base(tone: BadgeTone, height: f32) -> (Div, Hsla) {
    let (bg, border, fg) = tone.pill_colors();
    let el = div()
        .flex_shrink_0()
        .h(px(height))
        .rounded_full()
        .bg(bg)
        .border_1()
        .border_color(border)
        .flex()
        .items_center()
        .text_size(text_micro())
        .font_weight(FontWeight::MEDIUM)
        .text_color(fg);
    (el, fg)
}

/// Unified compact pill badge aligned with Vibrancy Obsidian / Neutral Alabaster
/// (subtle translucent glass tint + crisp 1px tinted hairline border + rounded-full).
pub fn badge(label: impl Into<SharedString>, tone: BadgeTone) -> Div {
    let (el, _) = pill_badge_base(tone, 20.0);
    el.px_2().child(label.into())
}

/// Compact pill status badge with a leading 5px semantic status dot (e.g. `已检测`, `WSL`).
pub fn status_badge(label: impl Into<SharedString>, tone: BadgeTone) -> Div {
    let (el, fg) = pill_badge_base(tone, 22.0);
    el.px_2p5()
        .gap_1p5()
        .child(div().size(px(5.0)).rounded_full().bg(fg))
        .child(label.into())
}

/// Compact clickable status/reconnect tag pill (`26px` height, `RADIUS_MD`) used in
/// conversation subbars (Agent stage, Split panes, Bot dock) so reconnect never renders as
/// a glaring full-white primary CTA button.
pub fn reconnect_tag(id: impl Into<ElementId>, enabled: bool) -> Stateful<Div> {
    let (bg, border, hover_border, dot, fg, label, hint) = if enabled {
        (
            ACCENT_AMBER_BG,
            ACCENT_AMBER_BORDER,
            ACCENT_AMBER,
            ACCENT_AMBER,
            ACCENT_AMBER,
            "重连",
            "点击连接或续接原会话",
        )
    } else {
        (
            ACCENT_RED_BG,
            ACCENT_RED_BORDER,
            ACCENT_RED,
            ACCENT_RED,
            ACCENT_RED_TEXT,
            "已停用",
            "当前智能体已停用，点击前往设置启用",
        )
    };
    div()
        .id(id)
        .flex_shrink_0()
        .h(px(26.0))
        .px_2p5()
        .rounded(px(RADIUS_MD))
        .bg(c(bg))
        .border_1()
        .border_color(c(border))
        .hover(move |s| s.border_color(c(hover_border)))
        .cursor_pointer()
        .flex()
        .items_center()
        .gap_1p5()
        .text_size(text_caption())
        .font_weight(FontWeight::MEDIUM)
        .text_color(c(fg))
        .tooltip(tip(hint))
        .child(div().size(px(6.0)).rounded_full().bg(c(dot)))
        .child(label)
}

/// Tactile recessed form input frame (`RADIUS_MD`, `BG_INPUT`, `BORDER_SUBTLE` / `ACCENT_RED`
/// on error, `control_inset_shadow`) shared across modals, editors, and tag inputs.
pub fn form_input_frame(has_error: bool) -> Div {
    div()
        .w_full()
        .px_3()
        .rounded(px(RADIUS_MD))
        .bg(c(BG_INPUT))
        .border_1()
        .border_color(if has_error {
            c(ACCENT_RED)
        } else {
            c(BORDER_SUBTLE)
        })
        .shadow(control_inset_shadow())
        .hover(move |s| {
            s.border_color(if has_error {
                c(ACCENT_RED)
            } else {
                c(BORDER_STRONG)
            })
        })
        .flex()
        .items_center()
}

/// Parses comma/semicolon-separated tags (ASCII or full-width Chinese), strips optional
/// leading `#`, and appends unique non-empty tags while preserving insertion order.
pub fn append_unique_tags(target: &mut Vec<String>, raw: &str) {
    for tag in raw
        .split([',', '，', ';', '；'])
        .map(|part| part.trim().trim_start_matches('#').trim_start())
        .filter(|t| !t.is_empty())
    {
        if !target.iter().any(|existing| existing == tag) {
            target.push(tag.to_owned());
        }
    }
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
        .shadow(control_inset_shadow())
}

/// Unified compact search/filter input primitive matching the Aether UI Kit `Input` spec
/// (`h-8`, `rounded-[8px]`, `BG_INPUT` -> `BG_CARD` on focus, `BORDER_SUBTLE` -> `BORDER_STRONG`
/// on focus, `control_inset_shadow`, leading search icon, round `×` clear button, and native
/// click-outside blur via `on_mouse_down_out`).
pub fn search_filter_input<V: 'static>(
    id: impl Into<ElementId>,
    clear_id: impl Into<ElementId>,
    state: &Entity<InputState>,
    window: &Window,
    cx: &Context<V>,
) -> Stateful<Div> {
    search_filter_input_sized(id, clear_id, state, 32.0, window, cx)
}

/// Compact `26px` toolbar-inline search/filter input (pixel-aligned with `26px` toolbar
/// capsules such as SQL `WHERE`, `导出`, and `DDL`).
pub fn compact_search_filter_input<V: 'static>(
    id: impl Into<ElementId>,
    clear_id: impl Into<ElementId>,
    state: &Entity<InputState>,
    window: &Window,
    cx: &Context<V>,
) -> Stateful<Div> {
    search_filter_input_sized(id, clear_id, state, 26.0, window, cx)
}

fn search_filter_input_sized<V: 'static>(
    id: impl Into<ElementId>,
    clear_id: impl Into<ElementId>,
    state: &Entity<InputState>,
    height: f32,
    window: &Window,
    cx: &Context<V>,
) -> Stateful<Div> {
    let focused = state.read(cx).focus_handle(cx).is_focused(window);
    let has_value = !state.read(cx).value().is_empty();
    let state_focus = state.clone();
    let state_blur = state.clone();
    let state_clear = state.clone();
    let inner_h = (height - 4.0).max(20.0);
    let icon_sz = if height <= 26.0 { 12.0 } else { 13.0 };

    div()
        .id(id)
        .w_full()
        .h(px(height))
        .px(px(if height <= 26.0 { 8.0 } else { 10.0 }))
        .rounded(px(RADIUS_MD))
        .bg(if focused { c(BG_CARD) } else { c(BG_INPUT) })
        .border_1()
        .border_color(if focused {
            c(BORDER_STRONG)
        } else {
            c(BORDER_SUBTLE)
        })
        .shadow(control_inset_shadow())
        .cursor_text()
        .flex()
        .items_center()
        .gap_1p5()
        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
            if !state_focus.read(cx).focus_handle(cx).is_focused(window) {
                state_focus.update(cx, |st, cx| st.focus(window, cx));
            }
        })
        .on_mouse_down_out(move |_, window, cx| {
            if state_blur.read(cx).focus_handle(cx).is_focused(window) {
                window.blur(cx);
            }
        })
        .child(
            icon(IconName::Search, icon_sz)
                .flex_shrink_0()
                .text_color(c(TEXT_MUTED)),
        )
        .child(
            div().flex_1().min_w_0().child(
                Input::new(state)
                    .h(px(inner_h))
                    .px_0()
                    .text_size(text_caption())
                    .appearance(false),
            ),
        )
        .when(has_value, |d| {
            d.child(
                div()
                    .id(clear_id)
                    .w(px(18.0))
                    .h(px(18.0))
                    .flex_shrink_0()
                    .rounded_full()
                    .cursor_pointer()
                    .hover(|s| s.bg(c(BG_HOVER)).text_color(c(TEXT_PRIMARY)))
                    .flex()
                    .items_center()
                    .justify_center()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(move |_, window, cx| {
                        state_clear.update(cx, |st, cx| {
                            st.set_value("", window, cx);
                            st.focus(window, cx);
                        });
                    })
                    .child(icon(IconName::X, 11.5).text_color(c(TEXT_MUTED))),
            )
        })
}

/// Consistent form field label row (`12px` normal weight for crisp 1x DPI CJK rendering),
/// with an optional right-aligned muted hint (e.g. `"可选"`, `"0–15"`).
fn form_field_label(label: impl Into<SharedString>, hint: Option<&'static str>) -> Div {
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

/// Unified multi-tag chip editor with inline text input and existing-tag dropdown picker,
/// shared by SSH Hosts, SQL Connections, and Quick Vault forms.
#[allow(clippy::too_many_arguments)]
pub fn render_tag_editor<V: 'static>(
    chip_id_prefix: &'static str,
    dropdown_id: &'static str,
    tags: &[String],
    known_tags: Vec<String>,
    input: &Entity<InputState>,
    on_remove: impl Fn(&mut V, String, &mut Context<V>) + Clone + 'static,
    on_pick: impl Fn(&mut V, String, &mut Context<V>) + Clone + 'static,
    cx: &mut Context<V>,
) -> Div {
    let view = cx.entity().downgrade();
    let input_for_focus = input.clone();
    let light = is_light_theme();
    let empty = tags.is_empty();

    let chips = div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_1p5()
        .children(tags.iter().enumerate().map(|(i, tag)| {
            let tag = tag.clone();
            let on_remove = on_remove.clone();
            Button::new((chip_id_prefix, i))
                .xsmall()
                .ghost()
                .rounded(px(RADIUS_SM))
                .bg(c(BG_ACTIVE))
                .when(light, |b| b.border_1().border_color(c(BORDER_SUBTLE)))
                .tooltip(format!("移除标签「{tag}」"))
                .accessibility_label(format!("移除标签「{tag}」"))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .text_size(text_caption())
                        .text_color(c(TEXT_PRIMARY))
                        .child(div().max_w(px(160.0)).truncate().child(tag.clone()))
                        .child(icon(IconName::X, 12.0).text_color(c(TEXT_MUTED))),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    on_remove(this, tag.clone(), cx);
                }))
        }))
        .child(
            div().min_w(px(108.0)).flex_1().child(
                Input::new(input)
                    .h(px(if empty { 32.0 } else { 24.0 }))
                    .px_0()
                    .text_size(text_ui())
                    .appearance(false),
            ),
        );

    let measured = std::rc::Rc::new(std::cell::Cell::new(0.0_f32));
    let probe_slot = std::rc::Rc::clone(&measured);
    form_input_frame(false)
        .relative()
        .when(empty, |d| d.h(px(34.0)))
        .when(!empty, |d| d.min_h(px(34.0)).py_1().pl_1p5())
        .gap_1()
        .cursor_text()
        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
            input_for_focus.update(cx, |state, cx| state.focus(window, cx));
        })
        .child(crate::theme::width_probe(probe_slot))
        .child(chips)
        .when(!known_tags.is_empty(), |d| {
            d.pr_1().child(
                Button::new(dropdown_id)
                    .xsmall()
                    .ghost()
                    .icon(IconName::ChevronDown)
                    .tooltip("选择已有标签")
                    .accessibility_label("选择已有标签")
                    .dropdown_menu_with_anchor(Anchor::TopRight, move |mut menu, _, _| {
                        for tag in &known_tags {
                            let view = view.clone();
                            let tag = tag.clone();
                            let on_pick = on_pick.clone();
                            menu = menu.item(PopupMenuItem::new(tag.clone()).on_click(
                                move |_, _, cx| {
                                    let _ = view.update(cx, |this, cx| {
                                        on_pick(this, tag.clone(), cx);
                                    });
                                },
                            ));
                        }
                        let w = measured.get();
                        let width = px(if w > 1.0 { w } else { 220.0 });
                        menu.min_w(width)
                            .max_w(width)
                            .max_h(px(230.0))
                            .scrollable(true)
                    }),
            )
        })
}

/// Centered top overlay slot for transient floating toasts (zero layout shift;
/// clicks outside the pill pass straight through to the underlying workspace).
pub fn floating_toast_slot(top_offset: f32, toast: impl IntoElement) -> Div {
    div()
        .absolute()
        .top(px(top_offset))
        .left_0()
        .right_0()
        .flex()
        .justify_center()
        .child(toast)
}

/// Compact floating toast pill (`Vibrancy Obsidian / Light Mist`) that flashes briefly for
/// copy/save/status feedback without pushing workspace layouts.
pub fn floating_toast_card(
    id: impl Into<ElementId>,
    message: impl Into<SharedString>,
    is_error: bool,
) -> Stateful<Div> {
    div()
        .id(id)
        .max_w(px(480.0))
        .px_3()
        .py_1p5()
        .rounded(px(RADIUS_LG))
        .bg(c(BG_FLOAT))
        .border_1()
        .border_color(c(if is_error {
            ACCENT_RED_BORDER
        } else {
            BORDER_FLOAT
        }))
        .shadow(popover_shadow())
        .cursor_pointer()
        .flex()
        .items_center()
        .gap_2()
        .child(
            icon(
                if is_error {
                    IconName::CircleAlert
                } else {
                    IconName::Check
                },
                13.0,
            )
            .text_color(c(if is_error { ACCENT_RED } else { ACCENT_GREEN }))
            .flex_shrink_0(),
        )
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_size(text_caption())
                .text_color(c(TEXT_PRIMARY))
                .child(message.into()),
        )
        .when(is_error, |d| {
            d.child(
                icon(IconName::X, 11.5)
                    .text_color(c(TEXT_MUTED))
                    .flex_shrink_0(),
            )
        })
}

/// Truncates `raw` to at most `max_chars` Unicode scalar values (trimmed), appending `…`
/// when truncated. Safe for CJK / multi-byte UTF-8 and shared across previews and prompts.
pub fn truncate_chars_ellipsis(raw: &str, max_chars: usize) -> String {
    let trimmed = raw.trim();
    let mut chars = trimmed.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{}…", head.trim_end())
    } else {
        head
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn badge_tones_map_to_distinct_semantic_foregrounds() {
        assert_eq!(BadgeTone::Amber.fg_token(), ACCENT_AMBER);
        assert_eq!(BadgeTone::Blue.fg_token(), ACCENT_BLUE);
        assert_eq!(BadgeTone::Green.fg_token(), ACCENT_GREEN);
        assert_eq!(BadgeTone::Red.fg_token(), ACCENT_RED);
        assert_eq!(BadgeTone::Neutral.fg_token(), TEXT_SECONDARY);
    }

    #[test]
    fn append_unique_tags_handles_commas_semicolons_hashes_and_dedup() {
        let mut tags = vec!["prod".to_owned()];
        append_unique_tags(&mut tags, " #prod, dev，; #ops； , ");
        assert_eq!(tags, vec!["prod", "dev", "ops"]);
    }
}
