//! Image attachment file picker modal (`ActiveModal::AttachImage`).

use gpui::{
    Context, InteractiveElement, IntoElement, MouseButton, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder as _, px,
};

use super::{modal_footer, modal_shell};
use crate::app_view::AioApp;
use crate::theme::{
    ACCENT_BLUE, BG_CARD, BG_HOVER, BG_PANEL, BORDER_SUBTLE, IconName, ModalSize, RADIUS_MD,
    TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, action_button, c, icon, text_caption,
};
use crate::ui::{path_picker_nav_capsule, subtle_chip, surface_card};

impl AioApp {
    pub(super) fn render_attach_image_modal(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let dir = self.image_browse_dir.clone();
        let entries = self.image_browse_entries.clone();

        modal_shell(ModalSize::Lg.width_px())
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(self.render_modal_header(
                "添加图片附件",
                Some(dir),
                "modal-close-attach-img",
                cx,
            ))
            .child(
                div()
                    .p_5()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .text_size(text_caption())
                                    .line_height(crate::theme::lh_caption())
                                    .text_color(c(TEXT_SECONDARY))
                                    .child(
                                        "支持 PNG / JPG / WebP / GIF，也可直接在输入框按 Ctrl+V 粘贴截图",
                                    ),
                            )
                            .child(path_picker_nav_capsule(
                                "img-browse",
                                cx.listener(|this, _, _, cx| {
                                    if let Some(p) =
                                        std::path::Path::new(&this.image_browse_dir).parent()
                                    {
                                        let s = p.to_string_lossy().into_owned();
                                        if !s.is_empty() {
                                            this.image_browse_dir = s;
                                            this.refresh_image_browse_entries(cx);
                                            cx.notify();
                                        }
                                    }
                                }),
                                cx.listener(|this, _, _, cx| {
                                    if let Some(home) = dirs::home_dir() {
                                        this.image_browse_dir =
                                            home.to_string_lossy().into_owned();
                                        this.refresh_image_browse_entries(cx);
                                        cx.notify();
                                    }
                                }),
                                None,
                            )),
                    )
                    .child(
                        surface_card().child(
                            div()
                                .h(px(320.0))
                                .id("img-browser-scroll")
                                .overflow_y_scroll()
                                .p_1p5()
                                .flex()
                                .flex_col()
                                .gap_0p5()
                                .when(entries.is_empty(), |d| {
                                    d.child(
                                        div()
                                            .h(px(290.0))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .text_size(text_caption())
                                            .line_height(crate::theme::lh_caption())
                                            .text_color(c(TEXT_MUTED))
                                            .child("该目录下没有子目录或图片文件"),
                                    )
                                })
                                .children(entries.into_iter().enumerate().map(
                                    |(i, (name, full, is_dir))| {
                                        div()
                                            .id(SharedString::from(format!("img-entry-{i}")))
                                            .h(px(32.0))
                                            .px_2p5()
                                            .rounded(px(RADIUS_MD))
                                            .cursor_pointer()
                                            .hover(|s| s.bg(c(BG_HOVER)))
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .gap_2()
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                if is_dir {
                                                    this.image_browse_dir = full.clone();
                                                    this.refresh_image_browse_entries(cx);
                                                    cx.notify();
                                                } else {
                                                    this.attach_image_path(full.clone(), cx);
                                                }
                                            }))
                                            .child(
                                                div()
                                                    .min_w_0()
                                                    .flex()
                                                    .items_center()
                                                    .gap_2()
                                                    .child(
                                                        icon(
                                                            if is_dir {
                                                                IconName::Folder
                                                            } else {
                                                                IconName::Image
                                                            },
                                                            13.5,
                                                        )
                                                        .flex_shrink_0()
                                                        .text_color(if is_dir {
                                                            c(TEXT_MUTED)
                                                        } else {
                                                            c(ACCENT_BLUE)
                                                        }),
                                                    )
                                                    .child(
                                                        div()
                                                            .min_w_0()
                                                            .truncate()
                                                            .text_size(text_caption())
                                                            .line_height(crate::theme::lh_caption())
                                                            .text_color(c(TEXT_PRIMARY))
                                                            .child(name),
                                                    ),
                                            )
                                            .when(!is_dir, |d| {
                                                d.child(
                                                    subtle_chip()
                                                        .h(px(20.0))
                                                        .px_2()
                                                        .bg(c(BG_CARD))
                                                        .border_color(c(BORDER_SUBTLE))
                                                        .text_color(c(TEXT_SECONDARY))
                                                        .child("选择"),
                                                )
                                            })
                                    },
                                )),
                        ),
                    ),
            )
            .child(
                modal_footer()
                    .justify_end()
                    .bg(c(BG_PANEL))
                    .child(
                        action_button("modal-close-attach-img-footer")
                            .label("取消")
                            .on_click(cx.listener(|this, _, _, cx| this.close_modal(cx))),
                    ),
            )
    }
}
