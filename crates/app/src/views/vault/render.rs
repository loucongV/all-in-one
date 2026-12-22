//! Global Quick Snippets & Encrypted Secrets Modal rendered on demand from `AioApp`
//! (`Ctrl+Shift+K`, Wiki sidebar trigger, Wiki `secret://` badges, Terminal `sudo` banner,
//! Agent composer `+` menu).
//!
//! Layout (`860 × 580` centered two-column modal):
//! - Left column (`268px`): live search, environment filter pills, scrollable list (plain & encrypted)
//! - Right column (`flex_1`): detail view (context-aware quick actions + clean content card)
//!   OR streamlined create/edit form (Title + Content textarea + Encryption tag toggle + collapsible More)

use aio_workbench::{VaultEntry, VaultEntryKind, VaultEnv, VaultTerminalBinding};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, Context, Entity, FontWeight, InteractiveElement, IntoElement, MouseButton,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, Window, div, px,
};
use gpui_component::Sizable as _;
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Input, Textarea, TextareaState};
use gpui_component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_component::text::TextView;
use std::collections::BTreeSet;

use super::{VaultEvent, VaultView};
use crate::theme::{
    ACCENT_AMBER, ACCENT_AMBER_BG, ACCENT_BLUE, ACCENT_BLUE_BG, ACCENT_GREEN_BG, ACCENT_RED,
    ACCENT_RED_BG, BG_ACTIVE, BG_CANVAS, BG_CARD, BG_CHROME, BG_HOVER, BG_INPUT, BG_PANEL,
    BORDER_STRONG, BORDER_SUBTLE, IconName, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY,
    action_button, c, compact_danger_button, field_input, fs, icon, icon_button,
    matched_dropdown_menu, primary_button, search_input, secondary_button,
};
use crate::views::modals::modal_shadow;
use crate::views::modals::vault_picker::VaultPickerContext;
use crate::views::workspace_sidebar::SidebarLayout;

fn env_badge_colors(env: VaultEnv) -> (u32, u32, u32) {
    match env {
        VaultEnv::Local => (BG_HOVER, BORDER_STRONG, TEXT_SECONDARY),
        VaultEnv::Dev => (ACCENT_BLUE_BG, 0x264470, 0x97C4FF),
        VaultEnv::Test => (ACCENT_GREEN_BG, 0x1E4B32, 0x86E3AD),
        VaultEnv::Staging => (ACCENT_AMBER_BG, 0x4A3A18, ACCENT_AMBER),
        VaultEnv::Prod => (ACCENT_RED_BG, 0x5A232B, 0xFF9DA5),
    }
}

impl VaultView {
    pub fn render_workspace(
        &mut self,
        sidebar: Option<SidebarLayout>,
        ai_split_pane: Option<AnyElement>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        self.render_wiki_workspace(sidebar, ai_split_pane, window, cx)
    }

    pub fn render_secrets_modal(
        &self,
        ctx: VaultPickerContext,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let total = self.secret_count();
        let ctx_dot_col = match ctx {
            VaultPickerContext::Terminal => ACCENT_BLUE,
            VaultPickerContext::Agent | VaultPickerContext::General => ACCENT_AMBER,
        };
        let ctx_hint = ctx.hint_text();

        div()
            .id("secrets-vault-modal")
            .w(px(860.0))
            .max_w(px(920.0))
            .h(px(580.0))
            .max_h(px(640.0))
            .rounded_2xl()
            .bg(c(BG_CANVAS))
            .border_1()
            .border_color(c(BORDER_STRONG))
            .shadow(modal_shadow())
            .overflow_hidden()
            .flex()
            .flex_col()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                // Clean modal header
                div()
                    .h(px(52.0))
                    .px_5()
                    .bg(c(BG_CHROME))
                    .border_b_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2p5()
                            .child(
                                div()
                                    .size(px(28.0))
                                    .rounded_lg()
                                    .bg(c(BG_CARD))
                                    .border_1()
                                    .border_color(c(BORDER_SUBTLE))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(
                                        icon(IconName::KeyRound, 13.5).text_color(c(TEXT_PRIMARY)),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(fs(14.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(c(TEXT_PRIMARY))
                                    .child("常用片段与凭据"),
                            )
                            .when(total > 0, |row| {
                                row.child(
                                    div()
                                        .px_1p5()
                                        .py(px(1.0))
                                        .rounded_full()
                                        .bg(c(BG_CARD))
                                        .border_1()
                                        .border_color(c(BORDER_SUBTLE))
                                        .text_size(fs(10.5))
                                        .text_color(c(TEXT_MUTED))
                                        .child(total.to_string()),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                secondary_button("secrets-modal-new")
                                    .icon(IconName::Plus)
                                    .label("新建")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.start_new_secret(window, cx);
                                    })),
                            )
                            .child(
                                icon_button("secrets-modal-close")
                                    .icon(IconName::X)
                                    .tooltip("关闭 (Esc)")
                                    .on_click(cx.listener(|_, _, _, cx| {
                                        cx.emit(VaultEvent::CloseSecretsModal);
                                    })),
                            ),
                    ),
            )
            .child(
                // Two-column body: Left list | Right detail or compact form
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .overflow_hidden()
                    .child(self.render_modal_left_list(cx))
                    .child(self.render_modal_right_pane(ctx, cx)),
            )
            .child(
                // Whisper-quiet footer spanning full modal width
                div()
                    .h(px(34.0))
                    .px_5()
                    .bg(c(BG_CHROME))
                    .border_t_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_4()
                    .child(
                        div()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .size(px(6.0))
                                    .rounded_full()
                                    .bg(c(ctx_dot_col)),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(fs(11.0))
                                    .text_color(c(TEXT_MUTED))
                                    .child(ctx_hint),
                            ),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap_3()
                            .text_size(fs(10.5))
                            .text_color(c(TEXT_MUTED))
                            .child("↑↓ 选择")
                            .child("Enter 快捷调用")
                            .child("Esc 关闭"),
                    ),
            )
            .into_any_element()
    }

    fn render_modal_left_list(&self, cx: &mut Context<Self>) -> AnyElement {
        let items = self.filtered_secrets(cx);
        let total = self.secret_count();
        let active_env = self.env_filter;
        let selected_id = self.selected_id.as_deref();

        let present_envs: Vec<VaultEnv> = VaultEnv::ALL
            .into_iter()
            .filter(|env| self.entries.iter().any(|e| e.env == Some(*env)))
            .collect();

        div()
            .w(px(268.0))
            .flex_shrink_0()
            .h_full()
            .bg(c(BG_CHROME))
            .border_r_1()
            .border_color(c(BORDER_SUBTLE))
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(div().px_3().pt_3().pb_2().child(search_input(&self.search_input)))
            .when(!present_envs.is_empty(), |col| {
                col.child(
                    div()
                        .px_3()
                        .pb_2p5()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_1p5()
                        .child(self.render_env_pill("全部", None, active_env.is_none(), cx))
                        .children(present_envs.into_iter().map(|env| {
                            self.render_env_pill(
                                env.label_zh(),
                                Some(env),
                                active_env == Some(env),
                                cx,
                            )
                        })),
                )
            })
            .child(
                div()
                    .id("secrets-modal-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px_2p5()
                    .pb_3()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .when(items.is_empty(), |list| {
                        list.child(
                            div()
                                .px_2()
                                .py_6()
                                .text_center()
                                .text_size(fs(11.5))
                                .text_color(c(TEXT_MUTED))
                                .child(if total == 0 {
                                    "暂无片段或凭据"
                                } else {
                                    "没有匹配的条目"
                                }),
                        )
                    })
                    .children(items.into_iter().map(|entry| {
                        let is_selected = !self.editing && selected_id == Some(entry.id.as_str());
                        self.render_secret_list_row(entry, is_selected, cx)
                    })),
            )
            .into_any_element()
    }

    fn render_env_pill(
        &self,
        label: &'static str,
        target: Option<VaultEnv>,
        active: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .id(SharedString::from(format!("sec-env-{label}")))
            .px_2p5()
            .py(px(2.0))
            .rounded_full()
            .cursor_pointer()
            .bg(if active { c(ACCENT_BLUE_BG) } else { c(BG_PANEL) })
            .border_1()
            .border_color(if active {
                c(0x264470)
            } else {
                c(BORDER_SUBTLE)
            })
            .hover(|s| {
                s.bg(if active {
                    c(ACCENT_BLUE_BG)
                } else {
                    c(BG_HOVER)
                })
            })
            .text_size(fs(10.5))
            .text_color(if active {
                c(0x97C4FF)
            } else {
                c(TEXT_SECONDARY)
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                this.env_filter = target;
                cx.notify();
            }))
            .child(label)
            .into_any_element()
    }

    fn render_secret_list_row(
        &self,
        entry: VaultEntry,
        selected: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = entry.id.clone();
        let is_encrypted = entry.kind == VaultEntryKind::Secret;
        let subtitle = entry_subtitle(&entry);
        let env_badge = entry.env.map(|env| {
            let (bg, border, fg) = env_badge_colors(env);
            (env.label_zh(), bg, border, fg)
        });

        let (tile_bg, tile_border, tile_icon, tile_fg) = if is_encrypted {
            if selected {
                (ACCENT_AMBER_BG, 0x4A3A18, IconName::Lock, ACCENT_AMBER)
            } else {
                (BG_PANEL, BORDER_SUBTLE, IconName::Lock, TEXT_MUTED)
            }
        } else if selected {
            (ACCENT_BLUE_BG, 0x264470, IconName::Terminal, ACCENT_BLUE)
        } else {
            (BG_PANEL, BORDER_SUBTLE, IconName::Terminal, TEXT_MUTED)
        };

        div()
            .id(SharedString::from(format!("sec-row-{}", entry.id)))
            .px_2p5()
            .py_2p5()
            .rounded_lg()
            .cursor_pointer()
            .bg(if selected { c(BG_CARD) } else { c(0x00000000) })
            .border_1()
            .border_color(if selected {
                c(BORDER_STRONG)
            } else {
                c(0x00000000)
            })
            .hover(|s| s.bg(if selected { c(BG_CARD) } else { c(BG_HOVER) }))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.select_secret(id.clone(), cx);
            }))
            .flex()
            .items_center()
            .gap_2p5()
            .child(
                div()
                    .size(px(28.0))
                    .flex_shrink_0()
                    .rounded_md()
                    .bg(c(tile_bg))
                    .border_1()
                    .border_color(c(tile_border))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon(tile_icon, 12.0).text_color(c(tile_fg))),
            )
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
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(fs(12.5))
                                    .font_weight(if selected {
                                        FontWeight::MEDIUM
                                    } else {
                                        FontWeight::NORMAL
                                    })
                                    .text_color(if selected {
                                        c(TEXT_PRIMARY)
                                    } else {
                                        c(TEXT_SECONDARY)
                                    })
                                    .child(entry.title),
                            )
                            .when(entry.pinned, |row| {
                                row.child(icon(IconName::Pin, 10.5).text_color(c(ACCENT_AMBER)))
                            })
                            .when_some(env_badge, |row, (lbl, bg, border, fg)| {
                                row.child(
                                    div()
                                        .px_1p5()
                                        .py(px(0.5))
                                        .rounded_full()
                                        .bg(c(bg))
                                        .border_1()
                                        .border_color(c(border))
                                        .text_size(fs(9.5))
                                        .text_color(c(fg))
                                        .child(lbl),
                                )
                            }),
                    )
                    .when(!subtitle.is_empty(), |col| {
                        col.child(
                            div()
                                .truncate()
                                .when(!is_encrypted, |d| d.font_family("JetBrains Mono"))
                                .text_size(fs(11.0))
                                .text_color(c(TEXT_MUTED))
                                .child(subtitle),
                        )
                    }),
            )
            .into_any_element()
    }

    fn render_modal_right_pane(
        &self,
        ctx: VaultPickerContext,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.editing {
            return self.render_modal_secret_form(cx);
        }
        if let Some(entry) = self.selected_secret() {
            return self.render_modal_secret_detail(&entry, ctx, cx);
        }
        self.render_modal_empty_pane(cx)
    }

    fn render_modal_empty_pane(&self, cx: &mut Context<Self>) -> AnyElement {
        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .bg(c(BG_CANVAS))
            .flex()
            .items_center()
            .justify_center()
            .p_6()
            .child(
                div()
                    .max_w(px(380.0))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .size(px(44.0))
                            .rounded_xl()
                            .bg(c(BG_PANEL))
                            .border_1()
                            .border_color(c(BORDER_SUBTLE))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon(IconName::KeyRound, 18.0).text_color(c(TEXT_SECONDARY))),
                    )
                    .child(
                        div()
                            .text_size(fs(14.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(TEXT_PRIMARY))
                            .child("暂无片段或凭据"),
                    )
                    .child(
                        div()
                            .text_center()
                            .text_size(fs(12.0))
                            .line_height(px(19.0))
                            .text_color(c(TEXT_MUTED))
                            .child(
                                "集中保存高频命令、常用文本片段与系统加密密码。支持一键复制、填入终端，或在 AI 输入框直接 @ 引用。",
                            ),
                    )
                    .child(
                        div().pt_1().child(
                            primary_button("secrets-empty-new")
                                .icon(IconName::Plus)
                                .label("新建")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.start_new_secret(window, cx);
                                })),
                        ),
                    ),
            )
            .into_any_element()
    }

    fn render_modal_secret_detail(
        &self,
        entry: &VaultEntry,
        ctx: VaultPickerContext,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_encrypted = entry.kind == VaultEntryKind::Secret;
        let is_revealed = is_encrypted && self.revealed_id.as_deref() == Some(entry.id.as_str());
        let revealed = if is_revealed {
            self.revealed_payload.as_ref()
        } else {
            None
        };
        let confirming_delete = self.confirm_delete_id.as_deref() == Some(entry.id.as_str());

        let id_pin = entry.id.clone();
        let id_del = entry.id.clone();
        let id_del_confirm = entry.id.clone();
        let id_fill = entry.id.clone();
        let id_reveal = entry.id.clone();
        let entry_edit = entry.clone();
        let entry_agent = entry.clone();
        let entry_copy = entry.clone();
        let entry_copy_card = entry.clone();
        let title_for_ref = entry.title.clone();

        let env_badge = entry.env.map(|env| {
            let (bg, border, fg) = env_badge_colors(env);
            (env.label_zh(), bg, border, fg)
        });

        let has_value = if is_encrypted {
            entry.has_secret
        } else {
            !entry.content.is_empty()
        };

        let copy_btn = if ctx == VaultPickerContext::General {
            primary_button("sec-quick-copy")
        } else {
            secondary_button("sec-quick-copy")
        }
        .icon(IconName::Copy)
        .label(if is_encrypted { "复制密码" } else { "复制内容" })
        .on_click(cx.listener(move |this, _, _, cx| {
            this.copy_entry_value(&entry_copy, cx);
        }));

        let fill_btn = if ctx == VaultPickerContext::Terminal {
            primary_button("sec-fill-tty")
        } else {
            secondary_button("sec-fill-tty")
        }
        .icon(IconName::Terminal)
        .label("填入终端")
        .on_click(cx.listener(move |_, _, _, cx| {
            cx.emit(VaultEvent::FillSecretToTerminal {
                entry_id: id_fill.clone(),
                submit_enter: is_encrypted,
            });
        }));

        let ai_btn = if ctx == VaultPickerContext::Agent {
            primary_button("sec-attach-ai")
        } else {
            secondary_button("sec-attach-ai")
        }
        .icon(IconName::Sparkles)
        .label("引用给 AI")
        .on_click(cx.listener(move |_, _, _, cx| {
            cx.emit(VaultEvent::AttachEntryToAgent {
                entry: Box::new(entry_agent.clone()),
            });
        }));

        let action_buttons: Vec<AnyElement> = match ctx {
            VaultPickerContext::Agent => {
                let mut btns = vec![ai_btn.into_any_element()];
                if has_value {
                    btns.push(copy_btn.into_any_element());
                    btns.push(fill_btn.into_any_element());
                }
                btns
            }
            VaultPickerContext::Terminal => {
                let mut btns = Vec::new();
                if has_value {
                    btns.push(fill_btn.into_any_element());
                    btns.push(copy_btn.into_any_element());
                }
                btns.push(ai_btn.into_any_element());
                btns
            }
            VaultPickerContext::General => {
                let mut btns = Vec::new();
                if has_value {
                    btns.push(copy_btn.into_any_element());
                    btns.push(fill_btn.into_any_element());
                }
                btns.push(ai_btn.into_any_element());
                btns
            }
        };

        // Optional legacy supplementary fields (preserved only if previously saved)
        let mut legacy_rows: Vec<AnyElement> = Vec::new();
        if !entry.username.trim().is_empty() {
            let id = entry.id.clone();
            let val = entry.username.clone();
            legacy_rows.push(self.detail_kv_row(
                "账号",
                val.clone(),
                false,
                TEXT_PRIMARY,
                !legacy_rows.is_empty(),
                "sec-copy-u",
                move |t, cx| t.copy_plain(&id, "账号", val.clone(), cx),
                cx,
            ));
        }
        if !entry.target.trim().is_empty() {
            let id = entry.id.clone();
            let val = entry.target.clone();
            legacy_rows.push(self.detail_kv_row(
                "目标地址",
                val.clone(),
                true,
                TEXT_PRIMARY,
                !legacy_rows.is_empty(),
                "sec-copy-t",
                move |t, cx| t.copy_plain(&id, "地址", val.clone(), cx),
                cx,
            ));
        }
        for (i, lbl) in entry.extra_secret_labels.iter().enumerate() {
            let id = entry.id.clone();
            let l_copy = lbl.clone();
            let val = revealed
                .and_then(|r| r.extras.iter().find(|f| &f.label == lbl))
                .map(|f| f.value.clone())
                .unwrap_or_else(|| "••••••••".to_owned());
            legacy_rows.push(self.detail_kv_row(
                lbl,
                val,
                true,
                TEXT_PRIMARY,
                !legacy_rows.is_empty(),
                SharedString::from(format!("sec-copy-e-{i}")),
                move |t, cx| t.copy_extra_secret(&id, &l_copy, cx),
                cx,
            ));
        }

        let content_display = if is_encrypted {
            if let Some(payload) = revealed {
                if payload.primary.is_empty() {
                    ("未填写内容".to_owned(), TEXT_MUTED)
                } else {
                    (payload.primary.clone(), TEXT_PRIMARY)
                }
            } else if entry.has_secret {
                ("••••••••••••".to_owned(), TEXT_SECONDARY)
            } else {
                ("未填写内容".to_owned(), TEXT_MUTED)
            }
        } else if entry.content.is_empty() {
            ("未填写内容".to_owned(), TEXT_MUTED)
        } else {
            (entry.content.clone(), TEXT_PRIMARY)
        };

        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .bg(c(BG_CANVAS))
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(
                // Hero header
                div()
                    .px_6()
                    .pt_5()
                    .pb_4()
                    .border_b_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex_shrink_0()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .child(
                        div()
                            .flex()
                            .items_start()
                            .justify_between()
                            .gap_3()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .gap_3()
                                    .child(
                                        div()
                                            .size(px(40.0))
                                            .flex_shrink_0()
                                            .rounded_xl()
                                            .bg(c(BG_PANEL))
                                            .border_1()
                                            .border_color(c(BORDER_SUBTLE))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .child(if is_encrypted {
                                                icon(IconName::Lock, 17.0)
                                                    .text_color(c(ACCENT_AMBER))
                                            } else {
                                                icon(IconName::Terminal, 17.0)
                                                    .text_color(c(ACCENT_BLUE))
                                            }),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .flex()
                                            .flex_col()
                                            .gap_1()
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap_2()
                                                    .child(
                                                        div()
                                                            .min_w_0()
                                                            .truncate()
                                                            .text_size(fs(16.0))
                                                            .font_weight(FontWeight::SEMIBOLD)
                                                            .text_color(c(TEXT_PRIMARY))
                                                            .child(entry.title.clone()),
                                                    )
                                                    .when_some(
                                                        env_badge,
                                                        |row, (lbl, bg, border, fg)| {
                                                            row.child(
                                                                div()
                                                                    .px_2()
                                                                    .py(px(1.0))
                                                                    .rounded_full()
                                                                    .bg(c(bg))
                                                                    .border_1()
                                                                    .border_color(c(border))
                                                                    .text_size(fs(10.0))
                                                                    .font_weight(FontWeight::MEDIUM)
                                                                    .text_color(c(fg))
                                                                    .child(lbl),
                                                            )
                                                        },
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap_2()
                                                    .child(if is_encrypted {
                                                        div()
                                                            .px_1p5()
                                                            .py(px(1.0))
                                                            .rounded_md()
                                                            .bg(c(ACCENT_AMBER_BG))
                                                            .border_1()
                                                            .border_color(c(0x4A3A18))
                                                            .flex()
                                                            .items_center()
                                                            .gap_1()
                                                            .text_size(fs(10.5))
                                                            .text_color(c(ACCENT_AMBER))
                                                            .child(icon(IconName::Lock, 10.0))
                                                            .child("系统加密保管")
                                                            .into_any_element()
                                                    } else {
                                                        div()
                                                            .text_size(fs(11.5))
                                                            .text_color(c(TEXT_MUTED))
                                                            .child("明文片段")
                                                            .into_any_element()
                                                    }),
                                            ),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .flex()
                                    .items_center()
                                    .gap_0p5()
                                    .child(
                                        icon_button("sec-pin")
                                            .icon(IconName::Pin)
                                            .tooltip(if entry.pinned { "取消置顶" } else { "置顶" })
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.toggle_pin(&id_pin, cx);
                                            })),
                                    )
                                    .child(
                                        icon_button("sec-edit")
                                            .icon(IconName::Pencil)
                                            .tooltip("编辑")
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.start_edit_entry(&entry_edit, window, cx);
                                            })),
                                    )
                                    .when(!confirming_delete, |row| {
                                        row.child(
                                            icon_button("sec-del")
                                                .icon(IconName::Trash)
                                                .tooltip("删除")
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.confirm_delete_id = Some(id_del.clone());
                                                    cx.notify();
                                                })),
                                        )
                                    })
                                    .when(confirming_delete, |row| {
                                        row.child(
                                            compact_danger_button("sec-del-ok")
                                                .label("确认删除")
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.delete_entry(&id_del_confirm, cx);
                                                })),
                                        )
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .children(action_buttons),
                    ),
            )
            .child(
                div()
                    .id("secret-modal-detail-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px_6()
                    .py_5()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .child(
                        // Single unified Content card
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(section_heading("内容"))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .when(
                                                is_encrypted
                                                    && (entry.has_secret
                                                        || !entry.extra_secret_labels.is_empty()),
                                                |hdr| {
                                                    hdr.child(
                                                        action_button("sec-toggle-reveal")
                                                            .h(px(24.0))
                                                            .text_size(fs(11.5))
                                                            .icon(if is_revealed {
                                                                IconName::EyeOff
                                                            } else {
                                                                IconName::Eye
                                                            })
                                                            .label(if is_revealed {
                                                                "隐藏明文"
                                                            } else {
                                                                "查看明文"
                                                            })
                                                            .on_click(cx.listener(
                                                                move |this, _, _, cx| {
                                                                    this.toggle_reveal_secret(
                                                                        &id_reveal, cx,
                                                                    );
                                                                },
                                                            )),
                                                    )
                                                },
                                            )
                                            .when(is_encrypted, |hdr| {
                                                let title_copy = title_for_ref.clone();
                                                hdr.child(
                                                    icon_button("sec-copy-ref")
                                                        .icon(IconName::Link2)
                                                        .tooltip(format!(
                                                            "复制 Wiki 引用 secret://{title_for_ref}"
                                                        ))
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                this.copy_secret_ref(
                                                                    &title_copy, cx,
                                                                );
                                                            },
                                                        )),
                                                )
                                            })
                                            .when(!is_encrypted && has_value, |hdr| {
                                                hdr.child(
                                                    icon_button("sec-copy-body")
                                                        .icon(IconName::Copy)
                                                        .tooltip("复制内容")
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                this.copy_entry_value(
                                                                    &entry_copy_card,
                                                                    cx,
                                                                );
                                                            },
                                                        )),
                                                )
                                            }),
                                    ),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .px_4()
                                    .py_3()
                                    .rounded_xl()
                                    .bg(c(BG_PANEL))
                                    .border_1()
                                    .border_color(c(BORDER_SUBTLE))
                                    .font_family("JetBrains Mono")
                                    .text_size(fs(12.5))
                                    .line_height(px(20.0))
                                    .text_color(c(content_display.1))
                                    .whitespace_normal()
                                    .child(content_display.0),
                            ),
                    )
                    .when(!legacy_rows.is_empty(), |col| {
                        col.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_2()
                                .child(section_heading("附加字段"))
                                .child(
                                    div()
                                        .rounded_xl()
                                        .bg(c(BG_PANEL))
                                        .border_1()
                                        .border_color(c(BORDER_SUBTLE))
                                        .overflow_hidden()
                                        .flex()
                                        .flex_col()
                                        .children(legacy_rows),
                                ),
                        )
                    })
                    .when(
                        entry.terminal_binding.is_some() || !entry.tags.is_empty(),
                        |col| {
                            col.child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .gap_1p5()
                                    .when_some(entry.terminal_binding.clone(), |row, binding| {
                                        row.child(
                                            div()
                                                .px_2p5()
                                                .py(px(2.5))
                                                .rounded_full()
                                                .bg(c(ACCENT_BLUE_BG))
                                                .border_1()
                                                .border_color(c(0x264470))
                                                .flex()
                                                .items_center()
                                                .gap_1()
                                                .text_size(fs(11.0))
                                                .text_color(c(0x97C4FF))
                                                .child(icon(IconName::Terminal, 10.5))
                                                .child(format!(
                                                    "自动填密 · {}",
                                                    binding.display_label()
                                                )),
                                        )
                                    })
                                    .children(entry.tags.iter().map(|tag| {
                                        div()
                                            .px_2p5()
                                            .py(px(2.5))
                                            .rounded_full()
                                            .bg(c(BG_PANEL))
                                            .border_1()
                                            .border_color(c(BORDER_SUBTLE))
                                            .text_size(fs(11.0))
                                            .text_color(c(TEXT_SECONDARY))
                                            .child(format!("#{tag}"))
                                    })),
                            )
                        },
                    )
                    .when(!entry.notes.trim().is_empty(), |col| {
                        col.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_2()
                                .child(section_heading("备注"))
                                .child(
                                    div()
                                        .px_4()
                                        .py_3()
                                        .rounded_xl()
                                        .bg(c(BG_PANEL))
                                        .border_1()
                                        .border_color(c(BORDER_SUBTLE))
                                        .child(
                                            TextView::markdown(
                                                SharedString::from(format!(
                                                    "sec-notes-{}",
                                                    entry.id
                                                )),
                                                entry.notes.clone(),
                                            )
                                            .selectable(true),
                                        ),
                                ),
                        )
                    }),
            )
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn detail_kv_row(
        &self,
        label: &str,
        value: String,
        mono: bool,
        value_color: u32,
        top_divider: bool,
        btn_id: impl Into<gpui::ElementId>,
        on_copy: impl Fn(&mut Self, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .py_2p5()
            .px_4()
            .when(top_divider, |d| d.border_t_1().border_color(c(BORDER_SUBTLE)))
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .child(
                div()
                    .w(px(92.0))
                    .flex_shrink_0()
                    .text_size(fs(11.5))
                    .text_color(c(TEXT_MUTED))
                    .child(label.to_owned()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .when(mono, |d| d.font_family("JetBrains Mono"))
                    .text_size(fs(12.5))
                    .text_color(c(value_color))
                    .child(value),
            )
            .child(
                icon_button(btn_id)
                    .icon(IconName::Copy)
                    .tooltip("复制")
                    .on_click(cx.listener(move |this, _, _, cx| on_copy(this, cx))),
            )
            .into_any_element()
    }

    /// Streamlined create/edit form: Title + Content textarea + Encryption toggle + collapsible More.
    fn render_modal_secret_form(&self, cx: &mut Context<Self>) -> AnyElement {
        let is_edit = self.editing_id.is_some();
        let encrypted = self.form_encrypted;
        let weak_env = cx.entity().downgrade();
        let weak_bind = cx.entity().downgrade();

        let current_env = self.form_env;
        let (env_text, env_color) = match current_env {
            Some(e) => {
                let (_, _, fg) = env_badge_colors(e);
                (e.label_zh().to_owned(), fg)
            }
            None => ("无".to_owned(), TEXT_MUTED),
        };
        let current_bind = self.form_binding.clone();
        let bind_label = current_bind
            .as_ref()
            .map(VaultTerminalBinding::display_label)
            .unwrap_or_else(|| "不绑定".to_owned());

        let mut binding_choices: Vec<(String, Option<VaultTerminalBinding>)> = vec![
            ("不绑定".to_owned(), None),
            ("全部终端默认密码".to_owned(), Some(VaultTerminalBinding::All)),
            (
                "本地终端 (PowerShell / Shell)".to_owned(),
                Some(VaultTerminalBinding::Local),
            ),
            (
                "WSL 终端 (全部发行版)".to_owned(),
                Some(VaultTerminalBinding::Wsl {
                    distro: String::new(),
                }),
            ),
        ];
        for host in &self.ssh_hosts {
            binding_choices.push((
                format!("SSH · {}", host.name),
                Some(VaultTerminalBinding::SshHost {
                    host_id: host.id.to_string(),
                    label: host.name.clone(),
                }),
            ));
        }

        let env_dropdown = matched_dropdown_menu(
            compact_attr_button("ve-attr-env", "环境", env_text, env_color),
            true,
            180.0,
            move |mut menu, _, _| {
                let weak_none = weak_env.clone();
                menu = menu.item(
                    PopupMenuItem::new("无")
                        .checked(current_env.is_none())
                        .on_click(move |_, _, cx| {
                            let _ = weak_none.update(cx, |this, cx| {
                                this.form_env = None;
                                cx.notify();
                            });
                        }),
                );
                for env in VaultEnv::ALL {
                    let weak = weak_env.clone();
                    menu = menu.item(
                        PopupMenuItem::new(env.label_zh())
                            .checked(current_env == Some(env))
                            .on_click(move |_, _, cx| {
                                let _ = weak.update(cx, |this, cx| {
                                    this.form_env = Some(env);
                                    cx.notify();
                                });
                            }),
                    );
                }
                menu
            },
        );

        let bind_dropdown = matched_dropdown_menu(
            compact_attr_button(
                "ve-attr-bind",
                "自动填密",
                bind_label,
                if current_bind.is_some() {
                    ACCENT_BLUE
                } else {
                    TEXT_MUTED
                },
            ),
            true,
            240.0,
            move |mut menu, _, _| {
                for (lbl, target) in &binding_choices {
                    let weak = weak_bind.clone();
                    let target_clone = target.clone();
                    let checked = &current_bind == target;
                    menu = menu.item(
                        PopupMenuItem::new(lbl.clone())
                            .checked(checked)
                            .on_click(move |_, _, cx| {
                                let _ = weak.update(cx, |this, cx| {
                                    this.form_binding = target_clone.clone();
                                    cx.notify();
                                });
                            }),
                    );
                }
                menu
            },
        );

        let extra_configured_count = usize::from(self.form_env.is_some())
            + usize::from(encrypted && self.form_binding.is_some())
            + usize::from(!self.form_tags.is_empty());

        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .bg(c(BG_CANVAS))
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(
                // Compact form header
                div()
                    .h(px(44.0))
                    .px_5()
                    .border_b_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                icon_button("ve-back")
                                    .icon(IconName::ArrowLeft)
                                    .tooltip("返回 (Esc)")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.cancel_secret_editing(cx);
                                    })),
                            )
                            .child(
                                div()
                                    .text_size(fs(13.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(c(TEXT_PRIMARY))
                                    .child(if is_edit { "编辑" } else { "新建" }),
                            ),
                    )
                    .child(
                        div()
                            .id("ve-pin-toggle")
                            .px_2()
                            .py_1()
                            .rounded_md()
                            .cursor_pointer()
                            .bg(if self.form_pinned {
                                c(ACCENT_AMBER_BG)
                            } else {
                                c(BG_CARD)
                            })
                            .border_1()
                            .border_color(if self.form_pinned {
                                c(0x4A3A18)
                            } else {
                                c(BORDER_SUBTLE)
                            })
                            .flex()
                            .items_center()
                            .gap_1()
                            .text_size(fs(11.0))
                            .text_color(if self.form_pinned {
                                c(ACCENT_AMBER)
                            } else {
                                c(TEXT_SECONDARY)
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.form_pinned = !this.form_pinned;
                                cx.notify();
                            }))
                            .child(icon(IconName::Pin, 11.0))
                            .child(if self.form_pinned { "已置顶" } else { "置顶" }),
                    ),
            )
            .child(
                // Scrollable form body: Title + Content + Encryption tag toggle + collapsible More
                div()
                    .id("secrets-modal-form-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px_5()
                    .py_4()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .when_some(self.form_error.clone(), |d, err| {
                        d.child(
                            div()
                                .px_3()
                                .py_2()
                                .rounded_lg()
                                .bg(c(ACCENT_RED_BG))
                                .border_1()
                                .border_color(c(ACCENT_RED))
                                .text_xs()
                                .text_color(c(0xFF9DA5))
                                .child(err),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1p5()
                            .child(section_heading("标题"))
                            .child(field_input(&self.title_input)),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1p5()
                            .child(section_heading("内容"))
                            .child(editorial_textarea(&self.body_input, true)),
                    )
                    .child(
                        // Inline encryption tag toggle + quiet helper text
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_2p5()
                            .child(
                                div()
                                    .id("ve-encrypt-toggle")
                                    .px_2p5()
                                    .py(px(4.0))
                                    .rounded_full()
                                    .cursor_pointer()
                                    .bg(if encrypted {
                                        c(ACCENT_AMBER_BG)
                                    } else {
                                        c(BG_CARD)
                                    })
                                    .border_1()
                                    .border_color(if encrypted {
                                        c(0x4A3A18)
                                    } else {
                                        c(BORDER_SUBTLE)
                                    })
                                    .hover(|s| {
                                        if encrypted {
                                            s.border_color(c(ACCENT_AMBER))
                                        } else {
                                            s.bg(c(BG_HOVER)).border_color(c(BORDER_STRONG))
                                        }
                                    })
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.form_encrypted = !this.form_encrypted;
                                        cx.notify();
                                    }))
                                    .child(icon(IconName::Lock, 11.5).text_color(if encrypted {
                                        c(ACCENT_AMBER)
                                    } else {
                                        c(TEXT_MUTED)
                                    }))
                                    .child(
                                        div()
                                            .text_size(fs(11.5))
                                            .font_weight(if encrypted {
                                                FontWeight::MEDIUM
                                            } else {
                                                FontWeight::NORMAL
                                            })
                                            .text_color(if encrypted {
                                                c(ACCENT_AMBER)
                                            } else {
                                                c(TEXT_SECONDARY)
                                            })
                                            .child("加密保管"),
                                    )
                                    .child(
                                        div()
                                            .px_1p5()
                                            .py(px(0.5))
                                            .rounded_full()
                                            .bg(if encrypted {
                                                c(0x4A3A18)
                                            } else {
                                                c(BG_PANEL)
                                            })
                                            .text_size(fs(9.5))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(if encrypted {
                                                c(ACCENT_AMBER)
                                            } else {
                                                c(TEXT_MUTED)
                                            })
                                            .child(if encrypted { "开" } else { "关" }),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(fs(11.5))
                                    .text_color(c(TEXT_MUTED))
                                    .child(if encrypted {
                                        "由系统密钥链加密保管，支持终端自动填密"
                                    } else {
                                        "明文保存，适合常用命令与文本片段"
                                    }),
                            ),
                    )
                    .child(
                        // Collapsible More Options (Environment / Tags / Autofill binding)
                        div()
                            .flex()
                            .flex_col()
                            .gap_2p5()
                            .child(
                                div()
                                    .id("ve-toggle-more")
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .text_size(fs(11.5))
                                    .text_color(c(TEXT_MUTED))
                                    .hover(|s| s.text_color(c(TEXT_PRIMARY)))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.form_show_more = !this.form_show_more;
                                        cx.notify();
                                    }))
                                    .child(icon(
                                        if self.form_show_more {
                                            IconName::ChevronDown
                                        } else {
                                            IconName::ChevronRight
                                        },
                                        12.0,
                                    ))
                                    .child(if encrypted {
                                        "更多选项（环境 / 标签 / 自动填密）"
                                    } else {
                                        "更多选项（环境 / 标签）"
                                    })
                                    .when(!self.form_show_more && extra_configured_count > 0, |row| {
                                        row.child(
                                            div()
                                                .px_1p5()
                                                .py(px(0.5))
                                                .rounded_full()
                                                .bg(c(BG_CARD))
                                                .border_1()
                                                .border_color(c(BORDER_SUBTLE))
                                                .text_size(fs(10.0))
                                                .text_color(c(TEXT_SECONDARY))
                                                .child(format!("已设 {extra_configured_count} 项")),
                                        )
                                    }),
                            )
                            .when(self.form_show_more, |col| {
                                col.child(
                                    div()
                                        .p_3()
                                        .rounded_lg()
                                        .bg(c(BG_PANEL))
                                        .border_1()
                                        .border_color(c(BORDER_SUBTLE))
                                        .flex()
                                        .flex_col()
                                        .gap_3()
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap_2()
                                                .child(
                                                    div()
                                                        .w(px(160.0))
                                                        .flex_shrink_0()
                                                        .child(env_dropdown),
                                                )
                                                .when(encrypted, |row| {
                                                    row.child(
                                                        div()
                                                            .flex_1()
                                                            .min_w_0()
                                                            .child(bind_dropdown),
                                                    )
                                                }),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .flex_col()
                                                .gap_1()
                                                .child(section_heading("标签"))
                                                .child(self.render_form_tag_editor(cx)),
                                        ),
                                )
                            }),
                    ),
            )
            .child(
                // Sticky form footer
                div()
                    .px_5()
                    .py_3()
                    .border_t_1()
                    .border_color(c(BORDER_SUBTLE))
                    .bg(c(BG_CHROME))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap_2()
                    .child(
                        secondary_button("ve-cancel")
                            .label("取消")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.cancel_secret_editing(cx);
                            })),
                    )
                    .child(
                        primary_button("ve-save")
                            .label(if is_edit { "保存修改" } else { "保存" })
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.save_form(window, cx);
                            })),
                    ),
            )
            .into_any_element()
    }

    fn render_form_tag_editor(&self, cx: &mut Context<Self>) -> AnyElement {
        let known: BTreeSet<String> = self
            .entries
            .iter()
            .flat_map(|e| e.tags.iter())
            .filter(|t| {
                !self
                    .form_tags
                    .iter()
                    .any(|selected| selected.eq_ignore_ascii_case(t))
            })
            .cloned()
            .collect();
        let view = cx.entity().downgrade();
        let input = self.tags_input.clone();

        let tags_row = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_1p5()
            .children(self.form_tags.iter().enumerate().map(|(i, tag)| {
                let tag = tag.clone();
                Button::new(("remove-vault-tag", i))
                    .xsmall()
                    .ghost()
                    .bg(c(BG_ACTIVE))
                    .text_color(c(TEXT_PRIMARY))
                    .rounded(px(5.))
                    .px_1p5()
                    .h(px(22.))
                    .text_xs()
                    .child(tag.clone())
                    .child(icon(IconName::X, 10.).text_color(c(TEXT_MUTED)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.form_tags.retain(|t| t != &tag);
                        cx.notify();
                    }))
            }))
            .child(
                div().flex_1().min_w(px(88.)).child(
                    Input::new(&self.tags_input)
                        .small()
                        .appearance(false)
                        .bordered(false),
                ),
            );

        let measured = std::rc::Rc::new(std::cell::Cell::new(0.0_f32));
        let probe_slot = std::rc::Rc::clone(&measured);
        div()
            .relative()
            .w_full()
            .min_h(px(32.))
            .py_0p5()
            .rounded(px(6.))
            .bg(c(BG_INPUT))
            .border_1()
            .border_color(c(BORDER_SUBTLE))
            .flex()
            .items_center()
            .when(!self.form_tags.is_empty(), |d| d.pl_1p5())
            .cursor_text()
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                input.update(cx, |state, cx| state.focus(window, cx));
            })
            .child(crate::theme::width_probe(probe_slot))
            .child(tags_row)
            .when(!known.is_empty(), |d| {
                let measured = std::rc::Rc::clone(&measured);
                d.pr_1().child(
                    icon_button("ve-choose-tag")
                        .icon(IconName::ChevronDown)
                        .tooltip("选择已有标签")
                        .dropdown_menu_with_anchor(gpui::Anchor::TopRight, move |mut menu, _, _| {
                            let w = measured.get();
                            let width = px(if w > 1.0 { w } else { 240.0 });
                            menu = menu.min_w(width).max_w(width);
                            for tag in &known {
                                let view = view.clone();
                                let tag = tag.clone();
                                menu = menu.item(PopupMenuItem::new(tag.clone()).on_click(
                                    move |_, _, cx| {
                                        let _ = view.update(cx, |this, cx| {
                                            if !this
                                                .form_tags
                                                .iter()
                                                .any(|s| s.eq_ignore_ascii_case(&tag))
                                            {
                                                this.form_tags.push(tag.clone());
                                                cx.notify();
                                            }
                                        });
                                    },
                                ));
                            }
                            menu
                        }),
                )
            })
            .into_any_element()
    }
}

fn section_heading(title: &'static str) -> AnyElement {
    div()
        .text_size(fs(11.5))
        .font_weight(FontWeight::MEDIUM)
        .text_color(c(TEXT_SECONDARY))
        .child(title)
        .into_any_element()
}

fn editorial_textarea(state: &Entity<TextareaState>, mono: bool) -> Textarea {
    let mut ta = Textarea::new(state)
        .bg(c(BG_INPUT))
        .border_color(c(BORDER_SUBTLE))
        .rounded(px(6.0))
        .text_size(fs(12.5));
    if mono {
        ta = ta.font_family("JetBrains Mono");
    }
    ta
}

fn compact_attr_button(
    id: &'static str,
    label: &'static str,
    value: String,
    value_color: u32,
) -> Button {
    Button::new(id)
        .secondary()
        .w_full()
        .h(px(32.0))
        .px_2p5()
        .rounded(px(6.0))
        .bg(c(BG_INPUT))
        .border_1()
        .border_color(c(BORDER_SUBTLE))
        .child(
            div()
                .w_full()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_size(fs(11.5))
                                .text_color(c(TEXT_MUTED))
                                .child(label),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(fs(12.0))
                                .text_color(c(value_color))
                                .child(value),
                        ),
                )
                .child(icon(IconName::ChevronDown, 11.5).text_color(c(TEXT_MUTED))),
        )
}

fn entry_subtitle(entry: &VaultEntry) -> String {
    if entry.kind != VaultEntryKind::Secret {
        return entry
            .content
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| "明文片段".to_owned());
    }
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
    if parts.is_empty() && entry.has_secret {
        "已加密保管".to_owned()
    } else {
        parts.join(" · ")
    }
}
