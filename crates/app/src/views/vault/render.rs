//! Encrypted Secret Vault UI inside the unified Knowledge Base workspace:
//! - Left sidebar body: `+ 新建加密凭据`, search, environment filter pills, secret list, and optional
//!   one-click migration for legacy non-secret entries (commands/notes/links now live in AI Wiki).
//! - Center stage: clean secret detail view (with `secret://` Wiki ref copy, reveal/copy, terminal
//!   autofill, Agent attachment) or streamlined secret create/edit canvas.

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
    ACCENT_AMBER, ACCENT_AMBER_BG, ACCENT_BLUE, ACCENT_BLUE_BG, ACCENT_GREEN, ACCENT_GREEN_BG,
    ACCENT_RED, ACCENT_RED_BG, BG_ACTIVE, BG_CANVAS, BG_CARD, BG_HOVER, BG_PANEL, BORDER_STRONG,
    BORDER_SUBTLE, IconName, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, action_button, c, fs, icon,
    icon_button, matched_dropdown_menu,
};
use crate::views::markdown_editor::{MarkdownEditorMode, render_markdown_toolbar_editor};
use crate::views::workspace_sidebar::SidebarLayout;

pub(crate) fn kind_icon(kind: VaultEntryKind) -> (IconName, u32) {
    match kind {
        VaultEntryKind::Secret => (IconName::Lock, ACCENT_AMBER),
        VaultEntryKind::Command => (IconName::Terminal, ACCENT_BLUE),
        VaultEntryKind::Note => (IconName::FileText, ACCENT_GREEN),
        VaultEntryKind::Link => (IconName::Link2, 0xA78BFA),
    }
}

pub(crate) fn env_badge_colors(env: VaultEnv) -> (u32, u32, u32) {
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
        _sidebar: Option<SidebarLayout>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        self.render_unified_workspace(window, cx)
    }

    pub(super) fn render_secrets_sidebar_body(&self, cx: &mut Context<Self>) -> AnyElement {
        let secrets = self.filtered_secrets(cx);
        let total_secrets = self.secret_count();
        let legacy_count = self.legacy_non_secret_count();
        let active_env = self.env_filter;
        let selected_id = self.selected_id.as_deref();

        // Only surface environment pills that exist in saved secrets (plus All) to avoid clutter.
        let present_envs: Vec<VaultEnv> = VaultEnv::ALL
            .into_iter()
            .filter(|env| {
                self.entries
                    .iter()
                    .any(|e| e.kind == VaultEntryKind::Secret && e.env == Some(*env))
            })
            .collect();

        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(
                // Primary action bar matching the AI Wiki sidebar geometry
                div().px_3().pb_2().flex().items_center().gap_1p5().child(
                    div().flex_1().min_w_0().child(
                        Button::new("secrets-new-btn")
                            .small()
                            .primary()
                            .w_full()
                            .h(px(28.0))
                            .icon(IconName::Plus)
                            .label("新建加密凭据")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.start_new_secret(window, cx);
                            })),
                    ),
                ),
            )
            .child(
                // Search input
                div().px_3().pb_2().child(
                    Input::new(&self.search_input)
                        .small()
                        .cleanable(true)
                        .prefix(icon(IconName::Search, 12.5).text_color(c(TEXT_MUTED))),
                ),
            )
            .when(!present_envs.is_empty(), |col| {
                col.child(
                    div()
                        .px_3()
                        .pb_2()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_1()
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
                // Scrollable secrets list
                div()
                    .id("secrets-sidebar-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px_2()
                    .pb_3()
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .when(secrets.is_empty(), |list| {
                        list.child(
                            div()
                                .px_2()
                                .py_4()
                                .text_size(fs(11.5))
                                .text_color(c(TEXT_MUTED))
                                .child(if total_secrets == 0 {
                                    "暂无加密凭据，点击上方「新建加密凭据」保存密码或 Token"
                                } else {
                                    "没有匹配的加密凭据"
                                }),
                        )
                    })
                    .children(secrets.into_iter().map(|entry| {
                        let is_selected = !self.editing && selected_id == Some(entry.id.as_str());
                        self.render_secret_sidebar_row(entry, is_selected, cx)
                    })),
            )
            .when(legacy_count > 0, |col| {
                col.child(
                    div()
                        .mx_3()
                        .mb_2()
                        .p_2()
                        .rounded_lg()
                        .bg(c(BG_PANEL))
                        .border_1()
                        .border_color(c(BORDER_SUBTLE))
                        .flex()
                        .flex_col()
                        .gap_1p5()
                        .child(
                            div()
                                .text_size(fs(11.0))
                                .text_color(c(TEXT_SECONDARY))
                                .child(format!(
                                    "检测到 {legacy_count} 条旧版命令/笔记/链接，可一键迁入 AI 知识库收件箱。"
                                )),
                        )
                        .child(
                            Button::new("secrets-migrate-legacy")
                                .xsmall()
                                .outline()
                                .icon(IconName::BookOpen)
                                .label("迁移到知识库 (raw/)")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.migrate_legacy_entries_to_wiki(cx);
                                })),
                        ),
                )
            })
            .child(
                // Footer security indicator
                div()
                    .px_3()
                    .py_2()
                    .border_t_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .text_size(fs(11.0))
                    .text_color(c(TEXT_MUTED))
                    .child(icon(IconName::Shield, 11.5).text_color(c(ACCENT_AMBER)))
                    .child("本机加密 · Ctrl+Shift+K 秒搜"),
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
            .px_2()
            .py(px(2.0))
            .rounded_md()
            .cursor_pointer()
            .bg(if active { c(ACCENT_BLUE_BG) } else { c(BG_CARD) })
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
            .text_size(fs(11.0))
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

    fn render_secret_sidebar_row(
        &self,
        entry: VaultEntry,
        selected: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = entry.id.clone();
        let subtitle = secret_subtitle(&entry);
        let env_badge = entry.env.map(|env| {
            let (bg, border, fg) = env_badge_colors(env);
            (env.label_zh(), bg, border, fg)
        });

        div()
            .id(SharedString::from(format!("sec-row-{}", entry.id)))
            .px_2p5()
            .py_2()
            .rounded_md()
            .cursor_pointer()
            .bg(if selected { c(BG_ACTIVE) } else { c(0x00000000) })
            .hover(|s| s.bg(if selected { c(BG_ACTIVE) } else { c(BG_HOVER) }))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.select_secret(id.clone(), cx);
            }))
            .flex()
            .items_start()
            .gap_2()
            .child(
                div()
                    .pt(px(2.0))
                    .flex_shrink_0()
                    .child(icon(IconName::Lock, 12.5).text_color(c(ACCENT_AMBER))),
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
                                        .py(px(1.0))
                                        .rounded_sm()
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
                                .text_size(fs(11.0))
                                .text_color(c(TEXT_MUTED))
                                .child(subtitle),
                        )
                    }),
            )
            .into_any_element()
    }

    pub(super) fn render_secrets_center_stage(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.editing {
            return self.render_secret_editor_stage(window, cx);
        }
        if let Some(entry) = self.selected_secret() {
            return self.render_secret_detail_stage(&entry, cx);
        }
        self.render_secrets_empty_stage(cx)
    }

    fn render_secrets_empty_stage(&self, cx: &mut Context<Self>) -> AnyElement {
        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .bg(c(BG_CANVAS))
            .flex()
            .items_center()
            .justify_center()
            .p_8()
            .child(
                div()
                    .max_w(px(460.0))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_3p5()
                    .child(
                        div()
                            .size(px(48.0))
                            .rounded_xl()
                            .bg(c(ACCENT_AMBER_BG))
                            .border_1()
                            .border_color(c(0x4A3A18))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon(IconName::Lock, 20.0).text_color(c(ACCENT_AMBER))),
                    )
                    .child(
                        div()
                            .text_size(fs(15.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(TEXT_PRIMARY))
                            .child("加密凭据保险箱"),
                    )
                    .child(
                        div()
                            .text_center()
                            .text_size(fs(12.5))
                            .line_height(px(20.0))
                            .text_color(c(TEXT_MUTED))
                            .child(
                                "专门保管密码、Token 与 API Key（本机系统加密，绝不进入 AI 明文索引）。\n支持终端 sudo 自动填密、Ctrl+Shift+K 秒搜，并在 AI 知识库中通过 secret:// 安全引用。",
                            ),
                    )
                    .child(
                        div().pt_1().child(
                            Button::new("secrets-empty-new")
                                .small()
                                .primary()
                                .icon(IconName::Plus)
                                .label("新建加密凭据")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.start_new_secret(window, cx);
                                })),
                        ),
                    ),
            )
            .into_any_element()
    }

    fn render_secret_detail_stage(&self, entry: &VaultEntry, cx: &mut Context<Self>) -> AnyElement {
        let is_revealed = self.revealed_id.as_deref() == Some(entry.id.as_str());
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
        let title_for_ref = entry.title.clone();
        let secret_placeholder = format!("secret://{}", entry.title);

        let env_badge = entry.env.map(|env| {
            let (bg, border, fg) = env_badge_colors(env);
            (env.label_zh(), bg, border, fg)
        });

        let mut field_rows: Vec<AnyElement> = Vec::new();
        if !entry.username.trim().is_empty() {
            let id = entry.id.clone();
            let val = entry.username.clone();
            field_rows.push(self.detail_kv_row(
                "账号",
                val.clone(),
                false,
                "sec-copy-u",
                move |t, cx| t.copy_plain(&id, "账号", val.clone(), cx),
                cx,
            ));
        }
        if !entry.target.trim().is_empty() {
            let id = entry.id.clone();
            let val = entry.target.clone();
            field_rows.push(self.detail_kv_row(
                "地址",
                val.clone(),
                false,
                "sec-copy-t",
                move |t, cx| t.copy_plain(&id, "地址", val.clone(), cx),
                cx,
            ));
        }
        if entry.has_secret {
            let id = entry.id.clone();
            let val = revealed
                .map(|r| r.primary.clone())
                .unwrap_or_else(|| "••••••••••••".to_owned());
            field_rows.push(self.detail_kv_row(
                "密码 / Token",
                val,
                true,
                "sec-copy-p",
                move |t, cx| t.copy_primary_secret(&id, cx),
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
            field_rows.push(self.detail_kv_row(
                lbl,
                val,
                true,
                SharedString::from(format!("sec-copy-e-{i}")),
                move |t, cx| t.copy_extra_secret(&id, &l_copy, cx),
                cx,
            ));
        }
        if let Some(binding) = &entry.terminal_binding {
            field_rows.push(
                div()
                    .py_2()
                    .px_3p5()
                    .border_t_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .w(px(96.0))
                            .flex_shrink_0()
                            .text_size(fs(12.0))
                            .text_color(c(TEXT_MUTED))
                            .child("终端自动填密"),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_size(fs(12.5))
                            .text_color(c(ACCENT_BLUE))
                            .child(binding.display_label()),
                    )
                    .into_any_element(),
            );
        }

        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .bg(c(BG_CANVAS))
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(
                // Top bar
                div()
                    .h(px(50.0))
                    .px_6()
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
                            .items_center()
                            .gap_2()
                            .child(icon(IconName::Lock, 15.0).text_color(c(ACCENT_AMBER)))
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(fs(14.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(c(TEXT_PRIMARY))
                                    .child(entry.title.clone()),
                            )
                            .when_some(env_badge, |row, (lbl, bg, border, fg)| {
                                row.child(
                                    div()
                                        .px_2()
                                        .py(px(1.5))
                                        .rounded_sm()
                                        .bg(c(bg))
                                        .border_1()
                                        .border_color(c(border))
                                        .text_size(fs(10.5))
                                        .text_color(c(fg))
                                        .child(lbl),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap_1()
                            .when(entry.has_secret, |row| {
                                row.child(
                                    Button::new("sec-fill-tty")
                                        .xsmall()
                                        .outline()
                                        .icon(IconName::Terminal)
                                        .label("填入终端")
                                        .on_click(cx.listener(move |_, _, _, cx| {
                                            cx.emit(VaultEvent::FillSecretToTerminal {
                                                entry_id: id_fill.clone(),
                                                submit_enter: true,
                                            });
                                        })),
                                )
                            })
                            .child(
                                Button::new("sec-attach-ai")
                                    .xsmall()
                                    .outline()
                                    .icon(IconName::Sparkles)
                                    .label("引用给 AI")
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        cx.emit(VaultEvent::AttachEntryToAgent {
                                            entry: Box::new(entry_agent.clone()),
                                        });
                                    })),
                            )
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
                                    .tooltip("编辑凭据")
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.start_edit_entry(&entry_edit, window, cx);
                                    })),
                            )
                            .when(!confirming_delete, |row| {
                                row.child(
                                    icon_button("sec-del")
                                        .icon(IconName::Trash)
                                        .tooltip("删除凭据")
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.confirm_delete_id = Some(id_del.clone());
                                            cx.notify();
                                        })),
                                )
                            })
                            .when(confirming_delete, |row| {
                                row.child(
                                    Button::new("sec-del-ok")
                                        .xsmall()
                                        .danger()
                                        .label("确认删除")
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.delete_entry(&id_del_confirm, cx);
                                        })),
                                )
                            }),
                    ),
            )
            .child(
                // Spacious centered detail canvas
                div()
                    .id("secret-detail-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px_8()
                    .py_6()
                    .child(
                        div()
                            .max_w(px(720.0))
                            .flex()
                            .flex_col()
                            .gap_5()
                            .child(
                                // Wiki safe placeholder card
                                div()
                                    .px_3p5()
                                    .py_2p5()
                                    .rounded_lg()
                                    .bg(c(ACCENT_AMBER_BG))
                                    .border_1()
                                    .border_color(c(0x4A3A18))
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
                                                    .font_family("JetBrains Mono")
                                                    .text_size(fs(12.5))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(c(ACCENT_AMBER))
                                                    .truncate()
                                                    .child(secret_placeholder),
                                            )
                                            .child(
                                                div()
                                                    .text_size(fs(11.0))
                                                    .text_color(c(TEXT_SECONDARY))
                                                    .child("在 AI 知识库文档中写入此引用符即可关联该凭据，避免明文落盘"),
                                            ),
                                    )
                                    .child(
                                        Button::new("sec-copy-ref")
                                            .xsmall()
                                            .outline()
                                            .icon(IconName::Copy)
                                            .label("复制引用")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.copy_secret_ref(&title_for_ref, cx);
                                            })),
                                    ),
                            )
                            .child(
                                // Encrypted credential fields
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_2()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .child(section_heading("凭据详情"))
                                            .when(
                                                entry.has_secret
                                                    || !entry.extra_secret_labels.is_empty(),
                                                |hdr| {
                                                    hdr.child(
                                                        action_button("sec-toggle-reveal")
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
                                            ),
                                    )
                                    .child(
                                        div()
                                            .rounded_lg()
                                            .bg(c(BG_CARD))
                                            .border_1()
                                            .border_color(c(BORDER_SUBTLE))
                                            .overflow_hidden()
                                            .flex()
                                            .flex_col()
                                            .children(field_rows),
                                    ),
                            )
                            .when(!entry.tags.is_empty(), |col| {
                                col.child(
                                    div()
                                        .flex()
                                        .flex_wrap()
                                        .items_center()
                                        .gap_1p5()
                                        .children(entry.tags.iter().map(|tag| {
                                            div()
                                                .px_2()
                                                .py(px(2.0))
                                                .rounded_md()
                                                .bg(c(BG_CARD))
                                                .border_1()
                                                .border_color(c(BORDER_SUBTLE))
                                                .text_size(fs(11.5))
                                                .text_color(c(TEXT_SECONDARY))
                                                .child(format!("#{tag}"))
                                        })),
                                )
                            })
                            .when(!entry.notes.trim().is_empty(), |col| {
                                col.child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap_2()
                                        .child(section_heading("说明与备注"))
                                        .child(
                                            div()
                                                .p_4()
                                                .rounded_lg()
                                                .bg(c(BG_CARD))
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
                    ),
            )
            .into_any_element()
    }

    fn detail_kv_row(
        &self,
        label: &str,
        value: String,
        mono: bool,
        btn_id: impl Into<gpui::ElementId>,
        on_copy: impl Fn(&mut Self, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .py_2()
            .px_3p5()
            .border_b_1()
            .border_color(c(BORDER_SUBTLE))
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .child(
                div()
                    .w(px(96.0))
                    .flex_shrink_0()
                    .text_size(fs(12.0))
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
                    .text_color(c(TEXT_PRIMARY))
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

    /// Streamlined pure-secret create/edit canvas embedded inside the unified center stage.
    fn render_secret_editor_stage(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let is_edit = self.editing_id.is_some();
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
            attr_row_button(
                "ve-attr-env",
                "环境",
                env_text,
                env_color,
                current_env.is_some(),
                None,
                IconName::ChevronDown,
                TEXT_MUTED,
            ),
            true,
            224.0,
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
            attr_row_button(
                "ve-attr-bind",
                "自动填密",
                bind_label,
                if current_bind.is_some() {
                    ACCENT_BLUE
                } else {
                    TEXT_MUTED
                },
                current_bind.is_some(),
                None,
                IconName::ChevronDown,
                TEXT_MUTED,
            ),
            true,
            224.0,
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

        let set_md_mode = |this: &mut Self, next: MarkdownEditorMode, cx: &mut Context<Self>| {
            this.form_md_mode = next;
            cx.notify();
        };

        div()
            .id("vault-editor-page")
            .flex_1()
            .min_w_0()
            .h_full()
            .bg(c(BG_CANVAS))
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(
                div()
                    .h(px(50.0))
                    .px_6()
                    .bg(c(BG_CANVAS))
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
                            .gap_2()
                            .child(
                                icon_button("ve-back")
                                    .icon(IconName::ArrowLeft)
                                    .tooltip("取消编辑 (Esc)")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.editing = false;
                                        this.form_error = None;
                                        cx.notify();
                                    })),
                            )
                            .child(icon(IconName::Lock, 14.5).text_color(c(ACCENT_AMBER)))
                            .child(
                                div()
                                    .text_size(fs(13.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(c(TEXT_PRIMARY))
                                    .child(if is_edit {
                                        "编辑加密凭据"
                                    } else {
                                        "新建加密凭据"
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                Button::new("ve-cancel")
                                    .small()
                                    .outline()
                                    .label("取消")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.editing = false;
                                        this.form_error = None;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("ve-save")
                                    .small()
                                    .primary()
                                    .label(if is_edit { "保存修改" } else { "保存凭据" })
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.save_form(window, cx);
                                    })),
                            ),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .overflow_hidden()
                    .child(
                        div()
                            .id("vault-editor-canvas")
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .bg(c(BG_CANVAS))
                            .overflow_y_scroll()
                            .px_8()
                            .py_6()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .flex_1()
                                    .min_h_0()
                                    .w_full()
                                    .flex()
                                    .flex_col()
                                    .gap_5()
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
                                            .pb_3()
                                            .border_b_1()
                                            .border_color(c(BORDER_SUBTLE))
                                            .child(
                                                Input::new(&self.title_input)
                                                    .appearance(false)
                                                    .bordered(false)
                                                    .h(px(40.0))
                                                    .px_0()
                                                    .text_size(fs(20.0))
                                                    .font_weight(FontWeight::SEMIBOLD),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap_2()
                                            .child(section_heading("凭据信息"))
                                            .child(
                                                div()
                                                    .rounded(px(8.0))
                                                    .bg(c(BG_CANVAS))
                                                    .border_1()
                                                    .border_color(c(BORDER_STRONG))
                                                    .overflow_hidden()
                                                    .flex()
                                                    .flex_col()
                                                    .child(inline_field_row(
                                                        "密码 / Token",
                                                        Input::new(&self.secret_input)
                                                            .appearance(false)
                                                            .bordered(false)
                                                            .mask_toggle()
                                                            .h(px(38.0))
                                                            .px_0()
                                                            .text_size(fs(13.0)),
                                                        true,
                                                    ))
                                                    .child(inline_field_row(
                                                        "账号",
                                                        Input::new(&self.username_input)
                                                            .appearance(false)
                                                            .bordered(false)
                                                            .h(px(38.0))
                                                            .px_0()
                                                            .text_size(fs(13.0)),
                                                        true,
                                                    ))
                                                    .child(inline_field_row(
                                                        "地址",
                                                        Input::new(&self.target_input)
                                                            .appearance(false)
                                                            .bordered(false)
                                                            .h(px(38.0))
                                                            .px_0()
                                                            .text_size(fs(13.0)),
                                                        false,
                                                    )),
                                            )
                                            .when(!self.form_show_extra_secrets, |col| {
                                                col.child(
                                                    div()
                                                        .id("ve-add-extra-secrets")
                                                        .pt_0p5()
                                                        .cursor_pointer()
                                                        .flex()
                                                        .items_center()
                                                        .gap_1()
                                                        .text_size(fs(12.0))
                                                        .text_color(c(TEXT_MUTED))
                                                        .hover(|s| s.text_color(c(ACCENT_BLUE)))
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            this.form_show_extra_secrets = true;
                                                            cx.notify();
                                                        }))
                                                        .child(icon(IconName::Plus, 12.0))
                                                        .child("添加额外密钥字段（AK / SK / Token）"),
                                                )
                                            })
                                            .when(self.form_show_extra_secrets, |col| {
                                                col.child(
                                                    div()
                                                        .pt_1()
                                                        .flex()
                                                        .flex_col()
                                                        .gap_1p5()
                                                        .child(section_heading(
                                                            "额外密钥字段（每行 名称=值）",
                                                        ))
                                                        .child(editorial_textarea(
                                                            &self.extra_secrets_input,
                                                            true,
                                                        )),
                                                )
                                            }),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_h(px(220.0))
                                            .flex()
                                            .flex_col()
                                            .gap_2()
                                            .child(section_heading("说明与备注"))
                                            .child(render_markdown_toolbar_editor(
                                                "vault-secret-notes",
                                                &self.notes_input,
                                                self.form_md_mode,
                                                200.0,
                                                set_md_mode,
                                                window,
                                                cx,
                                            )),
                                    ),
                            ),
                    )
                    .child(
                        // Right attribute sidebar (Environment, Terminal Autofill, Pin, Tags)
                        div()
                            .w(px(264.0))
                            .flex_shrink_0()
                            .h_full()
                            .bg(c(BG_CANVAS))
                            .border_l_1()
                            .border_color(c(BORDER_SUBTLE))
                            .px_5()
                            .py_6()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .mb_2()
                                    .px_2()
                                    .text_size(fs(12.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(c(TEXT_MUTED))
                                    .child("凭据属性"),
                            )
                            .child(env_dropdown)
                            .child(bind_dropdown)
                            .child(
                                attr_row_button(
                                    "ve-attr-pin",
                                    "置顶",
                                    if self.form_pinned {
                                        "已置顶".to_owned()
                                    } else {
                                        "否".to_owned()
                                    },
                                    if self.form_pinned {
                                        ACCENT_AMBER
                                    } else {
                                        TEXT_MUTED
                                    },
                                    self.form_pinned,
                                    None,
                                    IconName::Pin,
                                    if self.form_pinned {
                                        ACCENT_AMBER
                                    } else {
                                        TEXT_MUTED
                                    },
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.form_pinned = !this.form_pinned;
                                    cx.notify();
                                })),
                            )
                            .child(
                                div()
                                    .mt_3()
                                    .pt_4()
                                    .border_t_1()
                                    .border_color(c(BORDER_SUBTLE))
                                    .px_2()
                                    .flex()
                                    .flex_col()
                                    .gap_2()
                                    .child(
                                        div()
                                            .text_size(fs(12.5))
                                            .text_color(c(TEXT_SECONDARY))
                                            .child("标签"),
                                    )
                                    .child(self.render_form_tag_editor(cx)),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn render_form_tag_editor(&self, cx: &mut Context<Self>) -> AnyElement {
        let known: BTreeSet<String> = self
            .entries
            .iter()
            .filter(|e| e.kind == VaultEntryKind::Secret)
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
            .min_h(px(34.))
            .py_0p5()
            .rounded(px(7.))
            .bg(c(BG_CANVAS))
            .border_1()
            .border_color(c(BORDER_STRONG))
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
                            let width = px(if w > 1.0 { w } else { 224.0 });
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
        .text_size(fs(12.5))
        .font_weight(FontWeight::MEDIUM)
        .text_color(c(TEXT_SECONDARY))
        .child(title)
        .into_any_element()
}

fn inline_field_row(
    label: &'static str,
    input: impl IntoElement,
    bottom_border: bool,
) -> AnyElement {
    div()
        .px_3p5()
        .when(bottom_border, |d| {
            d.border_b_1().border_color(c(BORDER_SUBTLE))
        })
        .flex()
        .items_center()
        .gap_3()
        .child(
            div()
                .w(px(88.0))
                .flex_shrink_0()
                .text_size(fs(12.5))
                .text_color(c(TEXT_MUTED))
                .child(label),
        )
        .child(div().flex_1().min_w_0().child(input))
        .into_any_element()
}

fn editorial_textarea(state: &Entity<TextareaState>, mono: bool) -> Textarea {
    let mut ta = Textarea::new(state)
        .bg(c(BG_CANVAS))
        .rounded(px(8.0))
        .text_size(fs(13.0));
    if mono {
        ta = ta.font_family("JetBrains Mono");
    }
    ta
}

#[allow(clippy::too_many_arguments)]
fn attr_row_button(
    id: &'static str,
    label: &'static str,
    value: String,
    value_color: u32,
    value_emphasized: bool,
    value_icon: Option<(IconName, u32)>,
    trailing_icon: IconName,
    trailing_color: u32,
) -> Button {
    Button::new(id)
        .ghost()
        .w_full()
        .h(px(36.0))
        .px_2()
        .rounded_md()
        .child(
            div()
                .w_full()
                .flex()
                .items_center()
                .gap_3()
                .child(
                    div()
                        .w(px(64.0))
                        .flex_shrink_0()
                        .text_left()
                        .text_size(fs(12.5))
                        .font_weight(FontWeight::NORMAL)
                        .text_color(c(TEXT_SECONDARY))
                        .child(label),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .when_some(value_icon, |row, (ic, col)| {
                            row.child(icon(ic, 12.5).text_color(c(col)))
                        })
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(fs(12.5))
                                .font_weight(if value_emphasized {
                                    FontWeight::MEDIUM
                                } else {
                                    FontWeight::NORMAL
                                })
                                .text_color(c(value_color))
                                .child(value),
                        ),
                )
                .child(
                    div()
                        .w(px(16.0))
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .justify_end()
                        .child(icon(trailing_icon, 12.0).text_color(c(trailing_color))),
                ),
        )
}

fn secret_subtitle(entry: &VaultEntry) -> String {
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
        "已保存加密密码".to_owned()
    } else {
        parts.join(" · ")
    }
}
