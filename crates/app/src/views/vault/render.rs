use aio_workbench::{
    VaultEntry, VaultEntryKind, VaultEnv, VaultTerminalBinding, extract_command_variables,
    parse_tags,
};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, Context, Entity, FontWeight, InteractiveElement, IntoElement, MouseButton,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, Window, div, px,
};
use gpui_component::Sizable as _;
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Input, Textarea, TextareaState};
use gpui_component::menu::PopupMenuItem;
use gpui_component::text::TextView;

use super::{VaultEvent, VaultFilter, VaultView};
use crate::theme::{
    ACCENT_AMBER, ACCENT_AMBER_BG, ACCENT_BLUE, ACCENT_BLUE_BG, ACCENT_GREEN, ACCENT_GREEN_BG,
    ACCENT_RED, ACCENT_RED_BG, BG_ACTIVE, BG_CANVAS, BG_CARD, BG_CHROME, BG_HOVER, BG_INPUT,
    BG_PANEL, BORDER_STRONG, BORDER_SUBTLE, IconName, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY,
    action_button, c, fs, icon, matched_dropdown_menu, tip,
};
use crate::views::workspace_sidebar::SidebarLayout;

pub(crate) fn kind_icon(kind: VaultEntryKind) -> (IconName, u32) {
    match kind {
        VaultEntryKind::Secret => (IconName::Lock, ACCENT_AMBER),
        VaultEntryKind::Command => (IconName::Terminal, ACCENT_BLUE),
        VaultEntryKind::Note => (IconName::FileText, ACCENT_GREEN),
        VaultEntryKind::Link => (IconName::Link2, 0xA78BFA),
    }
}

fn kind_tint_bg(kind: VaultEntryKind) -> u32 {
    match kind {
        VaultEntryKind::Secret => ACCENT_AMBER_BG,
        VaultEntryKind::Command => ACCENT_BLUE_BG,
        VaultEntryKind::Note => ACCENT_GREEN_BG,
        VaultEntryKind::Link => 0x221B36,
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
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        if self.editing {
            return self.render_editor_page(cx);
        }

        let filtered = self.filtered_entries(cx);
        let tags = self.all_tags();
        let detail_entry = if self.detail_open {
            self.selected_entry()
        } else {
            None
        };

        div()
            .id("vault-workspace")
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .bg(c(BG_CANVAS))
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(self.render_topbar(cx))
            .when(!tags.is_empty(), |d| d.child(self.render_tag_strip(&tags, cx)))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .overflow_hidden()
                    .child(self.render_main_list(&filtered, detail_entry.is_some(), cx))
                    .when_some(detail_entry, |d, entry| {
                        d.child(self.render_detail_drawer(&entry, cx))
                    }),
            )
            .into_any_element()
    }

    fn render_topbar(&self, cx: &mut Context<Self>) -> AnyElement {
        let has_pinned = self.entries.iter().any(|e| e.pinned);
        let count_for = |f: VaultFilter| match f {
            VaultFilter::All => self.entries.len(),
            VaultFilter::Pinned => self.entries.iter().filter(|e| e.pinned).count(),
            VaultFilter::Kind(k) => self.entries.iter().filter(|e| e.kind == k).count(),
        };

        let mut tabs: Vec<(&'static str, VaultFilter)> = vec![
            ("全部", VaultFilter::All),
            ("凭证", VaultFilter::Kind(VaultEntryKind::Secret)),
            ("命令", VaultFilter::Kind(VaultEntryKind::Command)),
            ("笔记", VaultFilter::Kind(VaultEntryKind::Note)),
            ("链接", VaultFilter::Kind(VaultEntryKind::Link)),
        ];
        if has_pinned {
            tabs.insert(1, ("置顶", VaultFilter::Pinned));
        }

        div()
            .h(px(48.0))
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
                // Left: clean segmented category tabs
                div()
                    .p(px(2.0))
                    .rounded_lg()
                    .bg(c(BG_CANVAS))
                    .border_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .items_center()
                    .gap_0p5()
                    .children(tabs.into_iter().map(|(label, filter)| {
                        let active = self.filter == filter;
                        let count = count_for(filter);
                        div()
                            .id(SharedString::from(format!("vault-tab-{label}")))
                            .h(px(26.0))
                            .px_2p5()
                            .rounded_md()
                            .cursor_pointer()
                            .bg(if active { c(BG_ACTIVE) } else { c(BG_CANVAS) })
                            .hover(|s| s.bg(if active { c(BG_ACTIVE) } else { c(BG_HOVER) }))
                            .flex()
                            .items_center()
                            .gap_1()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.filter = filter;
                                cx.notify();
                            }))
                            .child(
                                div()
                                    .text_size(fs(12.0))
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
                                    .child(label),
                            )
                            .when(count > 0, |b| {
                                b.child(
                                    div()
                                        .text_size(fs(10.5))
                                        .text_color(c(TEXT_MUTED))
                                        .child(count.to_string()),
                                )
                            })
                    })),
            )
            .child(
                // Right: compact search + primary "+ 新建"
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div().w(px(240.0)).child(
                            Input::new(&self.search_input)
                                .h(px(30.0))
                                .px_2p5()
                                .bg(c(BG_CANVAS))
                                .text_size(fs(12.5))
                                .cleanable(true)
                                .prefix(icon(IconName::Search, 12.5).text_color(c(TEXT_MUTED))),
                        ),
                    )
                    .child(
                        Button::new("vault-new-btn")
                            .small()
                            .primary()
                            .icon(IconName::Plus)
                            .label("新建")
                            .on_click(cx.listener(|this, _, window, cx| {
                                let default_kind = match this.filter {
                                    VaultFilter::Kind(k) => k,
                                    _ => VaultEntryKind::Secret,
                                };
                                this.start_new_entry(default_kind, window, cx);
                            })),
                    ),
            )
            .into_any_element()
    }

    fn render_tag_strip(&self, tags: &[(String, usize)], cx: &mut Context<Self>) -> AnyElement {
        div()
            .px_5()
            .py_1p5()
            .border_b_1()
            .border_color(c(BORDER_SUBTLE))
            .bg(c(BG_CANVAS))
            .flex_shrink_0()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_1p5()
            .children(tags.iter().map(|(tag, cnt)| {
                let active = self
                    .tag_filter
                    .as_deref()
                    .is_some_and(|t| t.eq_ignore_ascii_case(tag));
                let click_tag = tag.clone();
                div()
                    .id(SharedString::from(format!("vault-tag-{tag}")))
                    .px_2()
                    .py(px(1.5))
                    .rounded_md()
                    .cursor_pointer()
                    .bg(if active { c(ACCENT_BLUE_BG) } else { c(BG_PANEL) })
                    .border_1()
                    .border_color(if active {
                        c(ACCENT_BLUE)
                    } else {
                        c(BORDER_SUBTLE)
                    })
                    .hover(|s| s.border_color(c(BORDER_STRONG)))
                    .text_size(fs(11.0))
                    .text_color(if active {
                        c(0x97C4FF)
                    } else {
                        c(TEXT_SECONDARY)
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this
                            .tag_filter
                            .as_deref()
                            .is_some_and(|t| t.eq_ignore_ascii_case(&click_tag))
                        {
                            this.tag_filter = None;
                        } else {
                            this.tag_filter = Some(click_tag.clone());
                        }
                        cx.notify();
                    }))
                    .child(format!("#{tag} {cnt}"))
            }))
            .into_any_element()
    }

    fn render_main_list(
        &self,
        items: &[VaultEntry],
        drawer_open: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if items.is_empty() {
            return self.render_empty_stage(cx);
        }

        div()
            .id("vault-main-scroll")
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_y_scroll()
            .px_5()
            .py_4()
            .flex()
            .flex_col()
            .items_center()
            .child(
                div()
                    .w_full()
                    .when(!drawer_open, |d| d.max_w(px(960.0)))
                    .flex()
                    .flex_col()
                    .gap_2()
                    .children(items.iter().map(|entry| self.render_entry_card(entry, cx))),
            )
            .into_any_element()
    }

    fn render_entry_card(&self, entry: &VaultEntry, cx: &mut Context<Self>) -> AnyElement {
        let selected =
            self.detail_open && self.selected_id.as_deref() == Some(entry.id.as_str());
        let (ic, ic_color) = kind_icon(entry.kind);
        let tint_bg = kind_tint_bg(entry.kind);
        let subtitle = entry_subtitle(entry);

        let id_select = entry.id.clone();
        let id_fill = entry.id.clone();
        let entry_cmd = entry.clone();
        let entry_agent = entry.clone();
        let entry_copy = entry.clone();
        let entry_edit = entry.clone();
        let link_url = entry.target.clone();

        div()
            .id(SharedString::from(format!("vault-card-{}", entry.id)))
            .px_3p5()
            .py_2p5()
            .rounded_xl()
            .cursor_pointer()
            .bg(if selected { c(BG_ACTIVE) } else { c(BG_PANEL) })
            .border_1()
            .border_color(if selected {
                c(ACCENT_BLUE)
            } else {
                c(BORDER_SUBTLE)
            })
            .hover(|s| {
                s.bg(if selected { c(BG_ACTIVE) } else { c(BG_CARD) })
                    .border_color(if selected {
                        c(ACCENT_BLUE)
                    } else {
                        c(BORDER_STRONG)
                    })
            })
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.select_entry(id_select.clone(), cx);
            }))
            .child(
                // Left: Icon badge + Title + Env + Subtitle + Tags
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .w(px(32.0))
                            .h(px(32.0))
                            .rounded_lg()
                            .flex_shrink_0()
                            .bg(c(tint_bg))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon(ic, 14.5).text_color(c(ic_color))),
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
                                            .min_w_0()
                                            .truncate()
                                            .text_size(fs(13.0))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(c(TEXT_PRIMARY))
                                            .child(entry.title.clone()),
                                    )
                                    .when(entry.pinned, |r| {
                                        r.child(
                                            icon(IconName::Pin, 11.0).text_color(c(ACCENT_AMBER)),
                                        )
                                    })
                                    .when_some(entry.env, |r, env| {
                                        let (bg, border, fg) = env_badge_colors(env);
                                        r.child(
                                            div()
                                                .flex_shrink_0()
                                                .px_1p5()
                                                .py(px(0.5))
                                                .rounded_sm()
                                                .bg(c(bg))
                                                .border_1()
                                                .border_color(c(border))
                                                .text_size(fs(9.5))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(c(fg))
                                                .child(env.badge_text()),
                                        )
                                    }),
                            )
                            .when(!subtitle.is_empty() || !entry.tags.is_empty(), |col| {
                                col.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .min_w_0()
                                        .when(!subtitle.is_empty(), |r| {
                                            r.child(
                                                div()
                                                    .min_w_0()
                                                    .truncate()
                                                    .text_size(fs(11.5))
                                                    .text_color(c(TEXT_MUTED))
                                                    .child(subtitle),
                                            )
                                        })
                                        .children(entry.tags.iter().take(3).map(|t| {
                                            div()
                                                .flex_shrink_0()
                                                .text_size(fs(10.5))
                                                .text_color(c(TEXT_MUTED))
                                                .child(format!("#{t}"))
                                        })),
                                )
                            }),
                    ),
            )
            .child(
                // Right: Direct 1-click actions (never require opening detail first)
                div()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap_1()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .when(entry.kind == VaultEntryKind::Secret && entry.has_secret, |r| {
                        r.child(row_chip_btn(
                            SharedString::from(format!("vc-tty-{}", entry.id)),
                            IconName::Terminal,
                            "填终端",
                            "直接写入当前终端 PTY 并回车（不经过剪贴板）",
                            true,
                            cx.listener(move |_, _, _, cx| {
                                cx.emit(VaultEvent::FillSecretToTerminal {
                                    entry_id: id_fill.clone(),
                                    submit_enter: true,
                                });
                            }),
                        ))
                    })
                    .when(entry.kind == VaultEntryKind::Command, |r| {
                        r.child(row_chip_btn(
                            SharedString::from(format!("vc-cmd-{}", entry.id)),
                            IconName::Terminal,
                            "发终端",
                            "发送到当前活动终端（默认不回车）",
                            true,
                            cx.listener(move |_, _, _, cx| {
                                cx.emit(VaultEvent::SendCommandToTerminal {
                                    entry: entry_cmd.clone(),
                                    execute: false,
                                });
                            }),
                        ))
                    })
                    .when(entry.kind == VaultEntryKind::Link, |r| {
                        r.child(row_chip_btn(
                            SharedString::from(format!("vc-open-{}", entry.id)),
                            IconName::Link2,
                            "打开",
                            "在浏览器中打开",
                            true,
                            cx.listener(move |_, _, _, cx| {
                                cx.emit(VaultEvent::OpenUrl(link_url.clone()));
                            }),
                        ))
                    })
                    .child(row_chip_btn(
                        SharedString::from(format!("vc-ai-{}", entry.id)),
                        IconName::Sparkles,
                        "AI",
                        "引用到当前 AI 对话（凭证自动脱敏）",
                        false,
                        cx.listener(move |_, _, _, cx| {
                            cx.emit(VaultEvent::AttachEntryToAgent {
                                entry: entry_agent.clone(),
                            });
                        }),
                    ))
                    .child(
                        action_button(SharedString::from(format!("vc-copy-{}", entry.id)))
                            .icon(IconName::Copy)
                            .tooltip("复制")
                            .on_click(cx.listener(move |this, _, _, cx| match entry_copy.kind {
                                VaultEntryKind::Secret => {
                                    this.copy_primary_secret(&entry_copy.id, cx);
                                }
                                VaultEntryKind::Command => {
                                    this.copy_plain(
                                        &entry_copy.id,
                                        "命令",
                                        entry_copy.content.clone(),
                                        cx,
                                    );
                                }
                                VaultEntryKind::Note => {
                                    this.copy_plain(
                                        &entry_copy.id,
                                        "笔记",
                                        entry_copy.content.clone(),
                                        cx,
                                    );
                                }
                                VaultEntryKind::Link => {
                                    this.copy_plain(
                                        &entry_copy.id,
                                        "链接",
                                        entry_copy.target.clone(),
                                        cx,
                                    );
                                }
                            })),
                    )
                    .child(
                        action_button(SharedString::from(format!("vc-edit-{}", entry.id)))
                            .icon(IconName::Pencil)
                            .tooltip("编辑")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.start_edit_entry(&entry_edit, window, cx);
                            })),
                    ),
            )
            .into_any_element()
    }

    fn render_empty_stage(&self, cx: &mut Context<Self>) -> AnyElement {
        let is_search_empty = !self.entries.is_empty();
        div()
            .flex_1()
            .h_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_3()
            .px_6()
            .child(
                div()
                    .w(px(44.0))
                    .h(px(44.0))
                    .rounded_2xl()
                    .bg(c(BG_PANEL))
                    .border_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon(IconName::BookOpen, 20.0).text_color(c(TEXT_MUTED))),
            )
            .child(
                div()
                    .text_size(fs(14.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(c(TEXT_PRIMARY))
                    .child(if is_search_empty {
                        "没有匹配的条目"
                    } else {
                        "快速记录常用密码、命令、笔记与链接"
                    }),
            )
            .child(
                div()
                    .text_size(fs(12.0))
                    .text_color(c(TEXT_MUTED))
                    .child("任意页面按 Ctrl+Shift+K 秒搜调用 · 终端 sudo 自动提示一键填密"),
            )
            .when(!is_search_empty, |d| {
                d.child(
                    div()
                        .pt_2()
                        .flex()
                        .items_center()
                        .gap_2()
                        .children(VaultEntryKind::ALL.into_iter().map(|kind| {
                            let (ic, _) = kind_icon(kind);
                            Button::new(SharedString::from(format!("vault-empty-{kind:?}")))
                                .small()
                                .icon(ic)
                                .label(format!("存{}", kind.short_label_zh()))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.start_new_entry(kind, window, cx);
                                }))
                        })),
                )
            })
            .into_any_element()
    }

    fn render_detail_drawer(&self, entry: &VaultEntry, cx: &mut Context<Self>) -> AnyElement {
        let (ic, ic_color) = kind_icon(entry.kind);
        let is_revealed = self.revealed_id.as_deref() == Some(entry.id.as_str());
        let revealed = if is_revealed {
            self.revealed_payload.as_ref()
        } else {
            None
        };
        let confirming_delete = self.confirm_delete_id.as_deref() == Some(entry.id.as_str());

        let id_pin = entry.id.clone();
        let entry_edit = entry.clone();
        let id_del = entry.id.clone();
        let id_del_confirm = entry.id.clone();
        let id_reveal = entry.id.clone();

        div()
            .w(px(380.0))
            .flex_shrink_0()
            .h_full()
            .bg(c(BG_PANEL))
            .border_l_1()
            .border_color(c(BORDER_SUBTLE))
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(
                div()
                    .h(px(46.0))
                    .px_4()
                    .border_b_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex_shrink_0()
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
                            .gap_2()
                            .child(icon(ic, 14.5).text_color(c(ic_color)))
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(fs(13.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(c(TEXT_PRIMARY))
                                    .child(entry.title.clone()),
                            ),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap_0p5()
                            .child(
                                action_button("vd-pin")
                                    .icon(IconName::Pin)
                                    .tooltip(if entry.pinned { "取消置顶" } else { "置顶" })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.toggle_pin(&id_pin, cx);
                                    })),
                            )
                            .child(
                                action_button("vd-edit")
                                    .icon(IconName::Pencil)
                                    .tooltip("编辑")
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.start_edit_entry(&entry_edit, window, cx);
                                    })),
                            )
                            .when(!confirming_delete, |d| {
                                d.child(
                                    action_button("vd-del")
                                        .icon(IconName::Trash)
                                        .tooltip("删除")
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.confirm_delete_id = Some(id_del.clone());
                                            cx.notify();
                                        })),
                                )
                            })
                            .when(confirming_delete, |d| {
                                d.child(
                                    Button::new("vd-del-ok")
                                        .xsmall()
                                        .danger()
                                        .label("删除")
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.delete_entry(&id_del_confirm, cx);
                                        })),
                                )
                            })
                            .child(
                                action_button("vd-close")
                                    .icon(IconName::X)
                                    .tooltip("关闭详情")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.detail_open = false;
                                        this.clear_revealed();
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
            .child(
                div()
                    .id("vault-drawer-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p_4()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .when(entry.kind == VaultEntryKind::Secret, |d| {
                        d.child(self.render_drawer_secret(entry, revealed, is_revealed, &id_reveal, cx))
                    })
                    .when(entry.kind == VaultEntryKind::Command, |d| {
                        let vars = extract_command_variables(&entry.content);
                        d.child(
                            div()
                                .p_3()
                                .rounded_lg()
                                .bg(c(BG_INPUT))
                                .border_1()
                                .border_color(c(BORDER_SUBTLE))
                                .font_family("JetBrains Mono")
                                .text_size(fs(12.0))
                                .text_color(c(TEXT_PRIMARY))
                                .child(entry.content.clone()),
                        )
                        .when(!vars.is_empty(), |box_d| {
                            box_d.child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .gap_1()
                                    .children(vars.into_iter().map(|v| {
                                        div()
                                            .px_1p5()
                                            .py(px(1.0))
                                            .rounded_sm()
                                            .bg(c(ACCENT_BLUE_BG))
                                            .text_size(fs(10.5))
                                            .text_color(c(0x97C4FF))
                                            .child(format!("{{{{{v}}}}}"))
                                    })),
                            )
                        })
                    })
                    .when(entry.kind == VaultEntryKind::Note, |d| {
                        d.child(
                            TextView::markdown(
                                SharedString::from(format!("vault-note-{}", entry.id)),
                                entry.content.clone(),
                            )
                            .selectable(true),
                        )
                    })
                    .when(entry.kind == VaultEntryKind::Link, |d| {
                        d.child(
                            div()
                                .p_2p5()
                                .rounded_lg()
                                .bg(c(BG_INPUT))
                                .border_1()
                                .border_color(c(BORDER_SUBTLE))
                                .text_size(fs(12.0))
                                .text_color(c(ACCENT_BLUE))
                                .child(entry.target.clone()),
                        )
                    })
                    .when(!entry.notes.trim().is_empty(), |d| {
                        d.child(
                            div()
                                .pt_1()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(
                                    div()
                                        .text_size(fs(11.0))
                                        .text_color(c(TEXT_MUTED))
                                        .child("备注"),
                                )
                                .child(
                                    div()
                                        .text_size(fs(12.0))
                                        .text_color(c(TEXT_SECONDARY))
                                        .child(entry.notes.clone()),
                                ),
                        )
                    }),
            )
            .into_any_element()
    }

    fn render_drawer_secret(
        &self,
        entry: &VaultEntry,
        revealed: Option<&aio_workbench::VaultSecretPayload>,
        is_revealed: bool,
        id_reveal: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut rows: Vec<AnyElement> = Vec::new();
        if !entry.username.trim().is_empty() {
            let id = entry.id.clone();
            let val = entry.username.clone();
            rows.push(self.drawer_kv("账号", val.clone(), false, "vdk-u", move |t, cx| {
                t.copy_plain(&id, "账号", val.clone(), cx);
            }, cx));
        }
        if !entry.target.trim().is_empty() {
            let id = entry.id.clone();
            let val = entry.target.clone();
            rows.push(self.drawer_kv("地址", val.clone(), false, "vdk-t", move |t, cx| {
                t.copy_plain(&id, "地址", val.clone(), cx);
            }, cx));
        }
        if entry.has_secret {
            let id = entry.id.clone();
            let val = revealed
                .map(|r| r.primary.clone())
                .unwrap_or_else(|| "••••••••••••".to_owned());
            rows.push(self.drawer_kv("密码", val, true, "vdk-p", move |t, cx| {
                t.copy_primary_secret(&id, cx);
            }, cx));
        }
        for (i, lbl) in entry.extra_secret_labels.iter().enumerate() {
            let id = entry.id.clone();
            let l_copy = lbl.clone();
            let val = revealed
                .and_then(|r| r.extras.iter().find(|f| &f.label == lbl))
                .map(|f| f.value.clone())
                .unwrap_or_else(|| "••••••••".to_owned());
            rows.push(self.drawer_kv(
                lbl,
                val,
                true,
                SharedString::from(format!("vdk-e-{i}")),
                move |t, cx| t.copy_extra_secret(&id, &l_copy, cx),
                cx,
            ));
        }
        if let Some(binding) = &entry.terminal_binding {
            rows.push(
                div()
                    .py_1p5()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(fs(11.5))
                            .text_color(c(TEXT_MUTED))
                            .child("自动填密"),
                    )
                    .child(
                        div()
                            .text_size(fs(11.5))
                            .text_color(c(ACCENT_BLUE))
                            .child(binding.display_label()),
                    )
                    .into_any_element(),
            );
        }

        let reveal_id = id_reveal.to_owned();
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .p_3()
                    .rounded_xl()
                    .bg(c(BG_CARD))
                    .border_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .children(rows),
            )
            .when(entry.has_secret || !entry.extra_secret_labels.is_empty(), |d| {
                d.child(
                    action_button("vd-toggle-reveal")
                        .icon(if is_revealed {
                            IconName::EyeOff
                        } else {
                            IconName::Eye
                        })
                        .label(if is_revealed { "隐藏明文" } else { "查看明文" })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.toggle_reveal_secret(&reveal_id, cx);
                        })),
                )
            })
            .into_any_element()
    }

    fn drawer_kv(
        &self,
        label: &str,
        value: String,
        mono: bool,
        btn_id: impl Into<gpui::ElementId>,
        on_copy: impl Fn(&mut Self, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .py_1()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                div()
                    .w(px(56.0))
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
                    .text_size(fs(12.0))
                    .text_color(c(TEXT_PRIMARY))
                    .child(value),
            )
            .child(
                action_button(btn_id)
                    .icon(IconName::Copy)
                    .tooltip("复制")
                    .on_click(cx.listener(move |this, _, _, cx| on_copy(this, cx))),
            )
            .into_any_element()
    }

    /// Full-canvas Linear / Issue-editor style two-column create/edit page:
    /// - Top action bar: `← 新建条目` (left) | `取消` `保存` (right)
    /// - Left editorial writing canvas: borderless large title + single clean primary content surface
    /// - Right 272px attribute sidebar: flat borderless KV rows with semantic color values + tags
    fn render_editor_page(&self, cx: &mut Context<Self>) -> AnyElement {
        let is_edit = self.editing_id.is_some();
        let kind = self.form_kind;
        let (kind_ic, kind_color) = kind_icon(kind);
        let weak_kind = cx.entity().downgrade();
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

        let live_cmd_vars = if kind == VaultEntryKind::Command {
            extract_command_variables(&self.content_input.read(cx).value())
        } else {
            Vec::new()
        };
        let live_tags = parse_tags(&self.tags_input.read(cx).value());

        // Right-panel flat borderless attribute dropdowns
        let kind_dropdown = matched_dropdown_menu(
            attr_dropdown_trigger(
                "ve-attr-kind",
                "类型",
                kind.label_zh().to_owned(),
                kind_color,
                Some((kind_ic, kind_color)),
            ),
            true,
            232.0,
            move |mut menu, _, _| {
                for k in VaultEntryKind::ALL {
                    let w = weak_kind.clone();
                    let (ic, _) = kind_icon(k);
                    menu = menu.item(
                        PopupMenuItem::new(k.label_zh())
                            .icon(ic)
                            .checked(kind == k)
                            .on_click(move |_, _, cx| {
                                let _ = w.update(cx, |this, cx| {
                                    this.form_kind = k;
                                    this.form_note_preview = false;
                                    cx.notify();
                                });
                            }),
                    );
                }
                menu
            },
        );

        let env_dropdown = matched_dropdown_menu(
            attr_dropdown_trigger("ve-attr-env", "环境", env_text, env_color, None),
            true,
            232.0,
            move |mut menu, _, _| {
                let w_none = weak_env.clone();
                menu = menu.item(
                    PopupMenuItem::new("无")
                        .checked(current_env.is_none())
                        .on_click(move |_, _, cx| {
                            let _ = w_none.update(cx, |this, cx| {
                                this.form_env = None;
                                cx.notify();
                            });
                        }),
                );
                for env in VaultEnv::ALL {
                    let w = weak_env.clone();
                    let lbl = format!("{} · {}", env.label_zh(), env.badge_text());
                    menu = menu.item(
                        PopupMenuItem::new(lbl)
                            .checked(current_env == Some(env))
                            .on_click(move |_, _, cx| {
                                let _ = w.update(cx, |this, cx| {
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
            attr_dropdown_trigger(
                "ve-attr-bind",
                "自动填密",
                bind_label,
                if current_bind.is_some() {
                    ACCENT_BLUE
                } else {
                    TEXT_MUTED
                },
                None,
            ),
            true,
            232.0,
            move |mut menu, _, _| {
                for (lbl, val) in binding_choices.clone() {
                    let w = weak_bind.clone();
                    let checked = current_bind == val;
                    menu = menu.item(
                        PopupMenuItem::new(lbl)
                            .checked(checked)
                            .on_click(move |_, _, cx| {
                                let val = val.clone();
                                let _ = w.update(cx, |this, cx| {
                                    this.form_binding = val;
                                    cx.notify();
                                });
                            }),
                    );
                }
                menu
            },
        );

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
                // Full-width top action header
                div()
                    .h(px(48.0))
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
                            .gap_2()
                            .child(
                                action_button("ve-back")
                                    .icon(IconName::ArrowLeft)
                                    .tooltip("返回列表 (Esc)")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.editing = false;
                                        this.form_error = None;
                                        cx.notify();
                                    })),
                            )
                            .child(icon(kind_ic, 14.5).text_color(c(kind_color)))
                            .child(
                                div()
                                    .text_size(fs(13.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(c(TEXT_PRIMARY))
                                    .child(if is_edit {
                                        format!("编辑{}", kind.short_label_zh())
                                    } else {
                                        format!("新建{}", kind.short_label_zh())
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                action_button("ve-cancel")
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
                                    .label(if is_edit { "保存修改" } else { "保存条目" })
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.save_form(window, cx);
                                    })),
                            ),
                    ),
            )
            .child(
                // Two-column editorial canvas (left) + attribute sidebar (right)
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .overflow_hidden()
                    .child(
                        // Left: airy borderless editorial canvas
                        div()
                            .id("vault-editor-canvas")
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .overflow_y_scroll()
                            .px_10()
                            .py_7()
                            .child(
                                div()
                                    .w_full()
                                    .max_w(px(860.0))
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
                                        // Borderless large document title input with subtle bottom hairline
                                        div()
                                            .pb_2p5()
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
                                    .when(kind == VaultEntryKind::Secret, |d| {
                                        d.child(
                                            // Unified clean credential block: label + borderless input rows
                                            div()
                                                .flex()
                                                .flex_col()
                                                .gap_2()
                                                .child(section_heading("凭据信息"))
                                                .child(
                                                    div()
                                                        .rounded_xl()
                                                        .bg(c(BG_PANEL))
                                                        .border_1()
                                                        .border_color(c(BORDER_SUBTLE))
                                                        .overflow_hidden()
                                                        .flex()
                                                        .flex_col()
                                                        .child(inline_field_row(
                                                            "密码 / Token",
                                                            Input::new(&self.secret_input)
                                                                .appearance(false)
                                                                .bordered(false)
                                                                .mask_toggle()
                                                                .h(px(36.0))
                                                                .px_0()
                                                                .text_size(fs(13.0)),
                                                            true,
                                                        ))
                                                        .child(inline_field_row(
                                                            "账号",
                                                            Input::new(&self.username_input)
                                                                .appearance(false)
                                                                .bordered(false)
                                                                .h(px(36.0))
                                                                .px_0()
                                                                .text_size(fs(13.0)),
                                                            true,
                                                        ))
                                                        .child(inline_field_row(
                                                            "地址",
                                                            Input::new(&self.target_input)
                                                                .appearance(false)
                                                                .bordered(false)
                                                                .h(px(36.0))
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
                                                            .child(section_heading("额外密钥字段（每行 名称=值）"))
                                                            .child(editorial_textarea(
                                                                &self.extra_secrets_input,
                                                                true,
                                                            )),
                                                    )
                                                }),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .flex_col()
                                                .gap_2()
                                                .child(section_heading("说明与备注"))
                                                .child(editorial_textarea(&self.notes_input, false)),
                                        )
                                    })
                                    .when(kind == VaultEntryKind::Command, |d| {
                                        d.child(
                                            div()
                                                .flex()
                                                .flex_col()
                                                .gap_2()
                                                .child(
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .justify_between()
                                                        .gap_2()
                                                        .child(section_heading("命令内容"))
                                                        .when(!live_cmd_vars.is_empty(), |row| {
                                                            row.child(
                                                                div()
                                                                    .flex()
                                                                    .flex_wrap()
                                                                    .items_center()
                                                                    .gap_1()
                                                                    .children(
                                                                        live_cmd_vars
                                                                            .into_iter()
                                                                            .map(|v| {
                                                                                div()
                                                                                    .px_1p5()
                                                                                    .py(px(1.0))
                                                                                    .rounded_sm()
                                                                                    .bg(c(ACCENT_BLUE_BG))
                                                                                    .text_size(fs(
                                                                                        10.5,
                                                                                    ))
                                                                                    .text_color(c(
                                                                                        0x97C4FF,
                                                                                    ))
                                                                                    .child(format!(
                                                                                        "{{{{{v}}}}}"
                                                                                    ))
                                                                            }),
                                                                    ),
                                                            )
                                                        }),
                                                )
                                                .child(editorial_textarea(&self.content_input, true)),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .flex_col()
                                                .gap_2()
                                                .child(section_heading("使用说明"))
                                                .child(editorial_textarea(&self.notes_input, false)),
                                        )
                                    })
                                    .when(kind == VaultEntryKind::Note, |d| {
                                        let preview_md = self.content_input.read(cx).value().to_string();
                                        d.child(
                                            div()
                                                .flex()
                                                .flex_col()
                                                .gap_2()
                                                .child(
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .justify_between()
                                                        .child(section_heading("正文内容（支持 Markdown）"))
                                                        .child(
                                                            div()
                                                                .p(px(2.0))
                                                                .rounded_md()
                                                                .bg(c(BG_PANEL))
                                                                .border_1()
                                                                .border_color(c(BORDER_SUBTLE))
                                                                .flex()
                                                                .items_center()
                                                                .gap_0p5()
                                                                .child(note_mode_tab(
                                                                    "ve-note-edit",
                                                                    "编辑",
                                                                    !self.form_note_preview,
                                                                    false,
                                                                    cx,
                                                                ))
                                                                .child(note_mode_tab(
                                                                    "ve-note-preview",
                                                                    "预览",
                                                                    self.form_note_preview,
                                                                    true,
                                                                    cx,
                                                                )),
                                                        ),
                                                )
                                                .when(!self.form_note_preview, |col| {
                                                    col.child(editorial_textarea(
                                                        &self.content_input,
                                                        false,
                                                    ))
                                                })
                                                .when(self.form_note_preview, |col| {
                                                    col.child(
                                                        div()
                                                            .min_h(px(240.0))
                                                            .p_4()
                                                            .rounded_xl()
                                                            .bg(c(BG_PANEL))
                                                            .border_1()
                                                            .border_color(c(BORDER_SUBTLE))
                                                            .child(if preview_md.trim().is_empty() {
                                                                div()
                                                                    .text_xs()
                                                                    .text_color(c(TEXT_MUTED))
                                                                    .child("暂无正文内容")
                                                                    .into_any_element()
                                                            } else {
                                                                TextView::markdown(
                                                                    "vault-editor-md-preview",
                                                                    preview_md,
                                                                )
                                                                .selectable(true)
                                                                .into_any_element()
                                                            }),
                                                    )
                                                }),
                                        )
                                    })
                                    .when(kind == VaultEntryKind::Link, |d| {
                                        d.child(
                                            div()
                                                .flex()
                                                .flex_col()
                                                .gap_2()
                                                .child(section_heading("链接地址"))
                                                .child(
                                                    div()
                                                        .rounded_xl()
                                                        .bg(c(BG_PANEL))
                                                        .border_1()
                                                        .border_color(c(BORDER_SUBTLE))
                                                        .px_3p5()
                                                        .flex()
                                                        .items_center()
                                                        .gap_2()
                                                        .child(
                                                            icon(IconName::Link2, 14.0)
                                                                .text_color(c(0xA78BFA)),
                                                        )
                                                        .child(
                                                            div().flex_1().min_w_0().child(
                                                                Input::new(&self.target_input)
                                                                    .appearance(false)
                                                                    .bordered(false)
                                                                    .h(px(38.0))
                                                                    .px_0()
                                                                    .text_size(fs(13.0)),
                                                            ),
                                                        ),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .flex_col()
                                                .gap_2()
                                                .child(section_heading("说明与备注"))
                                                .child(editorial_textarea(&self.notes_input, false)),
                                        )
                                    }),
                            ),
                    )
                    .child(
                        // Right: calm 272px attribute sidebar (flat borderless KV rows)
                        div()
                            .w(px(272.0))
                            .flex_shrink_0()
                            .h_full()
                            .bg(c(BG_PANEL))
                            .border_l_1()
                            .border_color(c(BORDER_SUBTLE))
                            .p_5()
                            .flex()
                            .flex_col()
                            .justify_between()
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .child(
                                        div()
                                            .mb_2()
                                            .text_size(fs(12.0))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(c(TEXT_MUTED))
                                            .child("条目属性"),
                                    )
                                    .child(kind_dropdown)
                                    .child(env_dropdown)
                                    .when(kind == VaultEntryKind::Secret, |col| {
                                        col.child(bind_dropdown)
                                    })
                                    .child(
                                        // Flat borderless pin toggle row
                                        div()
                                            .id("ve-attr-pin")
                                            .h(px(34.0))
                                            .px_2()
                                            .rounded_md()
                                            .cursor_pointer()
                                            .hover(|s| s.bg(c(BG_HOVER)))
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.form_pinned = !this.form_pinned;
                                                cx.notify();
                                            }))
                                            .child(
                                                div()
                                                    .w(px(64.0))
                                                    .flex_shrink_0()
                                                    .text_size(fs(12.5))
                                                    .text_color(c(TEXT_SECONDARY))
                                                    .child("置顶"),
                                            )
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .flex()
                                                    .items_center()
                                                    .justify_between()
                                                    .child(
                                                        div()
                                                            .text_size(fs(12.5))
                                                            .font_weight(if self.form_pinned {
                                                                FontWeight::MEDIUM
                                                            } else {
                                                                FontWeight::NORMAL
                                                            })
                                                            .text_color(if self.form_pinned {
                                                                c(ACCENT_AMBER)
                                                            } else {
                                                                c(TEXT_MUTED)
                                                            })
                                                            .child(if self.form_pinned {
                                                                "已置顶"
                                                            } else {
                                                                "否"
                                                            }),
                                                    )
                                                    .child(icon(IconName::Pin, 12.0).text_color(
                                                        if self.form_pinned {
                                                            c(ACCENT_AMBER)
                                                        } else {
                                                            c(TEXT_MUTED)
                                                        },
                                                    )),
                                            ),
                                    )
                                    .child(div().h(px(1.0)).my_3().bg(c(BORDER_SUBTLE)))
                                    .child(
                                        div()
                                            .px_2()
                                            .flex()
                                            .flex_col()
                                            .gap_2()
                                            .child(
                                                div()
                                                    .text_size(fs(12.0))
                                                    .text_color(c(TEXT_SECONDARY))
                                                    .child("标签"),
                                            )
                                            .child(
                                                Input::new(&self.tags_input)
                                                    .h(px(32.0))
                                                    .px_2p5()
                                                    .bg(c(BG_CANVAS))
                                                    .text_size(fs(12.5)),
                                            )
                                            .when(!live_tags.is_empty(), |col| {
                                                col.child(
                                                    div()
                                                        .flex()
                                                        .flex_wrap()
                                                        .gap_1()
                                                        .children(live_tags.into_iter().map(|t| {
                                                            div()
                                                                .px_1p5()
                                                                .py(px(1.5))
                                                                .rounded_sm()
                                                                .bg(c(BG_CARD))
                                                                .border_1()
                                                                .border_color(c(BORDER_SUBTLE))
                                                                .text_size(fs(10.5))
                                                                .text_color(c(TEXT_SECONDARY))
                                                                .child(format!("#{t}"))
                                                        })),
                                                )
                                            }),
                                    ),
                            )
                            .when(kind == VaultEntryKind::Secret, |col| {
                                col.child(
                                    div()
                                        .pt_3()
                                        .border_t_1()
                                        .border_color(c(BORDER_SUBTLE))
                                        .flex()
                                        .items_start()
                                        .gap_1p5()
                                        .child(
                                            icon(IconName::Shield, 12.5)
                                                .text_color(c(TEXT_MUTED)),
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .text_size(fs(11.0))
                                                .text_color(c(TEXT_MUTED))
                                                .child(
                                                    "密码通过系统凭据库加密存储，绝不明文写入 SQLite；PROD 环境发给 AI 前会二次确认。",
                                                ),
                                        ),
                                )
                            }),
                    ),
            )
            .into_any_element()
    }
}

fn section_heading(text: &'static str) -> impl IntoElement {
    div()
        .text_size(fs(12.0))
        .font_weight(FontWeight::MEDIUM)
        .text_color(c(TEXT_SECONDARY))
        .child(text)
}

fn inline_field_row(label: &'static str, input: Input, bottom_divider: bool) -> AnyElement {
    div()
        .px_3p5()
        .py_0p5()
        .when(bottom_divider, |d| {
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
        .bg(c(BG_PANEL))
        .rounded(px(10.0))
        .text_size(fs(13.0));
    if mono {
        ta = ta.font_family("JetBrains Mono");
    }
    ta
}

fn attr_dropdown_trigger(
    id: &'static str,
    label: &'static str,
    value: String,
    value_color: u32,
    value_icon: Option<(IconName, u32)>,
) -> Button {
    Button::new(id)
        .ghost()
        .w_full()
        .h(px(34.0))
        .px_2()
        .rounded_md()
        .child(
            div()
                .w_full()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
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
                        .justify_between()
                        .gap_1p5()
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
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(c(value_color))
                                        .child(value),
                                ),
                        )
                        .child(icon(IconName::ChevronDown, 12.0).text_color(c(TEXT_MUTED))),
                ),
        )
}

fn note_mode_tab(
    id: &'static str,
    label: &'static str,
    active: bool,
    target_preview: bool,
    cx: &mut Context<VaultView>,
) -> AnyElement {
    div()
        .id(id)
        .px_2()
        .py(px(2.0))
        .rounded_sm()
        .cursor_pointer()
        .bg(if active { c(BG_ACTIVE) } else { c(BG_PANEL) })
        .text_size(fs(11.0))
        .text_color(if active {
            c(TEXT_PRIMARY)
        } else {
            c(TEXT_MUTED)
        })
        .on_click(cx.listener(move |this, _, _, cx| {
            this.form_note_preview = target_preview;
            cx.notify();
        }))
        .child(label)
        .into_any_element()
}

fn row_chip_btn(
    id: impl Into<gpui::ElementId>,
    ic: IconName,
    label: &'static str,
    tooltip_text: &'static str,
    accent: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> AnyElement {
    div()
        .id(id)
        .h(px(26.0))
        .px_2()
        .rounded_md()
        .cursor_pointer()
        .bg(if accent { c(ACCENT_BLUE_BG) } else { c(BG_CARD) })
        .border_1()
        .border_color(if accent {
            c(0x264470)
        } else {
            c(BORDER_SUBTLE)
        })
        .hover(|s| {
            s.bg(if accent { c(0x1D3354) } else { c(BG_HOVER) })
                .border_color(if accent {
                    c(ACCENT_BLUE)
                } else {
                    c(BORDER_STRONG)
                })
        })
        .tooltip(tip(tooltip_text))
        .flex()
        .items_center()
        .gap_1()
        .text_size(fs(11.0))
        .font_weight(FontWeight::MEDIUM)
        .text_color(if accent {
            c(0x97C4FF)
        } else {
            c(TEXT_SECONDARY)
        })
        .on_click(on_click)
        .child(icon(ic, 11.5))
        .child(label)
        .into_any_element()
}

fn entry_subtitle(entry: &VaultEntry) -> String {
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
            if parts.is_empty() && entry.has_secret {
                "已保存加密密码".to_owned()
            } else {
                parts.join(" · ")
            }
        }
        VaultEntryKind::Command => entry
            .content
            .lines()
            .next()
            .unwrap_or_default()
            .trim()
            .to_owned(),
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
