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
        let mono_font = view.font_family();
        let sample = div()
            .flex()
            .items_center()
            .gap_2()
            .rounded_md()
            .bg(c(BG_CANVAS))
            .border_1()
            .border_color(c(BORDER_SUBTLE))
            .px_3p5()
            .py_2p5()
            .font_family(mono_font.clone())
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

        let appearance_card = card(
            "外观与 Shell",
            vec![
                choice_row(
                    "默认 Shell",
                    "新建本地终端时默认启动的命令行程序",
                    prefs.default_shell.clone(),
                    profiles,
                    |p, v| p.default_shell = v,
                    cx,
                ),
                choice_row(
                    "提示符风格",
                    "默认保留 Shell 原生主题；极简模式仅显示目录与箭头（新建终端生效）",
                    prefs.prompt,
                    prompts,
                    |p, v| p.prompt = v,
                    cx,
                ),
                choice_row(
                    "字体",
                    "终端画布渲染使用的等宽字体",
                    prefs.font.clone(),
                    fonts,
                    |p, v| p.font = v,
                    cx,
                ),
                choice_row(
                    "字号",
                    "支持在终端内按 Ctrl + 滚轮临时缩放",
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
                            .text_size(px(11.5))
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
                    "单个终端会话最多保留的历史输出行数",
                    prefs.history,
                    history,
                    |p, v| p.history = v,
                    cx,
                ),
                toggle_row(
                    "选中文字时自动复制",
                    "鼠标拖选终端输出后自动写入系统剪贴板",
                    prefs.copy_on_select,
                    |p, v| p.copy_on_select = v,
                    cx,
                ),
                toggle_row(
                    "粘贴多行内容前确认",
                    "粘贴包含换行符的文本时弹出确认，防止误执行命令",
                    prefs.confirm_paste,
                    |p, v| p.confirm_paste = v,
                    cx,
                ),
                toggle_row(
                    "关闭运行中的终端前确认",
                    "存在活跃进程时关闭标签或分屏前弹出确认",
                    prefs.confirm_close,
                    |p, v| p.confirm_close = v,
                    cx,
                ),
            ],
        );

        let shortcuts = [
            ("Ctrl + Shift + C / V", "复制与粘贴"),
            ("Ctrl + Shift + F", "在当前终端搜索"),
            ("Ctrl + 滚轮", "放大 / 缩小字号"),
            ("Ctrl + Shift + D / E", "左右 / 上下分屏"),
            ("Alt + 方向键", "在分屏面板间切换"),
            ("Ctrl + Tab", "切换终端标签"),
        ];
        let shortcut_card = card(
            "常用快捷键",
            shortcuts
                .into_iter()
                .map(|(keys, desc)| {
                    div()
                        .px_4()
                        .py_2p5()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_4()
                        .child(div().text_size(px(12.5)).text_color(c(TEXT_SECONDARY)).child(desc))
                        .child(
                            div()
                                .px_2()
                                .py(px(2.))
                                .rounded_sm()
                                .bg(c(BG_INPUT))
                                .border_1()
                                .border_color(c(BORDER_SUBTLE))
                                .font_family(mono_font.clone())
                                .text_size(px(11.))
                                .text_color(c(TEXT_PRIMARY))
                                .child(keys),
                        )
                        .into_any_element()
                })
                .collect(),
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
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_lg()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(TEXT_PRIMARY))
                            .child("终端"),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(c(TEXT_SECONDARY))
                            .child("更改即时保存，终端工作区与底部终端面板共用配置。"),
                    ),
            )
            .child(appearance_card)
            .child(behavior_card)
            .child(shortcut_card)
            .into_any_element()
    }
}

fn card(title: &'static str, rows: Vec<AnyElement>) -> AnyElement {
    let mut inner = div().flex().flex_col();
    for (idx, row) in rows.into_iter().enumerate() {
        inner = inner.child(
            div()
                .when(idx > 0, |d| d.border_t_1().border_color(c(BORDER_SUBTLE)))
                .child(row),
        );
    }
    div()
        .w_full()
        .rounded_xl()
        .bg(c(BG_PANEL))
        .border_1()
        .border_color(c(BORDER_SUBTLE))
        .overflow_hidden()
        .flex()
        .flex_col()
        .child(
            div()
                .px_4()
                .py_2p5()
                .border_b_1()
                .border_color(c(BORDER_SUBTLE))
                .text_size(px(12.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(c(TEXT_PRIMARY))
                .child(title),
        )
        .child(inner)
        .into_any_element()
}

fn setting_row(title: &'static str, desc: &'static str, control: AnyElement) -> AnyElement {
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
                        .text_size(px(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(c(TEXT_PRIMARY))
                        .child(title),
                )
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(c(TEXT_MUTED))
                        .child(desc),
                ),
        )
        .child(control)
        .into_any_element()
}

fn choice_row<T: Clone + PartialEq + 'static>(
    label: &'static str,
    desc: &'static str,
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
        .w(px(260.))
        .flex_shrink_0()
        .child(crate::theme::matched_dropdown_menu(
            Button::new(label)
                .small()
                .outline()
                .w_full()
                .px_3()
                .h(px(32.))
                .bg(c(BG_INPUT))
                .border_color(c(BORDER_SUBTLE))
                .child(
                    div()
                        .flex()
                        .flex_1()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(div().min_w_0().truncate().child(current))
                        .child(icon(IconName::ChevronDown, 14.)),
                ),
            true,
            260.,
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
    desc: &'static str,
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
