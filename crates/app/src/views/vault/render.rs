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
use gpui_component::text::TextView;
use std::collections::BTreeSet;

use super::{VaultEvent, VaultView};
use crate::theme::{
    ACCENT_AMBER, ACCENT_AMBER_BG, ACCENT_BLUE, ACCENT_RED_BG, ACCENT_RED_BORDER, ACCENT_RED_TEXT,
    BG_ACTIVE, BG_CANVAS, BG_CARD, BG_HOVER, BG_INPUT, BG_PANEL, BG_SIDEBAR, BORDER_STRONG,
    BORDER_SUBTLE, IconName, RADIUS_LG, RADIUS_MD, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, c,
    compact_button, compact_danger_button, compact_primary_button, icon, is_light_theme,
    primary_button, text_caption, text_micro, text_ui, tip,
};
use crate::ui::{
    BadgeTone, badge, control_inset_shadow, count_pill, form_field, icon_action_trigger, kbd_hint,
    search_filter_input, segmented_item, segmented_track, sidebar_selectable_row, subtle_chip,
    surface_card, toolbar_group, toolbar_group_divider, toolbar_group_item,
};
use crate::views::modals::vault_picker::VaultPickerContext;
use crate::views::modals::{form_input, form_textarea, modal_shadow};
use crate::views::workspace_sidebar::SidebarLayout;

fn env_badge_tone(env: VaultEnv) -> BadgeTone {
    match env {
        VaultEnv::Local => BadgeTone::Neutral,
        VaultEnv::Dev => BadgeTone::Blue,
        VaultEnv::Test => BadgeTone::Green,
        VaultEnv::Staging => BadgeTone::Amber,
        VaultEnv::Prod => BadgeTone::Red,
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
        window: &Window,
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
                // Unified Vibrancy modal header (rounded top corners prevent background bleed)
                div()
                    .h(px(52.0))
                    .px_5()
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
                            .flex()
                            .items_center()
                            .gap_2p5()
                            .child(
                                div()
                                    .size(px(28.0))
                                    .rounded(px(RADIUS_MD))
                                    .bg(c(BG_INPUT))
                                    .border_1()
                                    .border_color(c(BORDER_SUBTLE))
                                    .shadow(control_inset_shadow())
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(
                                        icon(IconName::KeyRound, 14.0).text_color(c(ACCENT_AMBER)),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(text_ui())
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(c(TEXT_PRIMARY))
                                    .child("常用片段与凭据"),
                            )
                            .when(total > 0, |row| row.child(count_pill(total, false))),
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
                                icon_action_trigger("secrets-modal-close", false)
                                    .tooltip(tip("关闭 (Esc)"))
                                    .on_click(cx.listener(|_, _, _, cx| {
                                        cx.emit(VaultEvent::CloseSecretsModal);
                                    }))
                                    .child(icon(IconName::X, 14.0)),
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
                    .child(self.render_modal_left_list(window, cx))
                    .child(self.render_modal_right_pane(cx)),
            )
            .child(
                // Whisper-quiet footer with tactile kbd hints
                div()
                    .h(px(36.0))
                    .px_5()
                    .rounded_b(px(RADIUS_LG - 1.0))
                    .bg(c(BG_PANEL))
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
                                    .text_size(text_caption())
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
                            .text_size(text_micro())
                            .text_color(c(TEXT_MUTED))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .child(kbd_hint("↑↓"))
                                    .child("选择"),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .child(kbd_hint("Enter"))
                                    .child("快捷调用"),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .child(kbd_hint("Esc"))
                                    .child("关闭"),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn render_modal_left_list(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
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
            .bg(c(BG_SIDEBAR))
            .border_r_1()
            .border_color(c(BORDER_SUBTLE))
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(
                div().px_3().pt_3().pb_2().child(search_filter_input(
                    "secrets-modal-search",
                    "secrets-modal-search-clear",
                    &self.search_input,
                    window,
                    cx,
                )),
            )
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
                    .track_scroll(&self.secrets_scroll)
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
                                .text_size(text_caption())
                                .text_color(c(TEXT_MUTED))
                                .child(if total == 0 {
                                    "暂无片段或凭据"
                                } else {
                                    "没有匹配的条目"
                                }),
                        )
                    })
                    .children(items.into_iter().map(|entry| {
                        let is_selected = selected_id == Some(entry.id.as_str());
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
            .h(px(22.0))
            .px_2p5()
            .rounded_full()
            .cursor_pointer()
            .flex()
            .items_center()
            .justify_center()
            .bg(if active { c(BG_ACTIVE) } else { c(BG_INPUT) })
            .border_1()
            .border_color(if active {
                c(BORDER_STRONG)
            } else {
                c(BORDER_SUBTLE)
            })
            .when(active, |d| d.shadow(control_inset_shadow()))
            .hover(|s| {
                s.bg(if active { c(BG_ACTIVE) } else { c(BG_HOVER) })
                    .text_color(c(TEXT_PRIMARY))
            })
            .text_size(text_micro())
            .font_weight(if active {
                FontWeight::MEDIUM
            } else {
                FontWeight::NORMAL
            })
            .text_color(if active {
                c(TEXT_PRIMARY)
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
        let env_badge = entry.env.map(|env| (env.label_zh(), env_badge_tone(env)));

        let (row_icon, icon_col) = if is_encrypted {
            (IconName::Lock, if selected { ACCENT_AMBER } else { TEXT_MUTED })
        } else {
            (
                IconName::Terminal,
                if selected { ACCENT_BLUE } else { TEXT_MUTED },
            )
        };

        sidebar_selectable_row(SharedString::from(format!("sec-row-{}", entry.id)), selected)
            .pl(px(14.0))
            .pr_2p5()
            .py(px(7.0))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.select_secret(id.clone(), cx);
            }))
            .flex()
            .items_center()
            .gap_2p5()
            .child(
                div()
                    .size(px(26.0))
                    .flex_shrink_0()
                    .rounded(px(RADIUS_MD - 1.0))
                    .bg(c(if selected { BG_CARD } else { BG_INPUT }))
                    .border_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon(row_icon, 13.0).text_color(c(icon_col))),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(1.0))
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
                                    .text_size(text_caption())
                                    .font_weight(if selected {
                                        FontWeight::SEMIBOLD
                                    } else {
                                        FontWeight::MEDIUM
                                    })
                                    .text_color(if selected {
                                        c(TEXT_PRIMARY)
                                    } else {
                                        c(TEXT_SECONDARY)
                                    })
                                    .child(entry.title),
                            )
                            .when(entry.pinned, |row| {
                                row.child(icon(IconName::Pin, 11.5).text_color(c(ACCENT_AMBER)))
                            })
                            .when_some(env_badge, |row, (lbl, tone)| {
                                row.child(badge(lbl, tone).h(px(18.0)).px_1p5())
                            }),
                    )
                    .when(!subtitle.is_empty(), |col| {
                        col.child(
                            div()
                                .truncate()
                                .when(!is_encrypted, |d| d.font_family("JetBrains Mono"))
                                .text_size(text_micro())
                                .text_color(c(TEXT_MUTED))
                                .child(subtitle),
                        )
                    }),
            )
            .into_any_element()
    }

    fn render_modal_right_pane(&self, cx: &mut Context<Self>) -> AnyElement {
        if let Some(entry) = self.selected_secret() {
            return self.render_modal_secret_detail(&entry, cx);
        }
        self.render_modal_empty_pane(cx)
    }

    /// Centered Level-2 modal for creating or editing a snippet / encrypted secret,
    /// floating above the Level-1 Secrets modal without replacing the list/detail stage.
    pub fn render_secret_editor_modal(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.editing {
            return None;
        }
        Some(self.render_modal_secret_form(cx))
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
                            .text_size(crate::theme::text_body())
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(TEXT_PRIMARY))
                            .child("暂无片段或凭据"),
                    )
                    .child(
                        div()
                            .text_center()
                            .text_size(crate::theme::text_caption())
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

        let env_badge = entry.env.map(|env| (env.label_zh(), env_badge_tone(env)));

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

        let value_well_bg = if is_light_theme() { BG_CARD } else { BG_INPUT };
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
                // Compact single-row item header: Title + inline semantic badges | grouped management tools
                div()
                    .h(px(48.0))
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
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(text_ui())
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(c(TEXT_PRIMARY))
                                    .child(entry.title.clone()),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .child(if is_encrypted {
                                        badge("系统加密保管", BadgeTone::Amber)
                                    } else {
                                        badge("明文片段", BadgeTone::Neutral)
                                    })
                                    .when_some(env_badge, |row, (lbl, tone)| {
                                        row.child(badge(lbl, tone))
                                    })
                                    .when(pinned, |row| {
                                        row.child(
                                            subtle_chip()
                                                .h(px(22.0))
                                                .px_2()
                                                .text_size(text_micro())
                                                .child(
                                                    icon(IconName::Pin, 11.5)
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
                                    compact_button("sec-del-cancel")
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
                        // Single cohesive Content card: concentric rounded header + inset value well
                        surface_card()
                            .child(
                                div()
                                    .h(px(40.0))
                                    .px_4()
                                    .rounded_t(px(RADIUS_LG - 1.0))
                                    .border_b_1()
                                    .border_color(c(BORDER_SUBTLE))
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_3()
                                    .child(
                                        div()
                                            .text_size(text_caption())
                                            .font_weight(FontWeight::MEDIUM)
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
                                                    compact_button("sec-toggle-reveal")
                                                        .h(px(26.0))
                                                        .px_2p5()
                                                        .when(is_revealed, |b| {
                                                            b.bg(c(BG_ACTIVE))
                                                                .border_color(c(BORDER_STRONG))
                                                        })
                                                        .icon(if is_revealed {
                                                            IconName::EyeOff
                                                        } else {
                                                            IconName::Eye
                                                        })
                                                        .label(if is_revealed {
                                                            "隐藏"
                                                        } else {
                                                            "查看"
                                                        })
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                this.toggle_reveal_secret(
                                                                    &id_reveal, cx,
                                                                );
                                                            },
                                                        )),
                                                )
                                            })
                                            .when(is_encrypted, |hdr| {
                                                let title_copy = title_for_ref.clone();
                                                hdr.child(
                                                    icon_action_trigger("sec-copy-ref", false)
                                                        .w(px(26.0))
                                                        .h(px(26.0))
                                                        .border_1()
                                                        .border_color(c(BORDER_SUBTLE))
                                                        .bg(c(BG_INPUT))
                                                        .shadow(control_inset_shadow())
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
                                                        .child(icon(IconName::Link2, 13.5)),
                                                )
                                            })
                                            .when(has_value, |hdr| {
                                                hdr.child(
                                                    compact_primary_button("sec-quick-copy")
                                                        .h(px(26.0))
                                                        .px_2p5()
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
                                    .rounded_b(px(RADIUS_LG - 1.0))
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
                                        crate::theme::apply_prose_text_view(TextView::markdown(
                                            SharedString::from(format!("sec-notes-{}", entry.id)),
                                            entry.notes.clone(),
                                        ))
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
                    .text_size(crate::theme::text_caption())
                    .text_color(c(TEXT_MUTED))
                    .child(label.to_owned()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .when(mono, |d| d.font_family("JetBrains Mono"))
                    .text_size(crate::theme::text_ui())
                    .text_color(c(value_color))
                    .child(value),
            )
            .child(
                icon_action_trigger(btn_id, false)
                    .tooltip(tip("复制"))
                    .on_click(cx.listener(move |this, _, _, cx| on_copy(this, cx)))
                    .child(icon(IconName::Copy, 13.5)),
            )
            .into_any_element()
    }

    /// Centered Level-2 create/edit modal built with unified `ui.rs` + `modals` primitives.
    fn render_modal_secret_form(&self, cx: &mut Context<Self>) -> AnyElement {
        let is_edit = self.editing_id.is_some();
        let encrypted = self.form_encrypted;
        let pinned = self.form_pinned;

        div()
            .id("secrets-editor-submodal")
            .w(px(540.0))
            .max_w(px(580.0))
            .max_h(px(600.0))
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
                // Level-2 modal header
                div()
                    .h(px(52.0))
                    .px_5()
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
                            .flex()
                            .items_center()
                            .gap_2p5()
                            .child(
                                div()
                                    .size(px(28.0))
                                    .rounded(px(RADIUS_MD))
                                    .bg(c(BG_INPUT))
                                    .border_1()
                                    .border_color(c(BORDER_SUBTLE))
                                    .shadow(control_inset_shadow())
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(
                                        icon(
                                            if is_edit {
                                                IconName::Pencil
                                            } else if encrypted {
                                                IconName::Lock
                                            } else {
                                                IconName::Terminal
                                            },
                                            13.5,
                                        )
                                        .text_color(c(if encrypted {
                                            ACCENT_AMBER
                                        } else {
                                            TEXT_PRIMARY
                                        })),
                                    ),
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
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                compact_button("ve-pin-toggle")
                                    .when(pinned, |d| {
                                        d.bg(c(ACCENT_AMBER_BG))
                                            .border_color(c(crate::theme::ACCENT_AMBER_BORDER))
                                            .text_color(c(ACCENT_AMBER))
                                    })
                                    .icon(IconName::Pin)
                                    .label(if pinned { "已置顶" } else { "置顶" })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.form_pinned = !this.form_pinned;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                icon_action_trigger("ve-close", false)
                                    .tooltip(tip("关闭 (Esc)"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.cancel_secret_editing(cx);
                                    }))
                                    .child(icon(IconName::X, 14.0)),
                            ),
                    ),
            )
            .child(
                // Scrollable form body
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
                        None,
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
                        None,
                        form_textarea(&self.body_input, 132.0, true, false),
                    ))
                    .child(form_field(
                        "标签",
                        None,
                        self.render_form_tag_editor(cx),
                    )),
            )
            .child(
                // Level-2 modal footer
                div()
                    .h(px(52.0))
                    .px_5()
                    .rounded_b(px(RADIUS_LG - 1.0))
                    .bg(c(BG_PANEL))
                    .border_t_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap_2()
                    .child(
                        compact_button("ve-cancel")
                            .h(px(30.0))
                            .px_4()
                            .label("取消")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.cancel_secret_editing(cx);
                            })),
                    )
                    .child(
                        primary_button("ve-save")
                            .h(px(30.0))
                            .px_4()
                            .label(if is_edit { "保存修改" } else { "保存" })
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.save_form(window, cx);
                            })),
                    ),
            )
            .into_any_element()
    }

    fn render_form_tag_editor(&self, cx: &mut Context<Self>) -> AnyElement {
        let known: Vec<String> = self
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
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        crate::ui::render_tag_editor(
            "remove-vault-tag",
            "ve-choose-tag",
            &self.form_tags,
            known,
            &self.tags_input,
            |this, tag, cx| {
                this.form_tags.retain(|t| t != &tag);
                cx.notify();
            },
            |this, tag, cx| {
                if !this
                    .form_tags
                    .iter()
                    .any(|s| s.eq_ignore_ascii_case(&tag))
                {
                    this.form_tags.push(tag);
                    cx.notify();
                }
            },
            cx,
        )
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
