mod attach_image;
mod context_preview;
mod diagnostics;
mod image_preview;
mod palette;
mod project;
mod session;
mod todo;
pub mod vault_picker;

pub use diagnostics::UsageActivityCache;
pub use palette::PaletteState;

use gpui::{
    BoxShadow, Context, Div, Entity, InteractiveElement, IntoElement, MouseButton, ParentElement,
    ScrollHandle, Stateful, StatefulInteractiveElement, Styled, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::input::{Input, InputState, Textarea, TextareaState};

use crate::app_view::{ActiveModal, AioApp, ModalErrorField};
use crate::theme::{
    ACCENT_RED, BG_CANVAS, BG_PANEL, BORDER_STRONG, BORDER_SUBTLE, IconName, RADIUS_LG,
    TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, c, icon, tip,
};
use crate::ui::icon_action_trigger;

impl AioApp {
    pub fn render_active_modal(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(modal) = self.active_modal.clone() else {
            return div().into_any_element();
        };

        let is_vault_picker = matches!(modal, ActiveModal::VaultPicker);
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
            ActiveModal::Usage { slot } => self.render_usage_modal(slot, cx).into_any_element(),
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
            ActiveModal::PptPreview { .. } => {
                if let Some(viewer) = self.ppt_preview_viewer.clone() {
                    div()
                        .id("aio-ppt-preview-modal")
                        .w(gpui::relative(0.92))
                        .h(gpui::relative(0.88))
                        .max_w(px(1360.0))
                        .max_h(px(900.0))
                        .rounded_xl()
                        .bg(c(BG_PANEL))
                        .border_1()
                        .border_color(c(BORDER_STRONG))
                        .shadow(modal_shadow())
                        .overflow_hidden()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(viewer)
                        .into_any_element()
                } else {
                    div().into_any_element()
                }
            }
            ActiveModal::MermaidPreview { .. } => {
                if let Some(viewer) = self.mermaid_preview_viewer.clone() {
                    div()
                        .id("aio-mermaid-preview-modal")
                        .w(gpui::relative(0.92))
                        .h(gpui::relative(0.88))
                        .max_w(px(1480.0))
                        .max_h(px(940.0))
                        .rounded_xl()
                        .bg(c(BG_PANEL))
                        .border_1()
                        .border_color(c(BORDER_STRONG))
                        .shadow(modal_shadow())
                        .overflow_hidden()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(viewer)
                        .into_any_element()
                } else {
                    div().into_any_element()
                }
            }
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
            ActiveModal::VaultPicker => self.render_vault_picker_modal(window, cx).into_any_element(),
            ActiveModal::ConfirmProdVaultForAgent { entry } => self
                .render_confirm_prod_vault_modal(*entry, cx)
                .into_any_element(),
            ActiveModal::TodoEditor { editing_id } => self
                .render_todo_editor_modal(editing_id, cx)
                .into_any_element(),
            ActiveModal::TodoDetail { todo_id } => self
                .render_todo_detail_modal(&todo_id, cx)
                .into_any_element(),
            ActiveModal::ContextRefPreview(kind) => self
                .render_context_ref_preview_modal(&kind, cx)
                .into_any_element(),
            ActiveModal::ExtensionEditor => self
                .render_extension_editor_modal(cx)
                .into_any_element(),
            ActiveModal::ConfirmProjectMcpTrust {
                project_id,
                project_name,
                server_names,
            } => self
                .render_confirm_project_mcp_trust_modal(project_id, project_name, server_names, cx)
                .into_any_element(),
        };

        let secondary_modal = if is_vault_picker {
            self.render_vault_editor_submodal(cx)
        } else {
            None
        };

        modal_backdrop("aio-modal-backdrop")
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| {
                this.close_modal(cx);
            }))
            .child(body)
            .when_some(secondary_modal, |backdrop, submodal| {
                backdrop.child(
                    modal_backdrop("vault-editor-submodal-backdrop")
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.vault.update(cx, |v, cx| v.cancel_secret_editing(cx));
                            }),
                        )
                        .child(submodal),
                )
            })
            .into_any_element()
    }

    pub(crate) fn render_modal_header(
        &self,
        title: impl Into<gpui::SharedString>,
        subtitle: Option<String>,
        close_id: &'static str,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let title = title.into();
        div()
            .px_5()
            .py_3p5()
            .rounded_t(px(RADIUS_LG - 1.0))
            .bg(c(BG_PANEL))
            .border_b_1()
            .border_color(c(BORDER_SUBTLE))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .child(
                        div()
                            .text_size(crate::theme::text_ui())
                            .line_height(crate::theme::lh_ui())
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(c(TEXT_PRIMARY))
                            .child(title),
                    )
                    .when_some(subtitle, |d, sub| {
                        d.child(
                            div()
                                .text_size(crate::theme::text_caption())
                                .text_color(c(TEXT_MUTED))
                                .truncate()
                                .child(sub),
                        )
                    }),
            )
            .child(
                icon_action_trigger(close_id, false)
                    .flex_shrink_0()
                    .tooltip(tip("关闭 (Esc)"))
                    .on_click(cx.listener(|this, _, _, cx| this.close_modal(cx)))
                    .child(icon(IconName::X, 14.0)),
            )
    }

    pub(super) fn field_error(&self, field: ModalErrorField) -> Option<String> {
        self.modal_error
            .as_ref()
            .filter(|e| e.field == field)
            .map(|e| e.message.clone())
    }

}

pub(crate) use crate::ui::form_input_frame;

pub(in crate::views) fn form_input(state: &Entity<InputState>, has_error: bool) -> impl IntoElement {
    form_input_frame(has_error)
        .h(px(34.0))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(
                    Input::new(state)
                        .h(px(32.0))
                        .px_0()
                        .text_size(crate::theme::text_ui())
                        .appearance(false),
                ),
        )
}

pub(in crate::views) fn form_textarea(
    state: &Entity<TextareaState>,
    height_px: f32,
    mono: bool,
    has_error: bool,
) -> impl IntoElement {
    form_input_frame(has_error)
        .h(px(height_px))
        .py_2()
        .items_start()
        .overflow_hidden()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .h_full()
                .child(
                    Textarea::new(state)
                        .h(gpui::relative(1.0))
                        .w_full()
                        .text_size(crate::theme::text_ui())
                        .when(mono, |t| t.font_family("JetBrains Mono"))
                        .appearance(false)
                        .bordered(false),
                ),
        )
}

pub(in crate::views) fn field_label(
    label: &'static str,
    hint: Option<&'static str>,
    required: bool,
) -> impl IntoElement {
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
                .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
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
                    .text_size(crate::theme::text_caption())
                    .text_color(c(ACCENT_RED))
                    .child(err),
            )
        })
        .when_some(hint, |d, h| {
            d.child(div().text_size(crate::theme::text_caption()).text_color(c(TEXT_MUTED)).child(h))
        })
}

pub(in crate::views) fn inline_error(err: Option<String>) -> impl IntoElement {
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
                    .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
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
/// Resolves `BG_SCRIM` directly (`rgba(4,4,8,0.48)` in Vibrancy Obsidian, `rgba(20,23,29,0.20)` in Neutral Alabaster).
pub(in crate::views) fn modal_backdrop(id: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .absolute()
        .inset_0()
        .occlude()
        .on_scroll(|_, _, cx| cx.stop_propagation())
        .bg(c(crate::theme::BG_SCRIM))
        .flex()
        .items_center()
        .justify_center()
        .p_6()
}

pub(in crate::views) fn modal_shell(width: f32) -> Div {
    div()
        .w(px(width))
        .max_w_full()
        .rounded(px(RADIUS_LG))
        .bg(c(BG_CANVAS))
        .border_1()
        .border_color(c(BORDER_STRONG))
        .shadow(modal_shadow())
        .overflow_hidden()
        .flex()
        .flex_col()
}

pub(in crate::views) fn modal_footer() -> Div {
    div()
        .px_5()
        .py_3()
        .rounded_b(px(RADIUS_LG - 1.0))
        .bg(c(BG_PANEL))
        .border_t_1()
        .border_color(c(BORDER_SUBTLE))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_end()
        .gap_2()
}

pub(in crate::views) fn modal_shadow() -> Vec<BoxShadow> {
    crate::ui::modal_shadow()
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
