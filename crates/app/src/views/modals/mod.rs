mod diagnostics;
mod palette;
mod project;
mod session;

use gpui::{
    BoxShadow, Context, Div, Entity, InteractiveElement, IntoElement, MouseButton, ParentElement,
    ScrollHandle, Stateful, StatefulInteractiveElement, Styled, StyledImage as _, div, hsla, point,
    prelude::FluentBuilder as _, px,
};
use gpui_component::input::{Input, InputState};
use gpui_component::Sizable as _;

use crate::app_view::{ActiveModal, AioApp, ModalErrorField};
use crate::theme::{
    ACCENT_BLUE, ACCENT_RED, BG_CANVAS, BG_CARD, BG_HOVER, BG_INPUT, BG_PANEL, BORDER_STRONG,
    BORDER_SUBTLE, IconName, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, c, fs, icon, tip,
};

impl AioApp {
    pub fn render_active_modal(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(modal) = self.active_modal.clone() else {
            return div().into_any_element();
        };

        let body = match modal {
            ActiveModal::SessionAction { sid, dialog } => self
                .render_command_dialog(sid, dialog, cx)
                .into_any_element(),
            ActiveModal::CliPicker => self.render_cli_picker(cx).into_any_element(),
            ActiveModal::AddProject => self.render_add_project_modal(cx).into_any_element(),
            ActiveModal::NewSession { project_id } => self
                .render_new_session_modal(&project_id, cx)
                .into_any_element(),
            ActiveModal::ImportNative { project_id } => self
                .render_import_native_modal(&project_id, cx)
                .into_any_element(),
            ActiveModal::CommandPalette => {
                self.render_command_palette_modal(cx).into_any_element()
            }
            ActiveModal::Shortcuts => self.render_shortcuts_modal(cx).into_any_element(),
            ActiveModal::Usage => self.render_usage_modal(cx).into_any_element(),
            ActiveModal::Mcp => self.render_mcp_modal(cx).into_any_element(),
            ActiveModal::AttachImage => self.render_attach_image_modal(cx).into_any_element(),
            ActiveModal::ImagePreview {
                host_path,
                title,
                display_path,
                zoom_percent,
            } => self
                .render_image_preview_modal(host_path, title, display_path, zoom_percent, cx)
                .into_any_element(),
            ActiveModal::RenameProject { .. } => self
                .render_rename_modal("重命名项目", "项目名称", cx)
                .into_any_element(),
            ActiveModal::RenameSession { .. } => self
                .render_rename_modal("重命名会话", "会话标题", cx)
                .into_any_element(),
            ActiveModal::ConfirmDeleteProject { project_id } => self
                .render_confirm_delete_project_modal(&project_id, cx)
                .into_any_element(),
            ActiveModal::ConfirmDeleteSession {
                session_id,
                has_worktree,
            } => self
                .render_confirm_delete_session_modal(&session_id, has_worktree, cx)
                .into_any_element(),
        };

        modal_backdrop("aio-modal-backdrop")
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| {
                this.close_modal(cx);
            }))
            .child(body)
            .into_any_element()
    }

    fn render_image_preview_modal(
        &self,
        host_path: std::path::PathBuf,
        title: String,
        display_path: String,
        zoom_percent: u16,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let copy_path = display_path.clone();
        let scale = f32::from(zoom_percent) / 100.0;

        div()
            .id("aio-image-preview-modal")
            .w(gpui::relative(0.88))
            .h(gpui::relative(0.86))
            .max_w(px(1240.0))
            .max_h(px(860.0))
            .rounded_xl()
            .bg(c(BG_PANEL))
            .border_1()
            .border_color(c(BORDER_STRONG))
            .shadow(modal_shadow())
            .overflow_hidden()
            .flex()
            .flex_col()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            // Header bar: title + path | zoom controls + copy path + close
            .child(
                div()
                    .h(px(46.0))
                    .px_4()
                    .flex_shrink_0()
                    .border_b_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_baseline()
                            .gap_2()
                            .overflow_hidden()
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(fs(13.0))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(c(TEXT_PRIMARY))
                                    .child(title),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(fs(11.0))
                                    .text_color(c(TEXT_MUTED))
                                    .child(display_path),
                            ),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .child(
                                div()
                                    .id("img-preview-zoom-out")
                                    .w(px(26.0))
                                    .h(px(26.0))
                                    .rounded_md()
                                    .bg(c(BG_CARD))
                                    .border_1()
                                    .border_color(c(BORDER_SUBTLE))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(c(BG_HOVER)))
                                    .tooltip(tip("缩小 (-)"))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.adjust_image_preview_zoom(-25, false, cx);
                                    }))
                                    .child(
                                        icon(IconName::Minus, 12.5).text_color(c(TEXT_SECONDARY)),
                                    ),
                            )
                            .child(
                                div()
                                    .id("img-preview-zoom-reset")
                                    .h(px(26.0))
                                    .px_2()
                                    .rounded_md()
                                    .bg(c(BG_CARD))
                                    .border_1()
                                    .border_color(c(BORDER_SUBTLE))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(c(BG_HOVER)))
                                    .tooltip(tip("重置为适应窗口 (0)"))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(fs(11.0))
                                    .text_color(if zoom_percent == 100 {
                                        c(TEXT_SECONDARY)
                                    } else {
                                        c(ACCENT_BLUE)
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.adjust_image_preview_zoom(0, true, cx);
                                    }))
                                    .child(format!("{zoom_percent}%")),
                            )
                            .child(
                                div()
                                    .id("img-preview-zoom-in")
                                    .w(px(26.0))
                                    .h(px(26.0))
                                    .rounded_md()
                                    .bg(c(BG_CARD))
                                    .border_1()
                                    .border_color(c(BORDER_SUBTLE))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(c(BG_HOVER)))
                                    .tooltip(tip("放大 (+)"))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.adjust_image_preview_zoom(25, false, cx);
                                    }))
                                    .child(
                                        icon(IconName::Plus, 12.5).text_color(c(TEXT_SECONDARY)),
                                    ),
                            )
                            .child(
                                div()
                                    .id("img-preview-copy-path")
                                    .h(px(26.0))
                                    .px_2()
                                    .rounded_md()
                                    .bg(c(BG_CARD))
                                    .border_1()
                                    .border_color(c(BORDER_SUBTLE))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(c(BG_HOVER)))
                                    .tooltip(tip("复制图片路径"))
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .text_size(fs(11.0))
                                    .text_color(c(TEXT_SECONDARY))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                                            copy_path.clone(),
                                        ));
                                        this.show_toast("已复制图片路径", cx);
                                    }))
                                    .child(icon(IconName::Copy, 11.5).text_color(c(TEXT_SECONDARY)))
                                    .child("复制路径"),
                            )
                            .child(
                                div()
                                    .id("img-preview-close")
                                    .w(px(26.0))
                                    .h(px(26.0))
                                    .rounded_md()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(c(BG_HOVER)))
                                    .tooltip(tip("关闭预览 (Esc)"))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.close_modal(cx);
                                    }))
                                    .child(icon(IconName::X, 14.0).text_color(c(TEXT_SECONDARY))),
                            ),
                    ),
            )
            // Scrollable dark image stage
            .child(
                div()
                    .id("aio-image-preview-stage")
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .bg(c(BG_CANVAS))
                    .overflow_scroll()
                    .p_5()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(if zoom_percent == 100 {
                        gpui::img(host_path)
                            .object_fit(gpui::ObjectFit::Contain)
                            .max_w_full()
                            .max_h_full()
                            .rounded_md()
                            .into_any_element()
                    } else {
                        gpui::img(host_path)
                            .object_fit(gpui::ObjectFit::Contain)
                            .w(px(860.0 * scale))
                            .h(px(620.0 * scale))
                            .rounded_md()
                            .into_any_element()
                    }),
            )
    }

    pub(super) fn render_modal_header(
        &self,
        title: &'static str,
        subtitle: Option<String>,
        close_id: &'static str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        div()
            .px_5()
            .py_4()
            .border_b_1()
            .border_color(c(BORDER_SUBTLE))
            .flex()
            .items_start()
            .justify_between()
            .gap_3()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .min_w_0()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(c(TEXT_PRIMARY))
                            .child(title),
                    )
                    .when_some(subtitle, |d, sub| {
                        d.child(
                            div()
                                .text_size(crate::theme::fs(11.0))
                                .text_color(c(TEXT_MUTED))
                                .truncate()
                                .child(sub),
                        )
                    }),
            )
            .child(
                div()
                    .id(close_id)
                    .w(px(26.0))
                    .h(px(26.0))
                    .rounded_md()
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(|s| s.bg(c(BG_HOVER)))
                    .on_click(cx.listener(|this, _, _, cx| this.close_modal(cx)))
                    .child(icon(IconName::X, 14.0).text_color(c(TEXT_MUTED))),
            )
    }

    pub(super) fn field_error(&self, field: ModalErrorField) -> Option<String> {
        self.modal_error
            .as_ref()
            .filter(|e| e.field == field)
            .map(|e| e.message.clone())
    }

}

pub(in crate::views) fn form_input_frame(has_error: bool) -> gpui::Div {
    div()
        .w_full()
        .px_2p5()
        .rounded_md()
        .bg(c(BG_INPUT))
        .border_1()
        .border_color(if has_error {
            c(ACCENT_RED)
        } else {
            c(BORDER_SUBTLE)
        })
        .hover(|s| {
            s.border_color(if has_error {
                c(ACCENT_RED)
            } else {
                c(BORDER_STRONG)
            })
        })
        .flex()
        .items_center()
}

pub(in crate::views) fn form_input(state: &Entity<InputState>, has_error: bool) -> impl IntoElement {
    form_input_frame(has_error)
        .h(px(34.0))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(Input::new(state).small().appearance(false)),
        )
}

pub(super) fn field_label(label: &'static str, hint: Option<&'static str>, required: bool) -> impl IntoElement {
    field_label_with_error(label, hint, required, None)
}

pub(super) fn field_label_with_error(
    label: &'static str,
    hint: Option<&'static str>,
    required: bool,
    error: Option<String>,
) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap_2()
        .child(
            div()
                .flex()
                .items_center()
                .gap_1()
                .text_xs()
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(c(TEXT_SECONDARY))
                .child(label)
                .when(required, |d| {
                    d.child(div().text_color(c(ACCENT_RED)).child("*"))
                }),
        )
        .when_some(error, |d, err| {
            d.child(
                div()
                    .text_size(crate::theme::fs(11.0))
                    .text_color(c(ACCENT_RED))
                    .child(err),
            )
        })
        .when_some(hint, |d, h| {
            d.child(div().text_size(crate::theme::fs(11.0)).text_color(c(TEXT_MUTED)).child(h))
        })
}

pub(super) fn inline_error(err: Option<String>) -> impl IntoElement {
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .items_center()
        .gap_1p5()
        .when_some(err, |d, msg| {
            d.child(
                div()
                    .w(px(5.0))
                    .h(px(5.0))
                    .rounded_full()
                    .bg(c(ACCENT_RED)),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(c(ACCENT_RED))
                    .truncate()
                    .child(msg),
            )
        })
}

/// Shared keyboard-selection + viewport scroll tracking for scrollable picker lists.
///
/// Bind `.track_scroll(selection.scroll_handle())` on the direct parent `overflow_y_scroll()`
/// container of the selectable rows so `move_down` / `move_up` / `reset` always keep the
/// highlighted item inside the visible viewport.
pub struct ListSelection {
    index: usize,
    scroll: ScrollHandle,
}

impl Default for ListSelection {
    fn default() -> Self {
        Self::new()
    }
}

impl ListSelection {
    pub fn new() -> Self {
        Self {
            index: 0,
            scroll: ScrollHandle::new(),
        }
    }

    pub fn index(&self) -> usize {
        self.index
    }

    pub fn clamped(&self, len: usize) -> usize {
        if len == 0 {
            0
        } else {
            self.index.min(len - 1)
        }
    }

    pub fn scroll_handle(&self) -> &ScrollHandle {
        &self.scroll
    }

    pub fn reset(&mut self) {
        self.index = 0;
        self.scroll.scroll_to_item(0);
    }

    pub fn set_without_scroll(&mut self, index: usize) {
        self.index = index;
    }

    pub fn move_down(&mut self, len: usize) -> bool {
        if len == 0 {
            return false;
        }
        let cur = self.clamped(len);
        self.index = (cur + 1) % len;
        self.scroll.scroll_to_item(self.index);
        true
    }

    pub fn move_up(&mut self, len: usize) -> bool {
        if len == 0 {
            return false;
        }
        let cur = self.clamped(len);
        self.index = if cur == 0 { len - 1 } else { cur - 1 };
        self.scroll.scroll_to_item(self.index);
        true
    }

    pub fn handle_arrow_key(&mut self, key: &str, len: usize) -> bool {
        match key {
            "down" => self.move_down(len),
            "up" => self.move_up(len),
            _ => false,
        }
    }
}

/// Shared full-bleed centered modal backdrop (Single Source of Truth for modal centering).
pub(in crate::views) fn modal_backdrop(id: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .absolute()
        .inset_0()
        .occlude()
        .bg(hsla(0.0, 0.0, 0.0, 0.56))
        .flex()
        .items_center()
        .justify_center()
        .p_6()
}

pub(in crate::views) fn modal_shadow() -> Vec<BoxShadow> {
    vec![BoxShadow {
        color: hsla(0.0, 0.0, 0.0, 0.56),
        offset: point(px(0.0), px(14.0)),
        blur_radius: px(32.0),
        spread_radius: px(0.0),
        inset: false,
    }]
}

#[cfg(test)]
mod tests {
    use super::ListSelection;

    #[test]
    fn list_selection_wraps_clamps_and_resets() {
        let mut sel = ListSelection::new();
        assert!(!sel.move_down(0));
        assert!(!sel.move_up(0));
        assert_eq!(sel.clamped(0), 0);

        assert!(sel.move_down(3));
        assert_eq!(sel.index(), 1);
        assert!(sel.move_down(3));
        assert_eq!(sel.index(), 2);
        assert!(sel.move_down(3));
        assert_eq!(sel.index(), 0);

        assert!(sel.move_up(3));
        assert_eq!(sel.index(), 2);
        assert_eq!(sel.clamped(2), 1);

        sel.reset();
        assert_eq!(sel.index(), 0);
    }
}
