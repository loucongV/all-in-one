//! Global Quick Vault Picker (`Ctrl+Shift+K`), Command `{{variable}}` fill modal,
//! and Production Secret AI confirmation dialog.

use std::collections::HashMap;

use aio_workbench::{
    VaultEntry, VaultEntryKind, VaultEnv, extract_command_variables, render_command_template,
    score_vault_entry,
};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, AppContext as _, ClipboardItem, Context, FontWeight, InteractiveElement,
    IntoElement, MouseButton, ParentElement, SharedString, StatefulInteractiveElement, Styled,
    Window, div, px,
};
use gpui_component::Sizable as _;
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Input, InputState};

use super::modal_shadow;
use crate::app_view::{ActiveModal, AioApp, DomainTab};
use crate::theme::{
    ACCENT_AMBER, ACCENT_AMBER_BG, ACCENT_BLUE, ACCENT_BLUE_BG, ACCENT_RED, ACCENT_RED_BG,
    BG_ACTIVE, BG_CARD, BG_CHROME, BG_HOVER, BG_INPUT, BG_PANEL, BORDER_STRONG, BORDER_SUBTLE,
    IconName, ModalSize, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, action_button, c, fs, icon,
    icon_button, tip,
};
use crate::views::vault::{env_badge_colors, kind_icon};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VaultPickerContext {
    Terminal,
    Agent,
    General,
}

impl VaultPickerContext {
    pub fn hint_text(self) -> &'static str {
        match self {
            Self::Terminal => "当前在终端：回车直接将密码写入 PTY（不进剪贴板）或发送命令到终端",
            Self::Agent => "当前在 AI 对话：回车将凭证脱敏引用给 AI（生产环境二次确认）或插入内容",
            Self::General => "回车一键复制（链接直接复制，右侧可打开或发送到终端/AI）",
        }
    }
}

impl AioApp {
    pub fn vault_picker_context(&self, window: &Window, cx: &Context<Self>) -> VaultPickerContext {
        if self.domain == DomainTab::Terminal
            || (self.domain == DomainTab::Agent
                && self.dock_open
                && self.terminal.read(cx).has_focus(window, cx))
        {
            VaultPickerContext::Terminal
        } else if self.domain == DomainTab::Agent
            || (self.domain == DomainTab::Code && self.code_agent_split_open)
        {
            VaultPickerContext::Agent
        } else {
            VaultPickerContext::General
        }
    }

    pub fn open_vault_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.vault_picker_ctx = self.vault_picker_context(window, cx);
        self.vault_picker_kind = None;
        self.vault_picker_selection.reset();
        self.vault_picker_input
            .update(cx, |s, cx| s.set_value("", window, cx));
        self.active_modal = Some(ActiveModal::VaultPicker);
        self.vault_picker_input
            .update(cx, |s, cx| s.focus(window, cx));
        cx.notify();
    }

    pub fn filtered_vault_picker_entries(&self, cx: &Context<Self>) -> Vec<VaultEntry> {
        let query = self.vault_picker_input.read(cx).value().to_string();
        let all = self.service.list_vault_entries();
        let mut scored: Vec<(i32, VaultEntry)> = all
            .into_iter()
            .filter(|e| self.vault_picker_kind.is_none_or(|k| e.kind == k))
            .filter_map(|e| {
                let mut score = score_vault_entry(&e, &query)?;
                // Slightly boost Secrets when opened from a terminal or Agent prompt context.
                if self.vault_picker_ctx == VaultPickerContext::Terminal
                    && e.kind == VaultEntryKind::Secret
                    && e.has_secret
                {
                    score += 15;
                }
                Some((score, e))
            })
            .collect();
        scored.sort_by(|a, b| {
            b.0.cmp(&a.0)
                .then_with(|| b.1.updated_at.cmp(&a.1.updated_at))
        });
        scored.into_iter().take(40).map(|(_, e)| e).collect()
    }

    pub fn execute_vault_picker_primary(
        &mut self,
        entry: VaultEntry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.active_modal = None;
        match self.vault_picker_ctx {
            VaultPickerContext::Terminal => match entry.kind {
                VaultEntryKind::Secret => {
                    self.fill_vault_secret_to_terminal(&entry.id, true, window, cx);
                }
                VaultEntryKind::Command => {
                    self.send_vault_command_to_terminal(entry, false, window, cx);
                }
                VaultEntryKind::Note => {
                    self.copy_vault_plain(&entry.id, "笔记正文", entry.content, cx);
                }
                VaultEntryKind::Link => {
                    self.copy_vault_plain(&entry.id, "链接 URL", entry.target, cx);
                }
            },
            VaultPickerContext::Agent => {
                self.attach_vault_entry_to_agent(entry, window, cx);
            }
            VaultPickerContext::General => match entry.kind {
                VaultEntryKind::Secret => {
                    self.copy_vault_secret(&entry.id, cx);
                }
                VaultEntryKind::Command => {
                    self.copy_vault_plain(&entry.id, "命令", entry.content, cx);
                }
                VaultEntryKind::Note => {
                    self.copy_vault_plain(&entry.id, "笔记正文", entry.content, cx);
                }
                VaultEntryKind::Link => {
                    self.copy_vault_plain(&entry.id, "链接 URL", entry.target, cx);
                }
            },
        }
    }

    pub fn confirm_vault_picker_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let items = self.filtered_vault_picker_entries(cx);
        let idx = self.vault_picker_selection.clamped(items.len());
        if let Some(entry) = items.into_iter().nth(idx) {
            self.execute_vault_picker_primary(entry, window, cx);
        }
    }

    pub fn fill_vault_secret_to_terminal(
        &mut self,
        entry_id: &str,
        submit_enter: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let secret = match self.service.load_vault_secret(entry_id) {
            Ok(Some(p)) if !p.primary.is_empty() => p.primary,
            Ok(_) => {
                self.show_toast("该凭证未保存密码内容", cx);
                return;
            }
            Err(err) => {
                self.show_toast(format!("读取加密密码失败：{err}"), cx);
                return;
            }
        };
        let has_terminal_tab = self.terminal.read(cx).has_active_terminal();
        if !has_terminal_tab {
            self.show_toast("当前没有打开的终端，已复制密码到剪贴板", cx);
            cx.write_to_clipboard(ClipboardItem::new_string(secret));
            self.service.record_vault_use(entry_id);
            return;
        }
        let result = self.terminal.update(cx, |view, cx| {
            view.send_secret_to_active(&secret, submit_enter, window, cx)
        });
        match result {
            Ok(()) => {
                self.service.record_vault_use(entry_id);
                if self.domain == DomainTab::Vault {
                    self.domain = DomainTab::Terminal;
                }
                self.show_toast("已安全写入终端 PTY（未经过剪贴板）", cx);
            }
            Err(err) => self.show_toast(format!("写入终端失败：{err}"), cx),
        }
        cx.notify();
    }

    pub fn send_vault_command_to_terminal(
        &mut self,
        entry: VaultEntry,
        execute: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let vars = extract_command_variables(&entry.content);
        if !vars.is_empty() {
            self.vault_var_inputs.clear();
            for var in &vars {
                let placeholder = format!("输入 {var} 的值...");
                let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
                self.vault_var_inputs.push((var.clone(), input));
            }
            if let Some((_, first)) = self.vault_var_inputs.first() {
                first.update(cx, |s, cx| s.focus(window, cx));
            }
            self.active_modal = Some(ActiveModal::VaultCommandVars { entry, execute });
            cx.notify();
            return;
        }
        self.dispatch_rendered_command_to_terminal(&entry.id, &entry.content, execute, window, cx);
    }

    pub fn dispatch_rendered_command_to_terminal(
        &mut self,
        entry_id: &str,
        rendered_cmd: &str,
        execute: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let has_terminal_tab = self.terminal.read(cx).has_active_terminal();
        if !has_terminal_tab {
            cx.write_to_clipboard(ClipboardItem::new_string(rendered_cmd.to_owned()));
            self.service.record_vault_use(entry_id);
            self.show_toast("当前没有活动终端，已复制命令到剪贴板", cx);
            return;
        }
        let result = self.terminal.update(cx, |view, cx| {
            view.send_command_to_active(rendered_cmd, execute, window, cx)
        });
        match result {
            Ok(()) => {
                self.service.record_vault_use(entry_id);
                if self.domain == DomainTab::Vault {
                    self.domain = DomainTab::Terminal;
                }
                self.show_toast(
                    if execute {
                        "已发送命令到终端并执行"
                    } else {
                        "已填入终端（按 Enter 执行）"
                    },
                    cx,
                );
            }
            Err(err) => self.show_toast(format!("发送到终端失败：{err}"), cx),
        }
        cx.notify();
    }

    pub fn attach_vault_entry_to_agent(
        &mut self,
        entry: VaultEntry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if entry.kind == VaultEntryKind::Secret {
            if entry.env.is_some_and(VaultEnv::requires_ai_confirm) {
                self.active_modal = Some(ActiveModal::ConfirmProdVaultForAgent { entry });
                cx.notify();
                return;
            }
            self.attach_vault_secret_confirmed(entry, window, cx);
            return;
        }

        // Non-secret entries (Command / Note / Link) are inserted into the composer so the user
        // can edit or add context before sending.
        let snippet = aio_workbench::format_vault_entry_for_agent(&entry, None);
        self.composer.update(cx, |st, cx| {
            let cur = st.value().to_string();
            let next = if cur.trim().is_empty() {
                snippet
            } else {
                format!("{}\n\n{snippet}", cur.trim_end())
            };
            st.set_value(next, window, cx);
            st.focus(window, cx);
        });
        self.service.record_vault_use(&entry.id);
        if self.domain != DomainTab::Agent && !(self.domain == DomainTab::Code && self.code_agent_split_open) {
            self.domain = DomainTab::Agent;
        }
        self.show_toast(format!("已插入「{}」到 AI 对话框", entry.title), cx);
        cx.notify();
    }

    pub fn attach_vault_secret_confirmed(
        &mut self,
        entry: VaultEntry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.active_modal = None;
        if !self.pending_vault_refs.iter().any(|e| e.id == entry.id) {
            self.pending_vault_refs.push(entry.clone());
        }
        if self.domain != DomainTab::Agent
            && !(self.domain == DomainTab::Code && self.code_agent_split_open)
        {
            self.domain = DomainTab::Agent;
        }
        self.composer.update(cx, |st, cx| st.focus(window, cx));
        self.show_toast(
            format!("已脱敏挂载凭证「{}」（发送时自动提供给 AI）", entry.title),
            cx,
        );
        cx.notify();
    }

    pub fn copy_vault_secret(&mut self, entry_id: &str, cx: &mut Context<Self>) {
        match self.service.load_vault_secret(entry_id) {
            Ok(Some(p)) if !p.primary.is_empty() => {
                cx.write_to_clipboard(ClipboardItem::new_string(p.primary));
                self.service.record_vault_use(entry_id);
                self.show_toast("已复制密码到剪贴板", cx);
            }
            Ok(_) => self.show_toast("该条目未保存主密码", cx),
            Err(err) => self.show_toast(format!("读取密码失败：{err}"), cx),
        }
    }

    pub fn copy_vault_plain(
        &mut self,
        entry_id: &str,
        label: &str,
        text: String,
        cx: &mut Context<Self>,
    ) {
        if text.is_empty() {
            return;
        }
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.service.record_vault_use(entry_id);
        self.show_toast(format!("已复制{label}"), cx);
    }

    pub fn open_external_url(&mut self, url: &str, cx: &mut Context<Self>) {
        let trimmed = url.trim();
        if trimmed.is_empty() {
            return;
        }
        let target = if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
            trimmed.to_owned()
        } else {
            format!("https://{trimmed}")
        };
        #[cfg(target_os = "windows")]
        let spawn_res = std::process::Command::new("cmd")
            .args(["/C", "start", "", &target])
            .spawn();
        #[cfg(target_os = "macos")]
        let spawn_res = std::process::Command::new("open").arg(&target).spawn();
        #[cfg(target_os = "linux")]
        let spawn_res = std::process::Command::new("xdg-open").arg(&target).spawn();

        if let Err(err) = spawn_res {
            cx.write_to_clipboard(ClipboardItem::new_string(target));
            self.show_toast(format!("无法直接打开浏览器（已复制链接）：{err}"), cx);
        }
    }

    pub(super) fn render_vault_picker_modal(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let items = self.filtered_vault_picker_entries(cx);
        let active_idx = self.vault_picker_selection.clamped(items.len());
        let ctx_hint = self.vault_picker_ctx.hint_text();

        div()
            .w(px(ModalSize::Lg.width_px()))
            .max_w(px(720.0))
            .max_h(px(560.0))
            .rounded_2xl()
            .bg(c(BG_PANEL))
            .border_1()
            .border_color(c(BORDER_STRONG))
            .shadow(modal_shadow())
            .overflow_hidden()
            .flex()
            .flex_col()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .px_4()
                    .py_3()
                    .border_b_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(icon(IconName::BookOpen, 15.0).text_color(c(ACCENT_BLUE)))
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(c(TEXT_PRIMARY))
                                    .child("知识库快捷调用"),
                            )
                            .child(
                                div()
                                    .px_1p5()
                                    .py(px(1.0))
                                    .rounded_sm()
                                    .bg(c(BG_CARD))
                                    .border_1()
                                    .border_color(c(BORDER_SUBTLE))
                                    .text_size(fs(10.0))
                                    .text_color(c(TEXT_MUTED))
                                    .child("Ctrl+Shift+K"),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .child(
                                action_button("vault-picker-open-page")
                                    .icon(IconName::Plus)
                                    .label("新建 / 管理")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.active_modal = None;
                                        this.select_domain(DomainTab::Vault, window, cx);
                                        this.vault.update(cx, |v, cx| {
                                            v.start_new_entry(VaultEntryKind::Secret, window, cx);
                                        });
                                    })),
                            )
                            .child(
                                icon_button("vault-picker-close")
                                    .icon(IconName::X)
                                    .on_click(cx.listener(|this, _, _, cx| this.close_modal(cx))),
                            ),
                    ),
            )
            .child(
                div()
                    .px_4()
                    .py_2p5()
                    .border_b_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        Input::new(&self.vault_picker_input)
                            .h(px(34.0))
                            .px_3()
                            .bg(c(crate::theme::BG_CANVAS))
                            .text_size(fs(13.0))
                            .cleanable(true)
                            .prefix(icon(IconName::Search, 13.0).text_color(c(TEXT_MUTED))),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .child(picker_kind_chip("全部", None, self.vault_picker_kind.is_none(), cx))
                            .children(VaultEntryKind::ALL.into_iter().map(|k| {
                                picker_kind_chip(
                                    k.short_label_zh(),
                                    Some(k),
                                    self.vault_picker_kind == Some(k),
                                    cx,
                                )
                            })),
                    ),
            )
            .child(
                div()
                    .id("vault-picker-list")
                    .flex_1()
                    .min_h(px(220.0))
                    .max_h(px(360.0))
                    .overflow_y_scroll()
                    .p_2()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .when(items.is_empty(), |d| {
                        d.child(
                            div()
                                .py_10()
                                .text_center()
                                .text_xs()
                                .text_color(c(TEXT_MUTED))
                                .child("没有匹配的知识库条目，点击右上角「新建 / 管理」添加"),
                        )
                    })
                    .children(items.into_iter().enumerate().map(|(idx, entry)| {
                        let selected = idx == active_idx;
                        let (ic, ic_color) = kind_icon(entry.kind);
                        let entry_primary = entry.clone();
                        let entry_tty = entry.clone();
                        let entry_agent = entry.clone();
                        let entry_copy = entry.clone();
                        let sub = picker_subtitle(&entry);

                        div()
                            .id(SharedString::from(format!("vp-item-{idx}")))
                            .px_3()
                            .py_2()
                            .rounded_lg()
                            .cursor_pointer()
                            .bg(if selected { c(BG_ACTIVE) } else { c(BG_PANEL) })
                            .hover(|s| {
                                s.bg(if selected { c(BG_ACTIVE) } else { c(BG_HOVER) })
                            })
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_3()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.execute_vault_picker_primary(
                                    entry_primary.clone(),
                                    window,
                                    cx,
                                );
                            }))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .gap_2p5()
                                    .child(icon(ic, 14.0).text_color(c(ic_color)))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .flex()
                                            .flex_col()
                                            .gap_0p5()
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap_1p5()
                                                    .child(
                                                        div()
                                                            .min_w_0()
                                                            .truncate()
                                                            .text_size(fs(12.5))
                                                            .font_weight(FontWeight::MEDIUM)
                                                            .text_color(c(TEXT_PRIMARY))
                                                            .child(entry.title.clone()),
                                                    )
                                                    .when_some(entry.env, |b, env| {
                                                        let (bg, border, fg) =
                                                            env_badge_colors(env);
                                                        b.child(
                                                            div()
                                                                .flex_shrink_0()
                                                                .px_1()
                                                                .py(px(0.5))
                                                                .rounded_sm()
                                                                .bg(c(bg))
                                                                .border_1()
                                                                .border_color(c(border))
                                                                .text_size(fs(9.5))
                                                                .text_color(c(fg))
                                                                .child(env.badge_text()),
                                                        )
                                                    }),
                                            )
                                            .when(!sub.is_empty(), |col| {
                                                col.child(
                                                    div()
                                                        .min_w_0()
                                                        .truncate()
                                                        .text_size(fs(11.0))
                                                        .text_color(c(TEXT_MUTED))
                                                        .child(sub),
                                                )
                                            }),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation();
                                    })
                                    .when(
                                        (entry.kind == VaultEntryKind::Secret && entry.has_secret)
                                            || entry.kind == VaultEntryKind::Command,
                                        |row| {
                                            row.child(
                                                div()
                                                    .id(SharedString::from(format!(
                                                        "vp-tty-{idx}"
                                                    )))
                                                    .px_2()
                                                    .py(px(2.5))
                                                    .rounded_md()
                                                    .bg(c(BG_CARD))
                                                    .border_1()
                                                    .border_color(c(BORDER_SUBTLE))
                                                    .hover(|s| {
                                                        s.border_color(c(ACCENT_BLUE))
                                                            .bg(c(ACCENT_BLUE_BG))
                                                    })
                                                    .text_size(fs(10.5))
                                                    .text_color(c(TEXT_SECONDARY))
                                                    .tooltip(tip(
                                                        if entry.kind == VaultEntryKind::Secret {
                                                            "直接写入终端 PTY 并回车（不进剪贴板）"
                                                        } else {
                                                            "发送到终端（不自动回车）"
                                                        },
                                                    ))
                                                    .on_click(cx.listener(
                                                        move |this, _, window, cx| {
                                                            this.active_modal = None;
                                                            if entry_tty.kind
                                                                == VaultEntryKind::Secret
                                                            {
                                                                this.fill_vault_secret_to_terminal(
                                                                    &entry_tty.id,
                                                                    true,
                                                                    window,
                                                                    cx,
                                                                );
                                                            } else {
                                                                this.send_vault_command_to_terminal(
                                                                    entry_tty.clone(),
                                                                    false,
                                                                    window,
                                                                    cx,
                                                                );
                                                            }
                                                        },
                                                    ))
                                                    .child("终端"),
                                            )
                                        },
                                    )
                                    .child(
                                        div()
                                            .id(SharedString::from(format!("vp-agent-{idx}")))
                                            .px_2()
                                            .py(px(2.5))
                                            .rounded_md()
                                            .bg(c(BG_CARD))
                                            .border_1()
                                            .border_color(c(BORDER_SUBTLE))
                                            .hover(|s| {
                                                s.border_color(c(ACCENT_AMBER))
                                                    .bg(c(ACCENT_AMBER_BG))
                                            })
                                            .text_size(fs(10.5))
                                            .text_color(c(TEXT_SECONDARY))
                                            .tooltip(tip("引用到当前 AI 对话（凭证自动脱敏）"))
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.active_modal = None;
                                                this.attach_vault_entry_to_agent(
                                                    entry_agent.clone(),
                                                    window,
                                                    cx,
                                                );
                                            }))
                                            .child("AI"),
                                    )
                                    .child(
                                        div()
                                            .id(SharedString::from(format!("vp-copy-{idx}")))
                                            .px_2()
                                            .py(px(2.5))
                                            .rounded_md()
                                            .bg(c(BG_CARD))
                                            .border_1()
                                            .border_color(c(BORDER_SUBTLE))
                                            .hover(|s| s.border_color(c(BORDER_STRONG)))
                                            .text_size(fs(10.5))
                                            .text_color(c(TEXT_SECONDARY))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.active_modal = None;
                                                match entry_copy.kind {
                                                    VaultEntryKind::Secret => {
                                                        this.copy_vault_secret(&entry_copy.id, cx);
                                                    }
                                                    VaultEntryKind::Command => {
                                                        this.copy_vault_plain(
                                                            &entry_copy.id,
                                                            "命令",
                                                            entry_copy.content.clone(),
                                                            cx,
                                                        );
                                                    }
                                                    VaultEntryKind::Note => {
                                                        this.copy_vault_plain(
                                                            &entry_copy.id,
                                                            "笔记",
                                                            entry_copy.content.clone(),
                                                            cx,
                                                        );
                                                    }
                                                    VaultEntryKind::Link => {
                                                        this.copy_vault_plain(
                                                            &entry_copy.id,
                                                            "链接",
                                                            entry_copy.target.clone(),
                                                            cx,
                                                        );
                                                    }
                                                }
                                            }))
                                            .child("复制"),
                                    ),
                            )
                    })),
            )
            .child(
                div()
                    .px_4()
                    .py_2()
                    .border_t_1()
                    .border_color(c(BORDER_SUBTLE))
                    .bg(c(BG_CHROME))
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_size(fs(11.0))
                    .text_color(c(TEXT_MUTED))
                    .child(ctx_hint)
                    .child("↑↓ 选择 · Enter 执行 · Esc 关闭"),
            )
    }

    pub(super) fn render_vault_command_vars_modal(
        &self,
        entry: VaultEntry,
        _default_execute: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let mut values = HashMap::new();
        for (name, input) in &self.vault_var_inputs {
            let v = input.read(cx).value().to_string();
            if !v.is_empty() {
                values.insert(name.clone(), v);
            }
        }
        let preview = render_command_template(&entry.content, &values);
        let entry_id_send = entry.id.clone();
        let entry_id_exec = entry.id.clone();
        let entry_id_copy = entry.id.clone();
        let cmd_send = preview.clone();
        let cmd_exec = preview.clone();
        let cmd_copy = preview.clone();

        div()
            .w(px(ModalSize::Md.width_px()))
            .rounded_2xl()
            .bg(c(BG_PANEL))
            .border_1()
            .border_color(c(BORDER_STRONG))
            .shadow(modal_shadow())
            .overflow_hidden()
            .flex()
            .flex_col()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(self.render_modal_header(
                "填写命令参数",
                Some(entry.title.clone()),
                "vault-vars-close",
                cx,
            ))
            .child(
                div()
                    .p_5()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .children(self.vault_var_inputs.iter().map(|(name, input)| {
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_size(fs(11.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(c(TEXT_SECONDARY))
                                    .child(format!("{{{{{name}}}}}")),
                            )
                            .child(
                                Input::new(input)
                                    .h(px(34.0))
                                    .px_3()
                                    .bg(c(crate::theme::BG_CANVAS))
                                    .text_size(fs(13.0)),
                            )
                    }))
                    .child(
                        div()
                            .mt_1()
                            .p_3()
                            .rounded_lg()
                            .bg(c(BG_INPUT))
                            .border_1()
                            .border_color(c(BORDER_SUBTLE))
                            .font_family("JetBrains Mono")
                            .text_size(fs(12.0))
                            .text_color(c(TEXT_PRIMARY))
                            .child(preview),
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
                        action_button("vault-vars-copy")
                            .icon(IconName::Copy)
                            .label("复制")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.active_modal = None;
                                this.copy_vault_plain(&entry_id_copy, "命令", cmd_copy.clone(), cx);
                            })),
                    )
                    .child(
                        Button::new("vault-vars-send")
                            .small()
                            .primary()
                            .icon(IconName::Terminal)
                            .label("填入终端")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.active_modal = None;
                                this.dispatch_rendered_command_to_terminal(
                                    &entry_id_send,
                                    &cmd_send,
                                    false,
                                    window,
                                    cx,
                                );
                            })),
                    )
                    .child(
                        Button::new("vault-vars-exec")
                            .small()
                            .label("填入并执行 ↵")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.active_modal = None;
                                this.dispatch_rendered_command_to_terminal(
                                    &entry_id_exec,
                                    &cmd_exec,
                                    true,
                                    window,
                                    cx,
                                );
                            })),
                    ),
            )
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
                "确认向 AI 发送生产环境凭证",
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
                            .border_color(c(0x5A232B))
                            .flex()
                            .items_start()
                            .gap_2()
                            .child(icon(IconName::TriangleAlert, 15.0).text_color(c(ACCENT_RED)))
                            .child(
                                div()
                                    .flex_1()
                                    .text_xs()
                                    .text_color(c(0xFF9DA5))
                                    .child("该凭证标记为【生产环境 (PROD)】。确认挂载后，虽然聊天界面会脱敏折叠显示，但发送消息时完整账密会提交给当前 AI 模型执行任务。"),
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
                        Button::new("vault-prod-confirm")
                            .small()
                            .danger()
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

fn picker_kind_chip(
    label: &'static str,
    kind: Option<VaultEntryKind>,
    active: bool,
    cx: &mut Context<AioApp>,
) -> AnyElement {
    div()
        .id(SharedString::from(format!("vp-kind-{label}")))
        .px_2()
        .py(px(2.5))
        .rounded_md()
        .cursor_pointer()
        .bg(if active { c(ACCENT_BLUE_BG) } else { c(BG_CARD) })
        .border_1()
        .border_color(if active {
            c(ACCENT_BLUE)
        } else {
            c(BORDER_SUBTLE)
        })
        .text_size(fs(11.0))
        .text_color(if active {
            c(0x97C4FF)
        } else {
            c(TEXT_SECONDARY)
        })
        .on_click(cx.listener(move |this, _, _, cx| {
            this.vault_picker_kind = kind;
            this.vault_picker_selection.reset();
            cx.notify();
        }))
        .child(label)
        .into_any_element()
}

fn picker_subtitle(entry: &VaultEntry) -> String {
    match entry.kind {
        VaultEntryKind::Secret => {
            let mut parts = Vec::new();
            if !entry.username.is_empty() {
                parts.push(entry.username.clone());
            }
            if !entry.target.is_empty() {
                parts.push(entry.target.clone());
            }
            if let Some(binding) = &entry.terminal_binding {
                parts.push(binding.display_label());
            }
            parts.join(" · ")
        }
        VaultEntryKind::Command => entry.content.lines().next().unwrap_or_default().trim().to_owned(),
        VaultEntryKind::Note => entry
            .content
            .lines()
            .find(|l| !l.trim().is_empty())
            .unwrap_or_default()
            .trim()
            .to_owned(),
        VaultEntryKind::Link => entry.target.clone(),
    }
}
