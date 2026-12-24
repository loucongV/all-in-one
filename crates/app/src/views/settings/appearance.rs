use aio_workbench::UiThemeMode;
use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{
    Disableable, Sizable,
    button::{Button, ButtonVariants},
};

use super::{row_divider, setting_row};
use crate::app_view::AioApp;
use crate::theme::{
    ACCENT_BLUE, BG_CARD, BG_PANEL, BORDER_STRONG, BORDER_SUBTLE, IconName, RADIUS_SM,
    TEXT_MUTED, TEXT_ON_PRIMARY, TEXT_PRIMARY, UI_FONT_SIZE_DEFAULT, UI_FONT_SIZE_MAX,
    UI_FONT_SIZE_MIN, c, fs, icon, text_caption, text_ui,
};

struct ThemeSwatchPalette {
    id: &'static str,
    mode: UiThemeMode,
    title: &'static str,
    tag: &'static str,
    bg: u32,
    side: u32,
    card: u32,
    border: u32,
    cta: u32,
    cta_fg: u32,
    accent: u32,
    ink: u32,
    muted: u32,
}

const DARK_SWATCH: ThemeSwatchPalette = ThemeSwatchPalette {
    id: "theme-swatch-dark",
    mode: UiThemeMode::Dark,
    title: "深色",
    tag: "Graphite Dark",
    bg: 0x111215,
    side: 0x16171B,
    card: 0x1E2026,
    border: 0x2A2D36,
    cta: 0xE8EAF0,
    cta_fg: 0x131417,
    accent: 0x5EC293,
    ink: 0xECEEF2,
    muted: 0x69707E,
};

const LIGHT_SWATCH: ThemeSwatchPalette = ThemeSwatchPalette {
    id: "theme-swatch-light",
    mode: UiThemeMode::Light,
    title: "亮色",
    tag: "Pure Light",
    bg: 0xFFFFFF,
    side: 0xF7F7F8,
    card: 0xFFFFFF,
    border: 0xE4E4E7,
    cta: 0x0D0D0D,
    cta_fg: 0xFFFFFF,
    accent: 0x10A37F,
    ink: 0x0D0D0D,
    muted: 0x6B6B76,
};

fn render_theme_card(
    palette: &ThemeSwatchPalette,
    active: bool,
    cx: &mut Context<AioApp>,
) -> impl IntoElement + use<> {
    let target = palette.mode;
    div()
        .id(palette.id)
        .flex_1()
        .min_w_0()
        .p_3()
        .rounded_xl()
        .cursor_pointer()
        .bg(if active { c(BG_CARD) } else { c(BG_PANEL) })
        .border_1()
        .border_color(if active {
            c(ACCENT_BLUE)
        } else {
            c(BORDER_SUBTLE)
        })
        .hover(|s| {
            s.border_color(if active {
                c(ACCENT_BLUE)
            } else {
                c(BORDER_STRONG)
            })
        })
        .flex()
        .flex_col()
        .gap_2p5()
        .on_click(cx.listener(move |this, _, _, cx| {
            this.set_theme_mode(target, cx);
        }))
        .child(
            // Mini interactive UI swatch preview (always renders true palette colors)
            div()
                .w_full()
                .h(px(88.))
                .rounded_lg()
                .overflow_hidden()
                .bg(c(palette.bg))
                .border_1()
                .border_color(c(palette.border))
                .flex()
                .child(
                    // Mini sidebar
                    div()
                        .w(px(64.))
                        .h_full()
                        .bg(c(palette.side))
                        .border_r_1()
                        .border_color(c(palette.border))
                        .p_2()
                        .flex()
                        .flex_col()
                        .gap_1p5()
                        .child(
                            div()
                                .w_full()
                                .h(px(14.))
                                .rounded_sm()
                                .bg(c(palette.cta))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(
                                    div()
                                        .w(px(24.))
                                        .h(px(3.))
                                        .rounded_full()
                                        .bg(c(palette.cta_fg)),
                                ),
                        )
                        .child(
                            div()
                                .w(px(36.))
                                .h(px(4.))
                                .rounded_full()
                                .bg(c(palette.ink)),
                        )
                        .child(
                            div()
                                .w(px(28.))
                                .h(px(4.))
                                .rounded_full()
                                .bg(c(palette.muted)),
                        )
                        .child(
                            div()
                                .w(px(32.))
                                .h(px(4.))
                                .rounded_full()
                                .bg(c(palette.muted)),
                        ),
                )
                .child(
                    // Mini stage + elevated card
                    div()
                        .flex_1()
                        .min_w_0()
                        .p_2p5()
                        .flex()
                        .flex_col()
                        .justify_between()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .child(
                                    div()
                                        .size(px(6.))
                                        .rounded_full()
                                        .bg(c(palette.accent)),
                                )
                                .child(
                                    div()
                                        .w(px(56.))
                                        .h(px(5.))
                                        .rounded_full()
                                        .bg(c(palette.ink)),
                                ),
                        )
                        .child(
                            div()
                                .w_full()
                                .p_2()
                                .rounded_md()
                                .bg(c(palette.card))
                                .border_1()
                                .border_color(c(palette.border))
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(
                                    div()
                                        .w(px(74.))
                                        .h(px(4.))
                                        .rounded_full()
                                        .bg(c(palette.ink)),
                                )
                                .child(
                                    div()
                                        .w(px(48.))
                                        .h(px(4.))
                                        .rounded_full()
                                        .bg(c(palette.muted)),
                                ),
                        ),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .child(
                            div()
                                .text_size(fs(13.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(c(TEXT_PRIMARY))
                                .child(palette.title),
                        )
                        .child(
                            div()
                                .font_family("JetBrains Mono")
                                .text_size(fs(10.5))
                                .text_color(c(TEXT_MUTED))
                                .child(palette.tag),
                        ),
                )
                .when(active, |d| {
                    d.child(
                        div()
                            .size(px(18.))
                            .rounded_full()
                            .bg(c(ACCENT_BLUE))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon(IconName::Check, 12.).text_color(c(TEXT_ON_PRIMARY))),
                    )
                }),
        )
}

impl AioApp {
    pub(super) fn render_appearance_settings_page(&self, cx: &mut Context<Self>) -> AnyElement {
        let effective = self.effective_ui_font_size(cx);
        let is_auto = self.ui_font_size.is_none();
        let pct = ((f32::from(effective) / f32::from(UI_FONT_SIZE_DEFAULT)) * 100.0).round() as u32;
        let presets: &[(Option<u8>, &str)] = &[
            (None, "自动"),
            (Some(15), "紧凑"),
            (Some(16), "标准"),
            (Some(17), "舒适"),
            (Some(18), "大号"),
        ];

        let preset_switcher = crate::ui::segmented_track().children(
            presets.iter().enumerate().map(|(i, (target, label))| {
                let selected = match target {
                    None => is_auto,
                    Some(v) => !is_auto && *v == effective,
                };
                let value = *target;
                crate::ui::segmented_item(
                    SharedString::from(format!("ui-font-preset-{i}")),
                    selected,
                )
                .h(px(26.))
                .px_3()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.set_ui_font_size(value, cx);
                }))
                .child(*label)
            }),
        );

        let stepper = div()
            .flex()
            .items_center()
            .gap_2()
            .when(!is_auto, |row| {
                row.child(
                    Button::new("ui-font-reset")
                        .xsmall()
                        .ghost()
                        .label("恢复自动")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.set_ui_font_size(None, cx);
                        })),
                )
            })
            .child(
                crate::ui::segmented_track()
                    .child(
                        Button::new("ui-font-dec")
                            .xsmall()
                            .ghost()
                            .h(px(24.))
                            .w(px(26.))
                            .disabled(effective <= UI_FONT_SIZE_MIN)
                            .icon(IconName::Minus)
                            .tooltip(if cfg!(target_os = "macos") {
                                "缩小字号 (⌘-)"
                            } else {
                                "缩小字号 (Ctrl+-)"
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.step_ui_font_size(-1, cx);
                            })),
                    )
                    .child(
                        div()
                            .min_w(px(78.))
                            .px_2()
                            .h(px(24.))
                            .rounded(px(RADIUS_SM + 1.0))
                            .bg(c(BG_CARD))
                            .shadow(crate::ui::tactile_shadow())
                            .flex()
                            .items_center()
                            .justify_center()
                            .font_family("JetBrains Mono")
                            .text_size(text_caption())
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(c(TEXT_PRIMARY))
                            .child(format!("{effective}px · {pct}%")),
                    )
                    .child(
                        Button::new("ui-font-inc")
                            .xsmall()
                            .ghost()
                            .h(px(24.))
                            .w(px(26.))
                            .disabled(effective >= UI_FONT_SIZE_MAX)
                            .icon(IconName::Plus)
                            .tooltip(if cfg!(target_os = "macos") {
                                "放大字号 (⌘=)"
                            } else {
                                "放大字号 (Ctrl+=)"
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.step_ui_font_size(1, cx);
                            })),
                    ),
            );

        let cur_theme = self.theme_mode;
        let cur_render_mode = cx.text_rendering_mode();
        let is_grayscale = cur_render_mode == gpui::TextRenderingMode::Grayscale;
        let render_switcher = crate::ui::segmented_track()
            .child(
                crate::ui::segmented_item("text-render-grayscale", is_grayscale)
                    .h(px(26.))
                    .px_3()
                    .on_click(cx.listener(|_, _, _, cx| {
                        cx.set_text_rendering_mode(gpui::TextRenderingMode::Grayscale);
                        cx.refresh_windows();
                    }))
                    .child("灰度平滑"),
            )
            .child(
                crate::ui::segmented_item("text-render-subpixel", !is_grayscale)
                    .h(px(26.))
                    .px_3()
                    .on_click(cx.listener(|_, _, _, cx| {
                        cx.set_text_rendering_mode(gpui::TextRenderingMode::Subpixel);
                        cx.refresh_windows();
                    }))
                    .child(if cfg!(target_os = "windows") {
                        "ClearType"
                    } else {
                        "次像素平滑"
                    }),
            );

        div()
            .w_full()
            .max_w(px(760.))
            .mx_auto()
            .px_6()
            .py_6()
            .flex()
            .flex_col()
            .gap_5()
            .child(
                div()
                    .text_lg()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(c(TEXT_PRIMARY))
                    .child("外观"),
            )
            .child(
                crate::ui::surface_card()
                    .p_4()
                    .gap_3()
                    .child(
                        div()
                            .text_size(text_ui())
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(TEXT_PRIMARY))
                            .child("界面主题"),
                    )
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .gap_3()
                            .child(render_theme_card(
                                &DARK_SWATCH,
                                cur_theme == UiThemeMode::Dark,
                                cx,
                            ))
                            .child(render_theme_card(
                                &LIGHT_SWATCH,
                                cur_theme == UiThemeMode::Light,
                                cx,
                            )),
                    ),
            )
            .child(
                crate::ui::surface_card()
                    .child(setting_row("字号预设", None, preset_switcher))
                    .child(row_divider())
                    .child(setting_row("精细调节", None, stepper))
                    .child(row_divider())
                    .child(setting_row("文字抗锯齿", None, render_switcher)),
            )
            .into_any_element()
    }
}
