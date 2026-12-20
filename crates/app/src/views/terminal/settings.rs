use super::*;
use crate::app_view::AioApp;
use aio_terminal::PromptStyle;
use gpui_component::switch::Switch;

pub(super) const SYMBOL_FONT: &str = "Symbols Nerd Font Mono";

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
        let sizes = (10..=32).map(|size| (format!("{size} px"), size)).collect();
        let history = [1000, 5000, 10000, 20000, 50000, 100000]
            .map(|n| (format!("{n} 行"), n))
            .to_vec();
        let prompts = vec![
            ("跟随 Shell".into(), PromptStyle::Shell),
            ("极简模式".into(), PromptStyle::Minimal),
        ];
        let sample = div()
            .flex()
            .items_center()
            .gap_2()
            .rounded_md()
            .bg(c(BG_PANEL))
            .border_1()
            .border_color(c(BORDER_SUBTLE))
            .px_4()
            .py_3()
            .font_family(view.font_family())
            .text_size(px(prefs.font_size as f32))
            .when(prefs.prompt == PromptStyle::Minimal, |d| {
                d.child(div().text_color(c(TERMINAL_ANSI[4])).child("~/project"))
                    .child(div().text_color(c(TERMINAL_ANSI[2])).child("❯"))
            })
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .child("echo '你好，Terminal 0123'"),
            );
        let hint = |text: &'static str| div().text_color(c(TEXT_SECONDARY)).child(text);
        div()
            .w_full()
            .max_w(px(836.))
            .flex()
            .flex_col()
            .gap_4()
            .p_6()
            .child(div().text_xl().font_weight(FontWeight::SEMIBOLD).child("终端"))
            .child(hint("更改即时保存。独立工作区和 Agent 底部面板共用终端与偏好设置。"))
            .child(choice("默认 Shell", prefs.default_shell.clone(), profiles, |p, v| p.default_shell = v, cx))
            .child(choice("提示符", prefs.prompt, prompts, |p, v| p.prompt = v, cx))
            .child(hint("默认保留 Shell 主题。极简模式只显示目录和箭头。更改后新建终端生效。"))
            .child(choice("字体", prefs.font.clone(), fonts, |p, v| p.font = v, cx))
            .child(choice("字号", prefs.font_size, sizes, |p, v| p.font_size = v, cx))
            .child(sample)
            .child(choice("滚动历史", prefs.history, history, |p, v| p.history = v, cx))
            .child(div().my_1().border_t_1().border_color(c(BORDER_SUBTLE)))
            .child(toggle("选中文字时自动复制", prefs.copy_on_select, |p, v| p.copy_on_select = v, cx))
            .child(toggle("粘贴多行内容前确认", prefs.confirm_paste, |p, v| p.confirm_paste = v, cx))
            .child(toggle("关闭运行中的终端前确认", prefs.confirm_close, |p, v| p.confirm_close = v, cx))
            .child(div().my_1().border_t_1().border_color(c(BORDER_SUBTLE)))
            .child(hint("Ctrl+Shift+C / V  复制与粘贴    ·    Ctrl+Shift+F  搜索    ·    Ctrl+滚轮  缩放"))
            .child(hint("Ctrl+Shift+D / E  左右与上下分屏    ·    Alt+方向键  切换面板    ·    Ctrl+Tab  切换标签"))
            .into_any_element()
    }
}

fn choice<T: Clone + PartialEq + 'static>(
    label: &'static str,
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
    div()
        .flex()
        .items_center()
        .gap_3()
        .child(div().w(px(96.)).child(label))
        .child(
            div().flex_1().min_w_0().child(
                crate::theme::matched_dropdown_menu(
                    Button::new(label)
                        .small()
                        .outline()
                        .w_full()
                        .px_3()
                        .h(px(34.))
                        .bg(c(BG_INPUT))
                        .border_color(c(BORDER_SUBTLE))
                        .child(
                            div()
                                .flex()
                                .flex_1()
                                .items_center()
                                .justify_between()
                                .child(current)
                                .child(icon(IconName::ChevronDown, 14.)),
                        ),
                    true,
                    220.,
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
                ),
            ),
        )
        .into_any_element()
}

fn toggle(
    label: &'static str,
    checked: bool,
    set: fn(&mut TerminalSettings, bool),
    cx: &mut Context<AioApp>,
) -> AnyElement {
    div()
        .flex()
        .items_center()
        .justify_between()
        .child(label)
        .child(
            Switch::new(label)
                .small()
                .checked(checked)
                .accessibility_label(label)
                .on_change(cx.listener(move |this, enabled: &bool, _, cx| {
                    this.update_terminal_settings(|prefs| set(prefs, *enabled), cx)
                })),
        )
        .into_any_element()
}
