use super::*;
use crate::app_view::AioApp;
use aio_terminal::PromptStyle;
use gpui_component::switch::Switch;

pub(super) const SYMBOL_FONT: &str = "Symbols Nerd Font Mono";

pub fn collect_mono_fonts(cx: &App) -> Vec<(String, String)> {
    let mut fonts = vec![("系统等宽字体".to_owned(), String::new())];
    fonts.extend(
        cx.text_system()
            .all_font_names()
            .into_iter()
            .filter(|name| {
                if name == SYMBOL_FONT {
                    return false;
                }
                let name = name.to_ascii_lowercase();
                [
                    "mono",
                    "consolas",
                    "courier",
                    "menlo",
                    "iosevka",
                    "fixed",
                    "cascadia",
                    "fira code",
                    "source code",
                    "hack",
                    "nerd font",
                ]
                .iter()
                .any(|part| name.contains(part))
            })
            .map(|name| (name.clone(), name)),
    );
    fonts
}

impl TerminalView {
    pub(super) fn font_family(&self) -> String {
        if self.settings.font.is_empty() {
            if cfg!(windows) {
                "Consolas"
            } else if cfg!(target_os = "macos") {
                "Menlo"
            } else {
                "DejaVu Sans Mono"
            }
            .into()
        } else {
            self.settings.font.clone()
        }
    }
}

impl AioApp {
    fn update_terminal_settings(
        &mut self,
        edit: impl FnOnce(&mut TerminalSettings),
        cx: &mut Context<Self>,
    ) {
        edit(&mut self.terminal_prefs);
        self.terminal.update(cx, |term, cx| {
            if self.terminal_prefs.history != term.settings.history {
                term.workspace.apply_settings(&self.terminal_prefs);
            }
            term.settings = self.terminal_prefs.clone();
            cx.notify();
        });
        self.save_ui_prefs();
        cx.notify();
    }

    pub fn terminal_options(&self, cx: &mut Context<Self>) -> AnyElement {
        let prefs = &self.terminal_prefs;
        let view = self.terminal.read(cx);
        let mut profiles = vec![("自动探测".to_owned(), None)];
        profiles.extend(view.profiles.iter().map(|s| (s.label(), Some(s.clone()))));
        let fonts = self.cached_mono_fonts.clone();
        let sizes = (10..=32).map(|size| (format!("{size} px"), size)).collect();
        let history = [1000, 5000, 10000, 20000, 50000, 100000]
            .map(|n| (format!("{n} 行"), n))
            .to_vec();
        let prompt_switcher = crate::ui::segmented_track()
            .children(
                [
                    ("跟随 Shell", PromptStyle::Shell),
                    ("极简模式", PromptStyle::Minimal),
                ]
                .into_iter()
                .map(|(label, style)| {
                    let active = prefs.prompt == style;
                    crate::ui::segmented_item(
                        SharedString::from(format!("terminal-prompt-{style:?}")),
                        active,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.update_terminal_settings(|p| p.prompt = style, cx);
                    }))
                    .child(label)
                }),
            )
            .into_any_element();

        let mono_font = view.font_family();
        let sample = div()
            .flex()
            .items_center()
            .gap_2()
            .rounded(px(RADIUS_MD))
            .bg(c(crate::theme::TERMINAL_BG))
            .text_color(c(crate::theme::TERMINAL_FG))
            .border_1()
            .border_color(c(BORDER_SUBTLE))
            .shadow(crate::ui::control_inset_shadow())
            .px_3p5()
            .py_2p5()
            .font_family(mono_font)
            .text_size(px(prefs.font_size as f32))
            .when(prefs.prompt == PromptStyle::Minimal, |d| {
                d.child(div().text_color(c(TERMINAL_ANSI[4])).child("~/project"))
                    .child(div().text_color(c(TERMINAL_ANSI[2])).child("❯"))
            })
            .when(prefs.prompt == PromptStyle::Shell, |d| {
                d.child(div().text_color(c(TERMINAL_ANSI[2])).child("$"))
            })
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .child("echo '你好，Terminal 0123'"),
            );

        let appearance_card = card(
            "外观与 Shell",
            vec![
                choice_row(
                    "默认 Shell",
                    None,
                    prefs.default_shell.clone(),
                    profiles,
                    |p, v| p.default_shell = v,
                    cx,
                ),
                setting_row("提示符风格", Some("新建终端生效"), prompt_switcher),
                choice_row(
                    "字体",
                    None,
                    prefs.font.clone(),
                    fonts,
                    |p, v| p.font = v,
                    cx,
                ),
                choice_row(
                    "字号",
                    None,
                    prefs.font_size,
                    sizes,
                    |p, v| p.font_size = v,
                    cx,
                ),
                div()
                    .px_4()
                    .py_3()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .text_size(crate::theme::text_micro())
                            .text_color(c(TEXT_MUTED))
                            .child("实时预览"),
                    )
                    .child(sample)
                    .into_any_element(),
            ],
        );

        let behavior_card = card(
            "交互与缓冲",
            vec![
                choice_row(
                    "滚动历史",
                    None,
                    prefs.history,
                    history,
                    |p, v| p.history = v,
                    cx,
                ),
                toggle_row(
                    "选中文字时自动复制",
                    None,
                    prefs.copy_on_select,
                    |p, v| p.copy_on_select = v,
                    cx,
                ),
                toggle_row(
                    "粘贴多行内容前确认",
                    None,
                    prefs.confirm_paste,
                    |p, v| p.confirm_paste = v,
                    cx,
                ),
                toggle_row(
                    "关闭运行中的终端前确认",
                    None,
                    prefs.confirm_close,
                    |p, v| p.confirm_close = v,
                    cx,
                ),
            ],
        );

        div()
            .w_full()
            .max_w(px(780.))
            .mx_auto()
            .px_6()
            .py_6()
            .flex()
            .flex_col()
            .gap_5()
            .child(
                div()
                    .text_size(crate::theme::text_title())
                    .line_height(crate::theme::lh_title())
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(c(TEXT_PRIMARY))
                    .child("终端"),
            )
            .child(appearance_card)
            .child(behavior_card)
            .into_any_element()
    }
}

fn card(title: &'static str, rows: Vec<AnyElement>) -> AnyElement {
    let mut inner = div().flex().flex_col();
    for (idx, row) in rows.into_iter().enumerate() {
        if idx > 0 {
            inner = inner.child(crate::ui::setting_row_divider());
        }
        inner = inner.child(row);
    }
    crate::ui::surface_card()
        .child(
            div()
                .px_4()
                .py_2p5()
                .rounded_t(px(RADIUS_LG - 1.0))
                .border_b_1()
                .border_color(c(BORDER_SUBTLE))
                .text_size(crate::theme::text_caption())
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(c(TEXT_SECONDARY))
                .child(title),
        )
        .child(inner)
        .into_any_element()
}

fn setting_row(
    title: &'static str,
    desc: Option<&'static str>,
    control: AnyElement,
) -> AnyElement {
    let subtitle = desc.map(|d| {
        div()
            .text_size(crate::theme::text_micro())
            .text_color(c(TEXT_MUTED))
            .child(d)
            .into_any_element()
    });
    crate::ui::setting_row(title, subtitle, control).into_any_element()
}

fn choice_row<T: Clone + PartialEq + 'static>(
    label: &'static str,
    desc: Option<&'static str>,
    selected: T,
    choices: Vec<(String, T)>,
    set: fn(&mut TerminalSettings, T),
    cx: &mut Context<AioApp>,
) -> AnyElement {
    let view = cx.entity().downgrade();
    let current = choices
        .iter()
        .find(|(_, v)| v == &selected)
        .map(|(s, _)| s.clone())
        .unwrap_or_else(|| "当前选项不可用，请重新选择".into());
    let control = div()
        .w(px(280.))
        .flex_shrink_0()
        .child(crate::theme::matched_dropdown_menu(
            crate::ui::select_trigger_button(label).child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(crate::theme::text_ui())
                            .text_color(c(TEXT_PRIMARY))
                            .child(current),
                    )
                    .child(
                        icon(IconName::ChevronDown, 14.)
                            .flex_shrink_0()
                            .text_color(c(TEXT_MUTED)),
                    ),
            ),
            true,
            280.,
            move |mut menu, _, _| {
                for (title, value) in &choices {
                    let view = view.clone();
                    let value = value.clone();
                    menu = menu.item(
                        PopupMenuItem::new(title.clone())
                            .checked(value == selected)
                            .on_click(move |_, _, cx| {
                                let _ = view.update(cx, |this, cx| {
                                    this.update_terminal_settings(
                                        |prefs| set(prefs, value.clone()),
                                        cx,
                                    )
                                });
                            }),
                    );
                }
                menu.max_h(px(240.)).scrollable(true)
            },
        ))
        .into_any_element();
    setting_row(label, desc, control)
}

fn toggle_row(
    label: &'static str,
    desc: Option<&'static str>,
    checked: bool,
    set: fn(&mut TerminalSettings, bool),
    cx: &mut Context<AioApp>,
) -> AnyElement {
    let control = div()
        .flex_shrink_0()
        .child(
            Switch::new(label)
                .small()
                .checked(checked)
                .accessibility_label(label)
                .on_change(cx.listener(move |this, enabled: &bool, _, cx| {
                    this.update_terminal_settings(|prefs| set(prefs, *enabled), cx)
                })),
        )
        .into_any_element();
    setting_row(label, desc, control)
}
