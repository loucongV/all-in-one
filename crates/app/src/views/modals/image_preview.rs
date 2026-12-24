//! Full-size Image Lightbox preview modal (`ActiveModal::ImagePreview`).

use std::path::PathBuf;

use gpui::{
    Context, InteractiveElement, IntoElement, MouseButton, ParentElement,
    StatefulInteractiveElement, Styled, StyledImage as _, div, px,
};

use super::modal_shadow;
use crate::app_view::AioApp;
use crate::theme::{
    ACCENT_BLUE, BG_CANVAS, BG_CARD, BG_HOVER, BG_PANEL, BORDER_STRONG, BORDER_SUBTLE, IconName,
    TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, c, icon, tip,
};

impl AioApp {
    pub(super) fn render_image_preview_modal(
        &self,
        host_path: PathBuf,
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
                                    .text_size(crate::theme::text_ui())
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(c(TEXT_PRIMARY))
                                    .child(title),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(crate::theme::text_caption())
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
                                    .text_size(crate::theme::text_caption())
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
                                    .text_size(crate::theme::text_caption())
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

}
