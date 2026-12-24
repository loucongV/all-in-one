use gpui::{
    Context, InteractiveElement, IntoElement, MouseButton, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder as _, px,
};
use gpui_component::input::Input;
use gpui_component::Sizable as _;

use super::modal_shadow;
use crate::app_view::{AioApp, DomainTab};
use crate::theme::{
    ACCENT_BLUE, BG_CARD, BG_CHROME, BG_HOVER, BG_PANEL, BORDER_STRONG, BORDER_SUBTLE, IconName,
    ModalSize, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, action_button, c, icon, tip,
};

impl AioApp {
    pub(super) fn render_command_palette_modal(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let query = self.search_input.read(cx).value().to_lowercase();
        let sessions: Vec<_> = self
            .service
            .list_sessions(None)
            .into_iter()
            .filter(|s| query.is_empty() || s.title.to_lowercase().contains(&query))
            .take(8)
            .collect();

        div()
            .w(px(ModalSize::Md.width_px()))
            .max_w_full()
            .rounded_xl()
            .bg(c(BG_PANEL))
            .border_1()
            .border_color(c(BORDER_STRONG))
            .shadow(modal_shadow())
            .flex()
            .flex_col()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .px_4()
                    .h(px(46.0))
                    .border_b_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .items_center()
                    .gap_2p5()
                    .child(icon(IconName::Search, 14.0).text_color(c(TEXT_MUTED)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Input::new(&self.search_input).small().appearance(false)),
                    )
                    .child(
                        div()
                            .px_1p5()
                            .py_0p5()
                            .rounded_sm()
                            .bg(c(BG_CHROME))
                            .border_1()
                            .border_color(c(BORDER_SUBTLE))
                            .text_size(crate::theme::text_micro())
                            .text_color(c(TEXT_MUTED))
                            .child("Esc"),
                    ),
            )
            .child(
                // Fixed-height palette list so typing never bounces modal height
                div()
                    .h(px(340.0))
                    .id("modal-palette-scroll")
                    .overflow_y_scroll()
                    .p_3()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .px_2()
                                    .text_size(crate::theme::text_caption())
                                    .text_color(c(TEXT_MUTED))
                                    .child("快速操作"),
                            )
                            .child(
                                div()
                                    .id("pal-add-project")
                                    .h(px(32.0))
                                    .px_2p5()
                                    .rounded_md()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(c(BG_CARD)))
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                                    .text_color(c(TEXT_PRIMARY))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.open_add_project_modal(window, cx);
                                    }))
                                    .child(
                                        icon(IconName::FolderPlus, 13.0)
                                            .text_color(c(TEXT_SECONDARY)),
                                    )
                                    .child("添加项目"),
                            )
                            .child(
                                div()
                                    .id("pal-new-session")
                                    .h(px(32.0))
                                    .px_2p5()
                                    .rounded_md()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(c(BG_CARD)))
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                                    .text_color(c(TEXT_PRIMARY))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.open_new_session_modal_for_current(window, cx);
                                    }))
                                    .child(icon(IconName::Plus, 13.0).text_color(c(TEXT_SECONDARY)))
                                    .child("新建会话"),
                            )
                            .child(
                                div()
                                    .id("pal-usage")
                                    .h(px(32.0))
                                    .px_2p5()
                                    .rounded_md()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(c(BG_CARD)))
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                                    .text_color(c(TEXT_PRIMARY))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.open_usage_modal(cx);
                                    }))
                                    .child(
                                        icon(IconName::Activity, 13.0)
                                            .text_color(c(TEXT_SECONDARY)),
                                    )
                                    .child("查看用量与配额 (/usage)"),
                            )
                            .child(
                                div()
                                    .id("pal-mcp")
                                    .h(px(32.0))
                                    .px_2p5()
                                    .rounded_md()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(c(BG_CARD)))
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                                    .text_color(c(TEXT_PRIMARY))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.open_mcp_modal(cx);
                                    }))
                                    .child(
                                        icon(IconName::Plug, 13.0).text_color(c(TEXT_SECONDARY)),
                                    )
                                    .child("查看 MCP 服务器状态 (/mcp)"),
                            )
                            .child(
                                div()
                                    .id("pal-shortcuts")
                                    .h(px(32.0))
                                    .px_2p5()
                                    .rounded_md()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(c(BG_CARD)))
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                                    .text_color(c(TEXT_PRIMARY))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.open_shortcuts_modal(window, cx);
                                    }))
                                    .child(
                                        icon(IconName::Keyboard, 13.0)
                                            .text_color(c(TEXT_SECONDARY)),
                                    )
                                    .child("键盘快捷键"),
                            )
                            .child(
                                div()
                                    .id("pal-settings")
                                    .h(px(32.0))
                                    .px_2p5()
                                    .rounded_md()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(c(BG_CARD)))
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                                    .text_color(c(TEXT_PRIMARY))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.open_settings(window, cx)
                                    }))
                                    .child(
                                        icon(IconName::Settings, 13.0)
                                            .text_color(c(TEXT_SECONDARY)),
                                    )
                                    .child("打开 Agent 接入设置"),
                            ),
                    )
                    .when(!sessions.is_empty(), |d| {
                        d.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(
                                    div()
                                        .px_2()
                                        .text_size(crate::theme::text_caption())
                                        .text_color(c(TEXT_MUTED))
                                        .child("切换会话"),
                                )
                                .children(sessions.into_iter().map(|s| {
                                    let sid = s.id.clone();
                                    let pid = s.project_id.clone();
                                    div()
                                        .id(SharedString::from(format!("pal-sess-{}", s.id)))
                                        .h(px(32.0))
                                        .px_2p5()
                                        .rounded_md()
                                        .cursor_pointer()
                                        .hover(|st| st.bg(c(BG_CARD)))
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                                        .text_color(c(TEXT_PRIMARY))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.close_modal(cx);
                                            this.domain = DomainTab::Agent;
                                            this.selected_project_id = Some(pid.clone());
                                            this.expanded_projects.insert(pid.clone());
                                            this.select_session(sid.clone(), cx);
                                        }))
                                        .child(s.title)
                                        .child(
                                            div()
                                                .text_size(crate::theme::text_caption())
                                                .text_color(c(TEXT_MUTED))
                                                .child(s.status.display_zh()),
                                        )
                                })),
                        )
                    }),
            )
    }


    pub(super) fn render_attach_image_modal(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let dir = self.image_browse_dir.clone();
        let entries = self.image_browse_entries.clone();

        div()
            .w(px(ModalSize::Lg.width_px()))
            .max_w_full()
            .rounded_xl()
            .bg(c(BG_PANEL))
            .border_1()
            .border_color(c(BORDER_STRONG))
            .shadow(modal_shadow())
            .flex()
            .flex_col()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(self.render_modal_header(
                "添加图片附件",
                Some(dir.clone()),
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
                            .child(
                                div()
                                    .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                                    .text_color(c(TEXT_SECONDARY))
                                    .child("支持 PNG / JPG / WebP / GIF，也可直接在输入框按 Ctrl+V 粘贴截图"),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_0p5()
                                    .child(
                                        div()
                                            .id("img-browse-up")
                                            .w(px(24.0))
                                            .h(px(24.0))
                                            .rounded_sm()
                                            .cursor_pointer()
                                            .hover(|s| s.bg(c(BG_HOVER)))
                                            .tooltip(tip("返回上级目录"))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                if let Some(p) = std::path::Path::new(&this.image_browse_dir).parent() {
                                                    let s = p.to_string_lossy().into_owned();
                                                    if !s.is_empty() {
                                                        this.image_browse_dir = s;
                                                        this.refresh_image_browse_entries(cx);
                                                        cx.notify();
                                                    }
                                                }
                                            }))
                                            .child(icon(IconName::ArrowUp, 13.0).text_color(c(TEXT_SECONDARY))),
                                    )
                                    .child(
                                        div()
                                            .id("img-browse-home")
                                            .w(px(24.0))
                                            .h(px(24.0))
                                            .rounded_sm()
                                            .cursor_pointer()
                                            .hover(|s| s.bg(c(BG_HOVER)))
                                            .tooltip(tip("跳转到主目录"))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                if let Some(home) = dirs::home_dir() {
                                                    this.image_browse_dir =
                                                        home.to_string_lossy().into_owned();
                                                    this.refresh_image_browse_entries(cx);
                                                    cx.notify();
                                                }
                                            }))
                                            .child(icon(IconName::House, 13.0).text_color(c(TEXT_SECONDARY))),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .h(px(320.0))
                            .id("img-browser-scroll")
                            .overflow_y_scroll()
                            .rounded_lg()
                            .bg(c(BG_CHROME))
                            .border_1()
                            .border_color(c(BORDER_SUBTLE))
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
                                        .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                                        .text_color(c(TEXT_MUTED))
                                        .child("该目录下没有子目录或图片文件"),
                                )
                            })
                            .children(entries.into_iter().enumerate().map(|(i, (name, full, is_dir))| {
                                div()
                                    .id(SharedString::from(format!("img-entry-{i}")))
                                    .h(px(32.0))
                                    .px_2p5()
                                    .rounded_md()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(c(BG_CARD)))
                                    .flex()
                                    .items_center()
                                    .justify_between()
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
                                                    13.0,
                                                )
                                                .text_color(if is_dir {
                                                    c(TEXT_MUTED)
                                                } else {
                                                    c(ACCENT_BLUE)
                                                }),
                                            )
                                            .child(
                                                div()
                                                    .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                                                    .text_color(c(TEXT_PRIMARY))
                                                    .child(name),
                                            ),
                                    )
                                    .when(!is_dir, |d| {
                                        d.child(
                                            div()
                                                .px_1p5()
                                                .py_0p5()
                                                .rounded_sm()
                                                .bg(c(BG_PANEL))
                                                .text_size(crate::theme::text_caption())
                                                .text_color(c(TEXT_SECONDARY))
                                                .child("选择"),
                                        )
                                    })
                            })),
                    ),
            )
            .child(
                div()
                    .px_5()
                    .py_3()
                    .border_t_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .items_center()
                    .justify_end()
                    .child(
                        action_button("modal-close-attach-img-footer")
                            .label("取消")
                            .on_click(cx.listener(|this, _, _, cx| this.close_modal(cx))),
                    ),
            )
    }

}
