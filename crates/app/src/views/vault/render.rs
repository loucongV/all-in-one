//! Global Quick Snippets & Encrypted Secrets Modal rendered on demand from `AioApp`
//! (`Ctrl+Shift+K`, Wiki sidebar trigger, Wiki `secret://` badges, Terminal `sudo` banner,
//! Agent composer `+` menu).
//!
//! Layout (`860 × 580` centered two-column modal):
//! - Left column (`268px`): live search, environment filter pills, scrollable list (plain & encrypted)
//! - Right column (`flex_1`): detail view (context-aware quick actions + clean content card)
//!   OR streamlined create/edit form (Title + Content textarea + Encryption tag toggle + Tags)

use aio_workbench::{VaultEntry, VaultEntryKind, VaultEnv};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, MouseButton, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, Window, div, px,
};
use gpui_component::Sizable as _;
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::Input;
use gpui_component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_component::text::TextView;
use std::collections::BTreeSet;

use super::{VaultEvent, VaultView};
use crate::theme::{
    ACCENT_AMBER, ACCENT_AMBER_BG, ACCENT_BLUE, ACCENT_BLUE_BG, ACCENT_GREEN_BG, ACCENT_RED_BG,
    ACCENT_RED_BORDER, ACCENT_RED_TEXT, BG_ACTIVE, BG_CANVAS, BG_CARD, BG_CHROME, BG_HOVER,
    BG_PANEL, BORDER_STRONG, BORDER_SUBTLE, IconName, RADIUS_LG, RADIUS_MD, RADIUS_SM, TEXT_MUTED,
    TEXT_PRIMARY, TEXT_SECONDARY, action_button, c, compact_button, compact_danger_button,
    compact_ghost_button, compact_primary_button, fs, icon, icon_button, is_light_theme,
    search_input, text_caption, text_micro, text_subtitle, text_ui, tip,
};
use crate::ui::{
    BadgeTone, badge, form_field, ghost_pill_trigger, icon_action_trigger, segmented_item,
    segmented_track, sidebar_selectable_row, subtle_chip, surface_card, toolbar_group,
    toolbar_group_divider, toolbar_group_item,
};
use crate::views::modals::vault_picker::VaultPickerContext;
use crate::views::modals::{form_input, form_input_frame, form_textarea, modal_shadow};
use crate::views::workspace_sidebar::SidebarLayout;

fn env_badge_colors(env: VaultEnv) -> (u32, u32, u32) {
    match env {
        VaultEnv::Local => (BG_HOVER, BORDER_STRONG, TEXT_SECONDARY),
        VaultEnv::Dev => (
            ACCENT_BLUE_BG,
            crate::theme::ACCENT_BLUE_BORDER,
            crate::theme::ACCENT_BLUE_TEXT,
        ),
        VaultEnv::Test => (
            ACCENT_GREEN_BG,
            crate::theme::ACCENT_GREEN_BORDER,
            crate::theme::ACCENT_GREEN_TEXT,
        ),
        VaultEnv::Staging => (
            ACCENT_AMBER_BG,
            crate::theme::ACCENT_AMBER_BORDER,
            ACCENT_AMBER,
        ),
        VaultEnv::Prod => (
            ACCENT_RED_BG,
            crate::theme::ACCENT_RED_BORDER,
            crate::theme::ACCENT_RED_TEXT,
        ),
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
            .rounded(px(RADIUS_LG))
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
                                    .rounded(px(RADIUS_MD))
                                    .bg(c(BG_CARD))
                                    .border_1()
                                    .border_color(c(BORDER_SUBTLE))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(icon(IconName::KeyRound, 14.0).text_color(c(TEXT_PRIMARY))),
                            )
                            .child(
                                div()
                                    .text_size(text_ui())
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
                                        .font_family("JetBrains Mono")
                                        .text_size(text_micro())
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
                                compact_button("secrets-modal-new")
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
                    .child(self.render_modal_right_pane(cx)),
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
                            .text_size(text_caption())
                            .text_color(c(TEXT_MUTED))
                            .when(!self.editing, |d| {
                                d.child("↑↓ 选择")
                                    .child("Enter 快捷调用")
                                    .child("Esc 关闭")
                            })
                            .when(self.editing, |d| d.child("Esc 返回列表")),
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
                c(crate::theme::ACCENT_BLUE_BORDER)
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
                c(crate::theme::ACCENT_BLUE_TEXT)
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

        let (row_icon, icon_col) = if is_encrypted {
            (IconName::Lock, if selected { ACCENT_AMBER } else { TEXT_MUTED })
        } else {
            (
                IconName::Terminal,
                if selected { ACCENT_BLUE } else { TEXT_MUTED },
            )
        };

        sidebar_selectable_row(SharedString::from(format!("sec-row-{}", entry.id)), selected)
            .px_2p5()
            .py_2()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.select_secret(id.clone(), cx);
            }))
            .flex()
            .items_start()
            .gap_2p5()
            .child(
                div()
                    .pt(px(3.0))
                    .flex_shrink_0()
                    .child(icon(row_icon, 14.0).text_color(c(icon_col))),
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
                                    .text_size(text_ui())
                                    .font_weight(if selected {
                                        FontWeight::SEMIBOLD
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
                                row.child(icon(IconName::Pin, 12.0).text_color(c(ACCENT_AMBER)))
                            })
                            .when_some(env_badge, |row, (lbl, bg, border, fg)| {
                                row.child(
                                    div()
                                        .px_1p5()
                                        .py(px(1.0))
                                        .rounded(px(RADIUS_SM))
                                        .bg(c(bg))
                                        .border_1()
                                        .border_color(c(border))
                                        .text_size(text_micro())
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
                                .text_size(text_caption())
                                .text_color(c(TEXT_MUTED))
                                .child(subtitle),
                        )
                    }),
            )
            .into_any_element()
    }

    fn render_modal_right_pane(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.editing {
            return self.render_modal_secret_form(cx);
        }
        if let Some(entry) = self.selected_secret() {
            return self.render_modal_secret_detail(&entry, cx);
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
                            compact_primary_button("secrets-empty-new")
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
        let id_reveal = entry.id.clone();
        let entry_edit = entry.clone();
        let entry_copy = entry.clone();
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

        let value_well_bg = if is_light_theme() { BG_CARD } else { BG_CHROME };
        let pinned = entry.pinned;
        let can_reveal =
            is_encrypted && (entry.has_secret || !entry.extra_secret_labels.is_empty());

        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .bg(c(BG_CANVAS))
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(
                // Calm single-row item header: Title + semantic status pills | grouped management tools
                div()
                    .px_6()
                    .py_4()
                    .border_b_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_4()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_1p5()
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(text_subtitle())
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(c(TEXT_PRIMARY))
                                    .child(entry.title.clone()),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .gap_1p5()
                                    .child(if is_encrypted {
                                        badge("系统加密保管", BadgeTone::Amber)
                                    } else {
                                        badge("明文片段", BadgeTone::Neutral)
                                    })
                                    .when_some(env_badge, |row, (lbl, bg, border, fg)| {
                                        row.child(
                                            div()
                                                .px_1p5()
                                                .py(px(1.5))
                                                .rounded(px(RADIUS_SM))
                                                .bg(c(bg))
                                                .border_1()
                                                .border_color(c(border))
                                                .text_size(text_caption())
                                                .text_color(c(fg))
                                                .child(lbl),
                                        )
                                    })
                                    .when(pinned, |row| {
                                        row.child(
                                            subtle_chip()
                                                .child(
                                                    icon(IconName::Pin, 12.0)
                                                        .text_color(c(ACCENT_AMBER)),
                                                )
                                                .child("已置顶"),
                                        )
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap_2()
                            .when(!confirming_delete, |row| {
                                row.child(
                                    toolbar_group()
                                        .child(
                                            toolbar_group_item("sec-pin", pinned)
                                                .w(px(26.0))
                                                .tooltip(tip(if pinned {
                                                    "取消置顶"
                                                } else {
                                                    "置顶"
                                                }))
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.toggle_pin(&id_pin, cx);
                                                }))
                                                .child(
                                                    icon(IconName::Pin, 14.0).when(pinned, |i| {
                                                        i.text_color(c(ACCENT_AMBER))
                                                    }),
                                                ),
                                        )
                                        .child(toolbar_group_divider())
                                        .child(
                                            toolbar_group_item("sec-edit", false)
                                                .w(px(26.0))
                                                .tooltip(tip("编辑"))
                                                .on_click(cx.listener(
                                                    move |this, _, window, cx| {
                                                        this.start_edit_entry(
                                                            &entry_edit,
                                                            window,
                                                            cx,
                                                        );
                                                    },
                                                ))
                                                .child(icon(IconName::Pencil, 14.0)),
                                        )
                                        .child(toolbar_group_divider())
                                        .child(
                                            toolbar_group_item("sec-del", false)
                                                .w(px(26.0))
                                                .tooltip(tip("删除"))
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.confirm_delete_id = Some(id_del.clone());
                                                    cx.notify();
                                                }))
                                                .child(icon(IconName::Trash, 14.0)),
                                        ),
                                )
                            })
                            .when(confirming_delete, |row| {
                                row.child(
                                    compact_ghost_button("sec-del-cancel")
                                        .label("取消")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.confirm_delete_id = None;
                                            cx.notify();
                                        })),
                                )
                                .child(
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
                        // Single cohesive Content card: value + all value actions anchored together
                        surface_card()
                            .child(
                                div()
                                    .h(px(40.0))
                                    .px_4()
                                    .border_b_1()
                                    .border_color(c(BORDER_SUBTLE))
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_3()
                                    .child(
                                        div()
                                            .text_size(text_caption())
                                            .text_color(c(TEXT_SECONDARY))
                                            .child("内容"),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_1p5()
                                            .when(can_reveal, |hdr| {
                                                hdr.child(
                                                    ghost_pill_trigger(
                                                        "sec-toggle-reveal",
                                                        is_revealed,
                                                    )
                                                    .h(px(26.0))
                                                    .px_2()
                                                    .text_size(text_caption())
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.toggle_reveal_secret(&id_reveal, cx);
                                                    }))
                                                    .child(icon(
                                                        if is_revealed {
                                                            IconName::EyeOff
                                                        } else {
                                                            IconName::Eye
                                                        },
                                                        14.0,
                                                    ))
                                                    .child(if is_revealed {
                                                        "隐藏"
                                                    } else {
                                                        "查看"
                                                    }),
                                                )
                                            })
                                            .when(is_encrypted, |hdr| {
                                                let title_copy = title_for_ref.clone();
                                                hdr.child(
                                                    ghost_pill_trigger("sec-copy-ref", false)
                                                        .w(px(26.0))
                                                        .h(px(26.0))
                                                        .justify_center()
                                                        .tooltip(move |window, cx| {
                                                            gpui_component::tooltip::Tooltip::new(
                                                                format!(
                                                                    "复制 Wiki 引用 secret://{title_for_ref}"
                                                                ),
                                                            )
                                                            .build(window, cx)
                                                        })
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                this.copy_secret_ref(
                                                                    &title_copy, cx,
                                                                );
                                                            },
                                                        ))
                                                        .child(icon(IconName::Link2, 14.0)),
                                                )
                                            })
                                            .when(has_value, |hdr| {
                                                hdr.child(
                                                    compact_primary_button("sec-quick-copy")
                                                        .h(px(26.0))
                                                        .px_2p5()
                                                        .rounded(px(RADIUS_SM))
                                                        .icon(IconName::Copy)
                                                        .label("复制")
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                this.copy_entry_value(
                                                                    &entry_copy,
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
                                    .py_3p5()
                                    .bg(c(value_well_bg))
                                    .font_family("JetBrains Mono")
                                    .text_size(text_ui())
                                    .line_height(px(22.0))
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
                                .child(surface_card().children(legacy_rows)),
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
                                            badge(
                                                format!("自动填密 · {}", binding.display_label()),
                                                BadgeTone::Blue,
                                            ),
                                        )
                                    })
                                    .children(entry.tags.iter().map(|tag| {
                                        subtle_chip().child(format!("#{tag}"))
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
                                    surface_card().px_4().py_3().child(
                                        TextView::markdown(
                                            SharedString::from(format!("sec-notes-{}", entry.id)),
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

    /// Streamlined create/edit form built with unified `ui.rs` + `modals` form primitives.
    fn render_modal_secret_form(&self, cx: &mut Context<Self>) -> AnyElement {
        let is_edit = self.editing_id.is_some();
        let encrypted = self.form_encrypted;
        let pinned = self.form_pinned;
        let mode_hint = if encrypted {
            "系统密钥链加密，不进入明文索引"
        } else {
            "明文保存，适合常用命令与片段"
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
                // Compact form header
                div()
                    .h(px(46.0))
                    .px_5()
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
                                icon_action_trigger("ve-back", false)
                                    .tooltip(crate::theme::tip("返回 (Esc)"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.cancel_secret_editing(cx);
                                    }))
                                    .child(icon(IconName::ArrowLeft, 14.0)),
                            )
                            .child(
                                div()
                                    .text_size(text_ui())
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(c(TEXT_PRIMARY))
                                    .child(if is_edit { "编辑条目" } else { "新建条目" }),
                            ),
                    )
                    .child(
                        ghost_pill_trigger("ve-pin-toggle", pinned)
                            .h(px(28.0))
                            .px_2p5()
                            .when(pinned, |d| {
                                d.bg(c(ACCENT_AMBER_BG))
                                    .border_1()
                                    .border_color(c(crate::theme::ACCENT_AMBER_BORDER))
                                    .text_color(c(ACCENT_AMBER))
                            })
                            .text_size(text_caption())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.form_pinned = !this.form_pinned;
                                cx.notify();
                            }))
                            .child(icon(IconName::Pin, 14.0))
                            .child(if pinned { "已置顶" } else { "置顶" }),
                    ),
            )
            .child(
                // Scrollable form body: Title + Storage Mode + Content + Tags
                div()
                    .id("secrets-modal-form-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px_5()
                    .py_4()
                    .flex()
                    .flex_col()
                    .gap_3p5()
                    .when_some(self.form_error.clone(), |d, err| {
                        d.child(
                            div()
                                .px_3()
                                .py_2()
                                .rounded(px(RADIUS_MD))
                                .bg(c(ACCENT_RED_BG))
                                .border_1()
                                .border_color(c(ACCENT_RED_BORDER))
                                .flex()
                                .items_center()
                                .gap_2()
                                .text_size(text_caption())
                                .text_color(c(ACCENT_RED_TEXT))
                                .child(icon(IconName::TriangleAlert, 14.0).flex_shrink_0())
                                .child(err),
                        )
                    })
                    .child(form_field(
                        "标题",
                        None,
                        form_input(&self.title_input, false),
                    ))
                    .child(form_field(
                        "保管方式",
                        Some(mode_hint),
                        segmented_track()
                            .w(px(236.0))
                            .child(
                                segmented_item("ve-mode-plain", !encrypted)
                                    .flex_1()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if this.form_encrypted {
                                            this.form_encrypted = false;
                                            cx.notify();
                                        }
                                    }))
                                    .child(icon(IconName::Terminal, 12.0))
                                    .child("明文片段"),
                            )
                            .child(
                                segmented_item("ve-mode-secret", encrypted)
                                    .flex_1()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if !this.form_encrypted {
                                            this.form_encrypted = true;
                                            cx.notify();
                                        }
                                    }))
                                    .child(
                                        icon(IconName::Lock, 12.0).when(encrypted, |i| {
                                            i.text_color(c(ACCENT_AMBER))
                                        }),
                                    )
                                    .child("加密保管"),
                            ),
                    ))
                    .child(form_field(
                        "内容",
                        Some(if encrypted {
                            "加密存储"
                        } else {
                            "支持多行命令或文本"
                        }),
                        form_textarea(&self.body_input, 124.0, true, false),
                    ))
                    .child(form_field(
                        "标签",
                        Some("回车添加"),
                        self.render_form_tag_editor(cx),
                    )),
            )
            .child(
                // Clean form action bar (BG_CANVAS avoids stacking two BG_CHROME bars)
                div()
                    .px_5()
                    .py_3()
                    .border_t_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap_2()
                    .child(
                        action_button("ve-cancel")
                            .label("取消")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.cancel_secret_editing(cx);
                            })),
                    )
                    .child(
                        action_button("ve-save")
                            .primary()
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
        let light = is_light_theme();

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
                    .rounded(px(RADIUS_SM))
                    .bg(c(BG_ACTIVE))
                    .when(light, |b| b.border_1().border_color(c(BORDER_SUBTLE)))
                    .tooltip(format!("移除标签「{tag}」"))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .text_size(text_caption())
                            .text_color(c(TEXT_PRIMARY))
                            .child(div().max_w(px(160.0)).truncate().child(tag.clone()))
                            .child(icon(IconName::X, 12.0).text_color(c(TEXT_MUTED))),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.form_tags.retain(|t| t != &tag);
                        cx.notify();
                    }))
            }))
            .child(
                div().flex_1().min_w(px(88.)).child(
                    Input::new(&self.tags_input)
                        .h(px(26.0))
                        .px_0()
                        .text_size(text_ui())
                        .appearance(false),
                ),
            );

        let measured = std::rc::Rc::new(std::cell::Cell::new(0.0_f32));
        let probe_slot = std::rc::Rc::clone(&measured);
        form_input_frame(false)
            .relative()
            .min_h(px(34.))
            .py_1()
            .gap_1()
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
        .text_size(text_caption())
        .font_weight(FontWeight::NORMAL)
        .text_color(c(TEXT_SECONDARY))
        .child(title)
        .into_any_element()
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
