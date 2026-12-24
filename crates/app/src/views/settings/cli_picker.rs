use std::ops::Range;

use aio_platform::executables::ExecutableEntry;
use gpui::{
    AppContext, Context, Entity, Focusable, InteractiveElement, IntoElement, KeyDownEvent,
    MouseButton, ParentElement, ScrollStrategy, SharedString, StatefulInteractiveElement, Styled,
    UniformListScrollHandle, Window, div, prelude::FluentBuilder as _, px, uniform_list,
};
use gpui_component::{
    Disableable, Sizable,
    button::{Button, ButtonVariants},
    input::{InputEvent, InputState},
};

use super::path_tooltip;
use crate::{
    app_view::{ActiveModal, AioApp},
    theme::*,
    views::modals::{form_input, modal_shadow},
};

fn hint(text: impl Into<String>) -> gpui::Div {
    div().text_color(c(TEXT_SECONDARY)).child(text.into())
}

pub(super) struct CliPicker {
    filter: Entity<InputState>,
    directory: Option<String>,
    entries: Vec<ExecutableEntry>,
    selected: Option<usize>,
    scroll: UniformListScrollHandle,
    error: Option<String>,
    loading: bool,
    request: u64,
}

impl CliPicker {
    fn selected_file(&self) -> Option<&str> {
        let entry = self.entries.get(self.selected?)?;
        (!entry.is_directory).then_some(entry.path.as_str())
    }

    fn move_selection(&mut self, down: bool, cx: &gpui::App) {
        let visible = self.visible(cx);
        if visible.is_empty() {
            return;
        }
        let current = visible.iter().position(|i| Some(*i) == self.selected);
        let last = visible.len() - 1;
        let next = if down {
            current.map_or(0, |i| (i + 1).min(last))
        } else {
            current.map_or(last, |i| i.saturating_sub(1))
        };
        self.selected = Some(visible[next]);
        self.scroll.scroll_to_item(next, ScrollStrategy::Nearest);
    }

    fn visible(&self, cx: &gpui::App) -> Vec<usize> {
        let filter = self.filter.read(cx).value().trim().to_lowercase();
        self.entries
            .iter()
            .enumerate()
            .filter_map(|(index, entry)| {
                (filter.is_empty() || entry.name.to_lowercase().contains(&filter)).then_some(index)
            })
            .collect()
    }
}

impl AioApp {
    pub(super) fn open_cli_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let directory = self
            .editor
            .displayed_path()
            .and_then(|path| self.editor.env().parent_directory(path));
        let filter =
            cx.new(|cx| InputState::new(window, cx).placeholder("按名称筛选文件夹和可执行文件"));
        cx.subscribe_in(
            &filter,
            window,
            |this, _, event: &InputEvent, window, cx| {
                let Some(picker) = this.editor.picker.as_mut() else {
                    return;
                };
                match event {
                    InputEvent::Change => {
                        picker.selected = None;
                        picker.scroll.scroll_to_item(0, ScrollStrategy::Top);
                        cx.notify();
                    }
                    InputEvent::PressEnter { .. } => {
                        if picker.selected_file().is_some() {
                            this.confirm_cli(cx);
                        } else if let Some(index) = picker.selected {
                            this.select_entry(index, window, cx);
                        } else if let [index] = picker.visible(cx).as_slice() {
                            this.select_entry(*index, window, cx);
                        }
                    }
                    _ => {}
                }
            },
        )
        .detach();
        filter.read(cx).focus_handle(cx).focus(window, cx);
        self.editor.picker = Some(CliPicker {
            filter,
            directory: None,
            entries: Vec::new(),
            selected: None,
            scroll: UniformListScrollHandle::new(),
            error: None,
            loading: false,
            request: 0,
        });
        self.active_modal = Some(ActiveModal::CliPicker);
        self.browse_cli(directory, window, cx);
    }

    fn browse_cli(
        &mut self,
        directory: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let env = self.editor.env();
        let Some(picker) = self.editor.picker.as_mut() else {
            return;
        };
        picker
            .filter
            .update(cx, |input, cx| input.set_value("", window, cx));
        picker.selected = None;
        picker.entries.clear();
        picker.scroll.scroll_to_item(0, ScrollStrategy::Top);
        picker.directory = directory.clone();
        picker.loading = true;
        picker.error = None;
        picker.request += 1;
        let request = picker.request;
        let filter_id = picker.filter.entity_id();
        let runtime = self.service.runtime().clone();
        cx.spawn(async move |this, cx| {
            let result = runtime
                .spawn(async move {
                    let directory = match directory {
                        Some(dir) => dir,
                        None => env.home_directory().await?,
                    };
                    let entries = env.list_executables(&directory).await?;
                    anyhow::Ok((directory, entries))
                })
                .await
                .map_err(anyhow::Error::from)
                .and_then(|r| r);
            let _ = this.update(cx, |this, cx| {
                let current = this.editor.displayed_path().map(str::to_owned);
                let Some(picker) = this.editor.picker.as_mut() else {
                    return;
                };
                if filter_id != picker.filter.entity_id() || request != picker.request {
                    return;
                }
                picker.loading = false;
                match result {
                    Ok((dir, mut entries)) => {
                        picker.directory = Some(dir);
                        if let Some(index) = entries
                            .iter()
                            .position(|e| Some(&e.path) == current.as_ref() && !e.is_directory)
                        {
                            entries[..=index].rotate_right(1);
                        }
                        picker.entries = entries;
                    }
                    Err(err) => picker.error = Some(err.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn select_entry(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(picker) = self.editor.picker.as_mut() else {
            return;
        };
        let Some(entry) = picker.entries.get(index) else {
            return;
        };
        if entry.is_directory {
            let path = entry.path.clone();
            self.browse_cli(Some(path), window, cx);
        } else {
            picker.selected = Some(index);
            cx.notify();
        }
    }

    fn confirm_cli(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self
            .editor
            .picker
            .as_ref()
            .and_then(CliPicker::selected_file)
        else {
            return;
        };
        self.editor.path = Some(path.to_owned());
        self.editor.feedback = None;
        self.close_modal(cx);
    }

    fn cli_row(&self, index: usize, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let picker = self.editor.picker.as_ref()?;
        let entry = picker.entries.get(index)?;
        let selected = picker.selected == Some(index);
        let current = self.editor.displayed_path() == Some(entry.path.as_str());
        let (symbol, tint) = if entry.is_directory {
            (IconName::Folder, ACCENT_BLUE)
        } else {
            (IconName::Terminal, TEXT_SECONDARY)
        };
        Some(
            div()
                .id(("cli-entry", index))
                .w_full()
                .h(px(30.))
                .px_3()
                .cursor_pointer()
                .flex()
                .items_center()
                .gap_2()
                .when(selected, |d| d.bg(c(BG_ACTIVE)))
                .when(!selected, |d| d.hover(|s| s.bg(c(BG_HOVER))))
                .child(icon(symbol, 15.).text_color(c(tint)))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_ellipsis_middle()
                        .child(entry.name.clone()),
                )
                .tooltip(path_tooltip(entry.path.clone()))
                .when(current, |d| d.child(hint("当前路径")))
                .when(entry.is_directory, |d| {
                    d.child(icon(IconName::ChevronRight, 13.).text_color(c(TEXT_MUTED)))
                })
                .when(selected && !entry.is_directory, |d| {
                    d.child(icon(IconName::Check, 15.).text_color(c(ACCENT_BLUE)))
                })
                .on_click(
                    cx.listener(move |this, _, window, cx| this.select_entry(index, window, cx)),
                ),
        )
    }

    pub(crate) fn render_cli_picker(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let picker = self
            .editor
            .picker
            .as_ref()
            .expect("打开文件选择器时已初始化目录");
        let env = self.editor.env();
        let parent = picker
            .directory
            .as_deref()
            .and_then(|path| env.parent_directory(path));
        let visible = picker.visible(cx);
        let directory = picker
            .directory
            .clone()
            .unwrap_or_else(|| "用户目录".into());
        let toolbar = div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                Button::new("cli-home")
                    .small()
                    .ghost()
                    .icon(IconName::House)
                    .accessibility_label("用户目录")
                    .tooltip("用户目录")
                    .on_click(cx.listener(|this, _, window, cx| this.browse_cli(None, window, cx))),
            )
            .child(
                Button::new("cli-up")
                    .small()
                    .ghost()
                    .icon(IconName::ArrowUp)
                    .accessibility_label("上一级目录")
                    .tooltip("上一级目录")
                    .disabled(parent.is_none())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.browse_cli(parent.clone(), window, cx)
                    })),
            )
            .child(
                div()
                    .id("cli-directory")
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .text_ellipsis_middle()
                    .child(directory.clone())
                    .tooltip(path_tooltip(directory)),
            );
        let list = div()
            .w_full()
            .h(px(210.))
            .rounded_md()
            .border_1()
            .border_color(c(BORDER_SUBTLE))
            .bg(c(BG_CANVAS))
            .overflow_hidden()
            .flex()
            .items_center()
            .justify_center()
            .when(visible.is_empty(), |d| {
                if let Some(error) = picker.error.clone() {
                    d.child(div().px_4().text_color(c(ACCENT_RED)).child(error))
                } else {
                    d.child(hint(if picker.loading {
                        "正在读取…"
                    } else {
                        "未找到匹配的文件夹或可执行文件"
                    }))
                }
            })
            .when(!visible.is_empty(), |d| {
                d.child(
                    uniform_list(
                        SharedString::from(format!("cli-list-{}", picker.request)),
                        visible.len(),
                        cx.processor(move |this, range: Range<usize>, _, cx| {
                            range
                                .filter_map(|row| this.cli_row(*visible.get(row)?, cx))
                                .collect()
                        }),
                    )
                    .track_scroll(&picker.scroll)
                    .size_full(),
                )
            });
        div()
            .w(px(ModalSize::Md.width_px()))
            .max_w_full()
            .rounded_xl()
            .bg(c(BG_PANEL))
            .border_1()
            .border_color(c(BORDER_STRONG))
            .shadow(modal_shadow())
            .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
            .text_color(c(TEXT_PRIMARY))
            .flex()
            .flex_col()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                match event.keystroke.key.as_str() {
                    "escape" => this.close_modal(cx),
                    "down" | "up" => {
                        if let Some(picker) = this.editor.picker.as_mut() {
                            picker.move_selection(event.keystroke.key == "down", cx);
                            cx.notify();
                        }
                    }
                    _ => return,
                }
                cx.stop_propagation();
            }))
            .child(self.render_modal_header(
                "选择 CLI 可执行文件",
                Some(format!("{}  ·  {}", self.editor.kind.name(), env.label())),
                "close-cli",
                cx,
            ))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .px_5()
                    .py_3()
                    .gap_2p5()
                    .child(toolbar)
                    .child(form_input(&picker.filter, false))
                    .child(list),
            )
            .child(
                div()
                    .px_5()
                    .py_3()
                    .border_t_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        hint(
                            picker
                                .selected_file()
                                .unwrap_or("选好文件后，点击「保存更改」生效"),
                        )
                        .min_w_0()
                        .truncate()
                        .text_ellipsis_middle()
                        .flex_1(),
                    )
                    .child(
                        action_button("cancel-cli")
                            .label("取消")
                            .on_click(cx.listener(|this, _, _, cx| this.close_modal(cx))),
                    )
                    .child(
                        action_button("choose-cli")
                            .primary()
                            .disabled(picker.selected_file().is_none())
                            .label("选择文件")
                            .on_click(cx.listener(|this, _, _, cx| this.confirm_cli(cx))),
                    ),
            )
    }
}
