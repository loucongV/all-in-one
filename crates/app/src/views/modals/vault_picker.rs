//! Global Encrypted Secrets Vault modal controller (`Ctrl+Shift+K`)
//! and Production Secret AI confirmation dialog.

use aio_workbench::{VaultEntry, VaultEntryKind, VaultEnv};
use gpui::{
    ClipboardItem, Context, Focusable, InteractiveElement, IntoElement, MouseButton, ParentElement,
    Styled, Window, div, px,
};
use gpui_component::button::ButtonVariants as _;

use super::modal_shadow;
use crate::app_view::{ActiveModal, AioApp, DomainTab};
use crate::theme::{
    ACCENT_RED, ACCENT_RED_BG, BG_PANEL, BORDER_SUBTLE, IconName, ModalSize, action_button, c, icon,
};
use crate::views::agent_stage::TimelineSlot;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VaultPickerContext {
    Terminal,
    Agent,
    General,
}

impl VaultPickerContext {
    pub fn hint_text(self) -> &'static str {
        match self {
            Self::Terminal => "回车填入当前终端（加密凭据自动回车，明文命令仅粘贴不执行）",
            Self::Agent => "回车引用给 AI · 输入框直接 @凭据 / @命令 可免弹窗引用",
            Self::General => "常用命令与系统加密凭据 · 回车一键复制",
        }
    }
}

impl AioApp {
    pub fn vault_picker_context(&self, window: &Window, cx: &Context<Self>) -> VaultPickerContext {
        if (self.bot_dock_open && self.bot_dock_input.read(cx).focus_handle(cx).is_focused(window))
            || (self.domain == DomainTab::Terminal
                && self.terminal_ai_open
                && self.composer.read(cx).focus_handle(cx).is_focused(window))
        {
            VaultPickerContext::Agent
        } else if self.domain == DomainTab::Terminal
            || (self.domain == DomainTab::Agent
                && self.dock_open
                && self.terminal.read(cx).has_focus(window, cx))
        {
            VaultPickerContext::Terminal
        } else if self.domain == DomainTab::Agent
            || (self.domain == DomainTab::Code && self.code_agent_split_open)
            || (self.domain == DomainTab::Vault && self.wiki_ai_open)
        {
            VaultPickerContext::Agent
        } else {
            VaultPickerContext::General
        }
    }

    pub fn open_vault_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let slot = if self.bot_dock_open
            && self.bot_dock_input.read(cx).focus_handle(cx).is_focused(window)
        {
            TimelineSlot::Bot
        } else {
            TimelineSlot::Main
        };
        self.open_vault_picker_for(slot, window, cx);
    }

    pub(crate) fn open_vault_picker_for(
        &mut self,
        slot: TimelineSlot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.attach_target_slot = slot;
        self.open_secrets_modal(None, window, cx);
        if slot == TimelineSlot::Bot {
            self.vault_picker_ctx = VaultPickerContext::Agent;
        }
    }

    pub fn open_secrets_modal(
        &mut self,
        ref_name: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.vault_picker_ctx = self.vault_picker_context(window, cx);
        self.vault.update(cx, |v, cx| {
            v.prepare_secrets_modal(ref_name, window, cx);
        });
        self.active_modal = Some(ActiveModal::VaultPicker);
        cx.notify();
    }

    pub fn fill_vault_secret_to_terminal(
        &mut self,
        entry_id: &str,
        submit_enter: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.active_modal = None;
        let entry = self
            .service
            .list_vault_entries()
            .into_iter()
            .find(|e| e.id == entry_id);
        let is_encrypted = entry
            .as_ref()
            .is_none_or(|e| e.kind == VaultEntryKind::Secret);

        let payload = if is_encrypted {
            match self.service.load_vault_secret(entry_id) {
                Ok(Some(p)) if !p.primary.is_empty() => p.primary,
                Ok(_) => {
                    self.show_toast("该凭据未保存密码内容", cx);
                    return;
                }
                Err(err) => {
                    self.show_toast(format!("读取加密密码失败：{err}"), cx);
                    return;
                }
            }
        } else {
            let content = entry.map(|e| e.content).unwrap_or_default();
            if content.is_empty() {
                self.show_toast("该条目内容为空", cx);
                return;
            }
            content
        };
        let effective_enter = is_encrypted && submit_enter;
        let has_terminal_tab = self.terminal.read(cx).has_active_terminal();
        if !has_terminal_tab {
            let msg = if is_encrypted {
                "当前没有打开的终端，已复制密码到剪贴板"
            } else {
                "当前没有打开的终端，已复制内容到剪贴板"
            };
            self.show_toast(msg, cx);
            cx.write_to_clipboard(ClipboardItem::new_string(payload));
            self.service.record_vault_use(entry_id);
            return;
        }
        let result = self.terminal.update(cx, |view, cx| {
            view.send_secret_to_active(&payload, effective_enter, window, cx)
        });
        match result {
            Ok(()) => {
                self.service.record_vault_use(entry_id);
                if self.domain == DomainTab::Vault {
                    self.domain = DomainTab::Terminal;
                }
                let msg = if is_encrypted {
                    "已安全写入终端 PTY（未经过剪贴板）"
                } else {
                    "已填入终端（未自动执行）"
                };
                self.show_toast(msg, cx);
            }
            Err(err) => self.show_toast(format!("写入终端失败：{err}"), cx),
        }
        cx.notify();
    }

    pub fn attach_vault_entry_to_agent(
        &mut self,
        entry: VaultEntry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let slot = self.attach_target_slot;
        self.attach_vault_entry_to_slot(slot, entry, window, cx);
    }

    pub(crate) fn attach_vault_entry_to_slot(
        &mut self,
        slot: TimelineSlot,
        entry: VaultEntry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.attach_target_slot = slot;
        if entry.env.is_some_and(VaultEnv::requires_ai_confirm) {
            self.active_modal = Some(ActiveModal::ConfirmProdVaultForAgent {
                entry: Box::new(entry),
            });
            cx.notify();
            return;
        }
        self.attach_vault_secret_confirmed(entry, window, cx);
    }

    pub fn attach_vault_secret_confirmed(
        &mut self,
        entry: VaultEntry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let slot = self.attach_target_slot;
        self.active_modal = None;
        let refs = self.pending_vault_refs_for_mut(slot);
        if !refs.iter().any(|e| e.id == entry.id) {
            refs.push(entry.clone());
        }
        if slot == TimelineSlot::Main
            && self.domain != DomainTab::Agent
            && !(self.domain == DomainTab::Code && self.code_agent_split_open)
            && !(self.domain == DomainTab::Terminal && self.terminal_ai_open)
            && !(self.domain == DomainTab::Vault && self.wiki_ai_open)
        {
            self.select_domain(DomainTab::Agent, window, cx);
        }
        self.composer_input_for(slot)
            .clone()
            .update(cx, |st, cx| st.focus(window, cx));
        let toast = if entry.kind == VaultEntryKind::Secret {
            format!("已脱敏挂载凭据「{}」（发送时自动提供给 AI）", entry.title)
        } else {
            format!("已挂载片段「{}」（发送时提供给 AI）", entry.title)
        };
        self.show_toast(toast, cx);
        cx.notify();
    }

    pub(super) fn render_vault_picker_modal(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let ctx = self.vault_picker_ctx;
        self.vault.update(cx, |v, cx| v.render_secrets_modal(ctx, cx))
    }

    pub(super) fn render_confirm_prod_vault_modal(
        &self,
        entry: VaultEntry,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let confirm_entry = entry.clone();
        div()
            .w(px(ModalSize::Sm.width_px()))
            .rounded_2xl()
            .bg(c(BG_PANEL))
            .border_1()
            .border_color(c(ACCENT_RED))
            .shadow(modal_shadow())
            .overflow_hidden()
            .flex()
            .flex_col()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(self.render_modal_header(
                "确认向 AI 发送生产环境凭据",
                Some(entry.title.clone()),
                "vault-prod-close",
                cx,
            ))
            .child(
                div()
                    .p_5()
                    .flex()
                    .flex_col()
                    .gap_2p5()
                    .child(
                        div()
                            .p_3()
                            .rounded_lg()
                            .bg(c(ACCENT_RED_BG))
                            .border_1()
                            .border_color(c(crate::theme::ACCENT_RED_BORDER))
                            .flex()
                            .items_start()
                            .gap_2()
                            .child(icon(IconName::TriangleAlert, 15.0).text_color(c(ACCENT_RED)))
                            .child(
                                div()
                                    .flex_1()
                                    .text_xs()
                                    .text_color(c(crate::theme::ACCENT_RED_TEXT))
                                    .child("该凭据标记为【生产环境 (PROD)】。确认挂载后，虽然聊天界面会脱敏折叠显示，但发送消息时完整账密会提交给当前 AI 模型执行任务。"),
                            ),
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
                    .gap_2()
                    .child(
                        action_button("vault-prod-cancel")
                            .label("取消")
                            .on_click(cx.listener(|this, _, _, cx| this.close_modal(cx))),
                    )
                    .child(
                        action_button("vault-prod-confirm")
                            .danger()
                            .border_1()
                            .border_color(c(crate::theme::ACCENT_RED_BORDER))
                            .icon(IconName::Lock)
                            .label("确认引用到 AI")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.attach_vault_secret_confirmed(
                                    confirm_entry.clone(),
                                    window,
                                    cx,
                                );
                            })),
                    ),
            )
    }
}
