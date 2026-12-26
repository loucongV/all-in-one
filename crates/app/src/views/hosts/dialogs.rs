use super::*;
use groups::GroupDialog;

impl HostsView {
    pub(super) fn dialog_view(
        &self,
        dialog: &Dialog,
        width: f32,
        height: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut content = column().w_full().gap_3().flex_shrink_0();
        let heading;
        let submit;
        let mut footer_left: Option<Div> = None;
        match dialog {
            Dialog::Edit(editor) => {
                heading = if self.hosts.iter().any(|h| h.id == editor.host.id) {
                    "编辑主机"
                } else {
                    "新建主机"
                };
                content = content.child(self.editor_view(editor, height, cx));
                footer_left = Some(self.editor_probe_bar(editor, cx));
                submit = primary_button("submit-host")
                    .label("保存并连接")
                    .on_click(cx.listener(|this, _, w, cx| this.save_editor(true, w, cx)));
            }
            Dialog::Group(GroupDialog::Edit { original, name }) => {
                heading = if original.is_some() {
                    "重命名主机分组"
                } else {
                    "新建主机分组"
                };
                content = content
                    .child(title("分组名称"))
                    .child(form_input(name, false));
                submit = primary_button("submit-host")
                    .label(if original.is_some() {
                        "保存"
                    } else {
                        "新建"
                    })
                    .on_click(cx.listener(|this, _, _, cx| this.save_group(cx)));
            }
            Dialog::Group(GroupDialog::Dissolve(name)) => {
                heading = "解散主机分组？";
                let count = self.hosts.iter().filter(|h| &h.group == name).count();
                content = content.child(title(name.clone())).child(muted(format!(
                    "组内 {count} 台主机将移至「未分组」，已有连接保持不变。"
                )));
                submit = action_button("submit-host")
                    .danger()
                    .label("解散分组")
                    .on_click(cx.listener(|this, _, _, cx| this.save_group(cx)));
            }
            Dialog::Delete(id) => {
                heading = "删除主机？";
                let id = *id;
                if let Some(h) = self.hosts.iter().find(|h| h.id == id) {
                    content = content
                        .child(title(h.name.clone()))
                        .child(muted(h.endpoint()))
                        .child(muted(
                            "将移除主机资料和已保存的凭据。现有终端会话会继续运行。",
                        ));
                }
                submit = action_button("submit-host")
                    .danger()
                    .label("删除主机")
                    .on_click(cx.listener(move |this, _, _, cx| this.delete(id, cx)));
            }
        }
        let actions = row()
            .w_full()
            .justify_between()
            .gap_3()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .when_some(footer_left, |d, left| d.child(left)),
            )
            .child(
                row()
                    .flex_shrink_0()
                    .gap_2()
                    .child(
                        compact_ghost_button("cancel-host")
                            .h(px(30.))
                            .label("取消")
                            .on_click(cx.listener(|this, _, _, cx| this.dismiss(cx))),
                    )
                    .child(submit),
            );
        modal_backdrop("hosts-dialog-backdrop")
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.dismiss(cx)),
            )
            .child(
                column()
                    .w(px((width - 40.).min(match dialog {
                        Dialog::Edit(_) => ModalSize::Md.width_px(),
                        Dialog::Delete(_) => 420.,
                        Dialog::Group(_) => ModalSize::Sm.width_px(),
                    })))
                    .max_h(px(height - 106.))
                    .rounded(px(RADIUS_LG))
                    .border_1()
                    .border_color(c(BORDER_FLOAT))
                    .bg(c(BG_FLOAT))
                    .shadow(modal_shadow())
                    .overflow_hidden()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        row()
                            .flex_shrink_0()
                            .justify_between()
                            .py_3()
                            .px_5()
                            .border_b_1()
                            .border_color(c(BORDER_SUBTLE))
                            .child(
                                title(heading)
                                    .text_size(crate::theme::text_ui())
                                    .line_height(crate::theme::lh_ui()),
                            )
                            .child(
                                tool("close-editor", IconName::X, "关闭")
                                    .on_click(cx.listener(|this, _, _, cx| this.dismiss(cx))),
                            ),
                    )
                    .child(
                        div()
                            .id("ssh-form-scroll")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .child(div().w_full().py_4().px_5().child(content)),
                    )
                    .when_some(self.error.clone(), |d, msg| {
                        d.child(div().px_5().pb_2().text_color(c(ACCENT_AMBER)).child(msg))
                    })
                    .child(
                        div()
                            .flex_shrink_0()
                            .py_3()
                            .px_5()
                            .border_t_1()
                            .border_color(c(BORDER_SUBTLE))
                            .when(self.busy, |d| d.child(muted("正在处理…")))
                            .when(!self.busy, |d| d.child(actions)),
                    ),
            )
            .into_any_element()
    }
}
