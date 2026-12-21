use aio_workbench::{
    VaultEntry, VaultEntryKind, VaultEnv, VaultTerminalBinding, extract_command_variables,
};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, px,
};
use gpui_component::Sizable as _;
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Input, Textarea};
use gpui_component::text::TextView;

use super::{VaultEvent, VaultFilter, VaultView};
use crate::theme::{
    ACCENT_AMBER, ACCENT_AMBER_BG, ACCENT_BLUE, ACCENT_BLUE_BG, ACCENT_GREEN, ACCENT_GREEN_BG,
    ACCENT_RED, ACCENT_RED_BG, BG_ACTIVE, BG_CANVAS, BG_CARD, BG_CHROME, BG_HOVER, BG_INPUT,
    BG_PANEL, BORDER_STRONG, BORDER_SUBTLE, IconName, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY,
    action_button, c, fs, icon,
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
        sidebar: Option<SidebarLayout>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let filtered = self.filtered_entries(cx);
        let selected = self.selected_entry();

        div()
            .id("vault-workspace")
            .flex_1()
            .min_w_0()
            .h_full()
            .bg(c(BG_CANVAS))
            .flex()
            .overflow_hidden()
            .when_some(sidebar, |d, layout| d.child(self.render_sidebar(layout, cx)))
            .child(self.render_entry_list(&filtered, cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .bg(c(BG_CANVAS))
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .child(if self.editing {
                        self.render_editor(cx)
                    } else if let Some(entry) = selected {
                        self.render_detail(&entry, cx)
                    } else {
                        self.render_empty_detail(cx)
                    }),
            )
    }

    fn render_sidebar(&self, layout: SidebarLayout, cx: &mut Context<Self>) -> AnyElement {
        let total = self.entries.len();
        let pinned_count = self.entries.iter().filter(|e| e.pinned).count();
        let count_kind = |k: VaultEntryKind| self.entries.iter().filter(|e| e.kind == k).count();
        let tags = self.all_tags();

        let nav_row = |id: &'static str,
                       active: bool,
                       ic: IconName,
                       ic_color: u32,
                       label: &'static str,
                       count: usize,
                       filter: VaultFilter| {
            div()
                .id(id)
                .h(px(30.0))
                .px_2p5()
                .rounded_md()
                .cursor_pointer()
                .bg(if active { c(BG_ACTIVE) } else { c(BG_PANEL) })
                .hover(|s| s.bg(if active { c(BG_ACTIVE) } else { c(BG_HOVER) }))
                .flex()
                .items_center()
                .justify_between()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.filter = filter;
                    this.tag_filter = None;
                    cx.notify();
                }))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(icon(ic, 13.5).text_color(c(ic_color)))
                        .child(
                            div()
                                .text_size(fs(12.5))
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
                        ),
                )
                .child(
                    div()
                        .text_size(fs(11.0))
                        .text_color(c(TEXT_MUTED))
                        .child(count.to_string()),
                )
        };

        layout
            .panel()
            .bg(c(BG_PANEL))
            .overflow_hidden()
            .child(
                div()
                    .h(px(40.0))
                    .px_3()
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
                            .gap_1p5()
                            .child(icon(IconName::BookOpen, 14.0).text_color(c(ACCENT_BLUE)))
                            .child(
                                div()
                                    .text_size(fs(13.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(c(TEXT_PRIMARY))
                                    .child("知识库"),
                            ),
                    )
                    .child(
                        Button::new("vault-new-btn")
                            .xsmall()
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
            .child(
                div()
                    .id("vault-sidebar-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p_2()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(nav_row(
                        "vault-nav-all",
                        self.filter == VaultFilter::All && self.tag_filter.is_none(),
                        IconName::BookOpen,
                        TEXT_SECONDARY,
                        "全部条目",
                        total,
                        VaultFilter::All,
                    ))
                    .child(nav_row(
                        "vault-nav-pinned",
                        self.filter == VaultFilter::Pinned && self.tag_filter.is_none(),
                        IconName::Pin,
                        ACCENT_AMBER,
                        "置顶收藏",
                        pinned_count,
                        VaultFilter::Pinned,
                    ))
                    .child(div().h(px(1.0)).my_1().bg(c(BORDER_SUBTLE)))
                    .child(nav_row(
                        "vault-nav-secret",
                        self.filter == VaultFilter::Kind(VaultEntryKind::Secret),
                        IconName::Lock,
                        ACCENT_AMBER,
                        "凭证密码",
                        count_kind(VaultEntryKind::Secret),
                        VaultFilter::Kind(VaultEntryKind::Secret),
                    ))
                    .child(nav_row(
                        "vault-nav-command",
                        self.filter == VaultFilter::Kind(VaultEntryKind::Command),
                        IconName::Terminal,
                        ACCENT_BLUE,
                        "常用命令",
                        count_kind(VaultEntryKind::Command),
                        VaultFilter::Kind(VaultEntryKind::Command),
                    ))
                    .child(nav_row(
                        "vault-nav-note",
                        self.filter == VaultFilter::Kind(VaultEntryKind::Note),
                        IconName::FileText,
                        ACCENT_GREEN,
                        "笔记片段",
                        count_kind(VaultEntryKind::Note),
                        VaultFilter::Kind(VaultEntryKind::Note),
                    ))
                    .child(nav_row(
                        "vault-nav-link",
                        self.filter == VaultFilter::Kind(VaultEntryKind::Link),
                        IconName::Link2,
                        0xA78BFA,
                        "常用链接",
                        count_kind(VaultEntryKind::Link),
                        VaultFilter::Kind(VaultEntryKind::Link),
                    ))
                    .when(!tags.is_empty(), |d| {
                        d.child(
                            div()
                                .mt_3()
                                .mb_1()
                                .px_2()
                                .text_size(fs(11.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(c(TEXT_MUTED))
                                .child("标签"),
                        )
                        .child(
                            div()
                                .px_1()
                                .flex()
                                .flex_wrap()
                                .gap_1()
                                .children(tags.into_iter().map(|(tag, cnt)| {
                                    let active = self
                                        .tag_filter
                                        .as_deref()
                                        .is_some_and(|t| t.eq_ignore_ascii_case(&tag));
                                    let click_tag = tag.clone();
                                    div()
                                        .id(SharedString::from(format!("vault-tag-{tag}")))
                                        .px_2()
                                        .py(px(2.0))
                                        .rounded_md()
                                        .cursor_pointer()
                                        .bg(if active {
                                            c(ACCENT_BLUE_BG)
                                        } else {
                                            c(BG_CARD)
                                        })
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
                                        .child(format!("#{tag} ({cnt})"))
                                })),
                        )
                    }),
            )
            .child(
                div()
                    .px_3()
                    .py_2()
                    .border_t_1()
                    .border_color(c(BORDER_SUBTLE))
                    .text_size(fs(10.5))
                    .text_color(c(TEXT_MUTED))
                    .child("全局秒搜：Ctrl+Shift+K · 密码经系统凭据库加密"),
            )
            .into_any_element()
    }

    fn render_entry_list(&self, items: &[VaultEntry], cx: &mut Context<Self>) -> AnyElement {
        div()
            .w(px(300.0))
            .flex_shrink_0()
            .h_full()
            .bg(c(BG_CHROME))
            .border_r_1()
            .border_color(c(BORDER_SUBTLE))
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(
                div()
                    .h(px(40.0))
                    .px_2p5()
                    .border_b_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .child(
                        Input::new(&self.search_input)
                            .small()
                            .cleanable(true)
                            .prefix(icon(IconName::Search, 12.5).text_color(c(TEXT_MUTED))),
                    ),
            )
            .child(
                div()
                    .id("vault-entry-list-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p_1p5()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .when(items.is_empty(), |d| {
                        d.child(
                            div()
                                .py_8()
                                .px_3()
                                .text_center()
                                .text_xs()
                                .text_color(c(TEXT_MUTED))
                                .child(if self.entries.is_empty() {
                                    "还没有条目，点击左上角「新建」保存常用密码、命令或笔记"
                                } else {
                                    "没有匹配的条目"
                                }),
                        )
                    })
                    .children(items.iter().map(|entry| {
                        let selected =
                            !self.editing && self.selected_id.as_deref() == Some(entry.id.as_str());
                        let (ic, ic_color) = kind_icon(entry.kind);
                        let id = entry.id.clone();
                        let subtitle = entry_subtitle(entry);

                        div()
                            .id(SharedString::from(format!("vault-row-{}", entry.id)))
                            .px_2p5()
                            .py_2()
                            .rounded_lg()
                            .cursor_pointer()
                            .bg(if selected {
                                c(BG_ACTIVE)
                            } else {
                                c(BG_CHROME)
                            })
                            .border_1()
                            .border_color(if selected {
                                c(BORDER_STRONG)
                            } else {
                                c(BG_CHROME)
                            })
                            .hover(|s| {
                                s.bg(if selected {
                                    c(BG_ACTIVE)
                                } else {
                                    c(BG_HOVER)
                                })
                            })
                            .flex()
                            .flex_col()
                            .gap_1()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.select_entry(id.clone(), cx);
                            }))
                            .child(
                                div()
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
                                            .child(icon(ic, 13.0).text_color(c(ic_color)))
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .truncate()
                                                    .text_size(fs(12.5))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(c(TEXT_PRIMARY))
                                                    .child(entry.title.clone()),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .when(entry.pinned, |b| {
                                                b.child(
                                                    icon(IconName::Pin, 11.0)
                                                        .text_color(c(ACCENT_AMBER)),
                                                )
                                            })
                                            .when_some(entry.env, |b, env| {
                                                let (bg, border, fg) = env_badge_colors(env);
                                                b.child(
                                                    div()
                                                        .px_1()
                                                        .py(px(1.0))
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
                                    ),
                            )
                            .when(!subtitle.is_empty(), |d| {
                                d.child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(fs(11.0))
                                        .text_color(c(TEXT_MUTED))
                                        .child(subtitle),
                                )
                            })
                    })),
            )
            .into_any_element()
    }

    fn render_detail(&self, entry: &VaultEntry, cx: &mut Context<Self>) -> AnyElement {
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

        let id_fill_tty = entry.id.clone();
        let id_copy_sec = entry.id.clone();
        let id_reveal = entry.id.clone();
        let entry_for_agent = entry.clone();
        let entry_for_cmd = entry.clone();
        let entry_for_cmd_copy = entry.clone();
        let entry_for_note_copy = entry.clone();
        let entry_for_link_open = entry.target.clone();
        let entry_for_link_copy = entry.clone();

        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(
                // Top detail header
                div()
                    .h(px(48.0))
                    .px_5()
                    .border_b_1()
                    .border_color(c(BORDER_SUBTLE))
                    .bg(c(BG_CHROME))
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
                            .child(icon(ic, 16.0).text_color(c(ic_color)))
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(fs(14.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(c(TEXT_PRIMARY))
                                    .child(entry.title.clone()),
                            )
                            .when_some(entry.env, |d, env| {
                                let (bg, border, fg) = env_badge_colors(env);
                                d.child(
                                    div()
                                        .flex_shrink_0()
                                        .px_1p5()
                                        .py(px(1.5))
                                        .rounded_sm()
                                        .bg(c(bg))
                                        .border_1()
                                        .border_color(c(border))
                                        .text_size(fs(10.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(c(fg))
                                        .child(env.badge_text()),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(
                                action_button("vault-detail-pin")
                                    .icon(IconName::Pin)
                                    .tooltip(if entry.pinned { "取消置顶" } else { "置顶收藏" })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.toggle_pin(&id_pin, cx);
                                    })),
                            )
                            .child(
                                action_button("vault-detail-edit")
                                    .icon(IconName::Pencil)
                                    .label("编辑")
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.start_edit_entry(&entry_edit, window, cx);
                                    })),
                            )
                            .when(!confirming_delete, |d| {
                                d.child(
                                    action_button("vault-detail-del")
                                        .icon(IconName::Trash)
                                        .tooltip("删除条目")
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.confirm_delete_id = Some(id_del.clone());
                                            cx.notify();
                                        })),
                                )
                            })
                            .when(confirming_delete, |d| {
                                d.child(
                                    Button::new("vault-detail-del-confirm")
                                        .xsmall()
                                        .danger()
                                        .label("确认删除")
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.delete_entry(&id_del_confirm, cx);
                                        })),
                                )
                                .child(
                                    action_button("vault-detail-del-cancel")
                                        .label("取消")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.confirm_delete_id = None;
                                            cx.notify();
                                        })),
                                )
                            }),
                    ),
            )
            .child(
                // Quick action strip tailored to entry kind
                div()
                    .px_5()
                    .py_2p5()
                    .border_b_1()
                    .border_color(c(BORDER_SUBTLE))
                    .bg(c(BG_PANEL))
                    .flex_shrink_0()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .when(entry.kind == VaultEntryKind::Secret, |d| {
                        d.when(entry.has_secret, |row| {
                            row.child(
                                Button::new("vault-act-fill-tty")
                                    .small()
                                    .primary()
                                    .icon(IconName::Terminal)
                                    .label("填入当前终端 ↵")
                                    .tooltip("直接写入当前活动终端 PTY 并回车（不经过剪贴板）")
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        cx.emit(VaultEvent::FillSecretToTerminal {
                                            entry_id: id_fill_tty.clone(),
                                            submit_enter: true,
                                        });
                                    })),
                            )
                            .child(
                                Button::new("vault-act-copy-secret")
                                    .small()
                                    .icon(IconName::Copy)
                                    .label("复制密码")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.copy_primary_secret(&id_copy_sec, cx);
                                    })),
                            )
                            .child(
                                Button::new("vault-act-reveal-secret")
                                    .small()
                                    .ghost()
                                    .icon(if is_revealed {
                                        IconName::EyeOff
                                    } else {
                                        IconName::Eye
                                    })
                                    .label(if is_revealed { "隐藏明文" } else { "查看明文" })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.toggle_reveal_secret(&id_reveal, cx);
                                    })),
                            )
                        })
                    })
                    .when(entry.kind == VaultEntryKind::Command, |d| {
                        d.child(
                            Button::new("vault-act-send-cmd")
                                .small()
                                .primary()
                                .icon(IconName::Terminal)
                                .label("发送到终端")
                                .tooltip("发送到当前活动终端（默认不自动回车；含 {{变量}} 会先弹窗填空）")
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    cx.emit(VaultEvent::SendCommandToTerminal {
                                        entry: entry_for_cmd.clone(),
                                        execute: false,
                                    });
                                })),
                        )
                        .child(
                            Button::new("vault-act-copy-cmd")
                                .small()
                                .icon(IconName::Copy)
                                .label("复制命令")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.copy_plain(
                                        &entry_for_cmd_copy.id,
                                        "命令",
                                        entry_for_cmd_copy.content.clone(),
                                        cx,
                                    );
                                })),
                        )
                    })
                    .when(entry.kind == VaultEntryKind::Note, |d| {
                        d.child(
                            Button::new("vault-act-copy-note")
                                .small()
                                .primary()
                                .icon(IconName::Copy)
                                .label("复制正文")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.copy_plain(
                                        &entry_for_note_copy.id,
                                        "笔记正文",
                                        entry_for_note_copy.content.clone(),
                                        cx,
                                    );
                                })),
                        )
                    })
                    .when(entry.kind == VaultEntryKind::Link, |d| {
                        d.child(
                            Button::new("vault-act-open-link")
                                .small()
                                .primary()
                                .icon(IconName::Link2)
                                .label("浏览器打开")
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    cx.emit(VaultEvent::OpenUrl(entry_for_link_open.clone()));
                                })),
                        )
                        .child(
                            Button::new("vault-act-copy-link")
                                .small()
                                .icon(IconName::Copy)
                                .label("复制链接")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.copy_plain(
                                        &entry_for_link_copy.id,
                                        "链接 URL",
                                        entry_for_link_copy.target.clone(),
                                        cx,
                                    );
                                })),
                        )
                    })
                    .child(
                        Button::new("vault-act-to-agent")
                            .small()
                            .icon(IconName::Sparkles)
                            .label(if entry.kind == VaultEntryKind::Secret {
                                "引用到 AI 对话"
                            } else {
                                "插入 AI 对话"
                            })
                            .tooltip(if entry.kind == VaultEntryKind::Secret {
                                "将凭证脱敏挂载到当前 AI 会话（聊天气泡仅显示标签，生产环境会二次确认）"
                            } else {
                                "插入当前 AI 会话输入框"
                            })
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.emit(VaultEvent::AttachEntryToAgent {
                                    entry: entry_for_agent.clone(),
                                });
                            })),
                    ),
            )
            .child(
                // Scrollable structured detail body
                div()
                    .id("vault-detail-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p_5()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .when(!entry.tags.is_empty(), |d| {
                        d.child(
                            div()
                                .flex()
                                .flex_wrap()
                                .gap_1p5()
                                .children(entry.tags.iter().map(|tag| {
                                    div()
                                        .px_2()
                                        .py(px(2.0))
                                        .rounded_md()
                                        .bg(c(BG_CARD))
                                        .border_1()
                                        .border_color(c(BORDER_SUBTLE))
                                        .text_size(fs(11.0))
                                        .text_color(c(TEXT_SECONDARY))
                                        .child(format!("#{tag}"))
                                })),
                        )
                    })
                    .when(entry.kind == VaultEntryKind::Secret, |d| {
                        d.child(self.render_secret_fields_card(entry, revealed, cx))
                    })
                    .when(entry.kind == VaultEntryKind::Command, |d| {
                        let vars = extract_command_variables(&entry.content);
                        d.child(
                            div()
                                .p_3p5()
                                .rounded_xl()
                                .bg(c(BG_PANEL))
                                .border_1()
                                .border_color(c(BORDER_SUBTLE))
                                .flex()
                                .flex_col()
                                .gap_2()
                                .child(
                                    div()
                                        .text_size(fs(11.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(c(TEXT_MUTED))
                                        .child("命令模板"),
                                )
                                .child(
                                    div()
                                        .p_3()
                                        .rounded_lg()
                                        .bg(c(BG_INPUT))
                                        .border_1()
                                        .border_color(c(BORDER_SUBTLE))
                                        .font_family("JetBrains Mono")
                                        .text_size(fs(12.5))
                                        .text_color(c(TEXT_PRIMARY))
                                        .child(entry.content.clone()),
                                )
                                .when(!vars.is_empty(), |c_box| {
                                    c_box.child(
                                        div()
                                            .flex()
                                            .flex_wrap()
                                            .items_center()
                                            .gap_1p5()
                                            .child(
                                                div()
                                                    .text_size(fs(11.0))
                                                    .text_color(c(TEXT_MUTED))
                                                    .child("参数占位符："),
                                            )
                                            .children(vars.into_iter().map(|v| {
                                                div()
                                                    .px_1p5()
                                                    .py(px(1.0))
                                                    .rounded_sm()
                                                    .bg(c(ACCENT_BLUE_BG))
                                                    .text_size(fs(11.0))
                                                    .text_color(c(0x97C4FF))
                                                    .child(format!("{{{{{v}}}}}"))
                                            })),
                                    )
                                }),
                        )
                    })
                    .when(entry.kind == VaultEntryKind::Note, |d| {
                        d.child(
                            div()
                                .p_4()
                                .rounded_xl()
                                .bg(c(BG_PANEL))
                                .border_1()
                                .border_color(c(BORDER_SUBTLE))
                                .child(
                                    TextView::markdown(
                                        SharedString::from(format!("vault-note-{}", entry.id)),
                                        entry.content.clone(),
                                    )
                                    .selectable(true),
                                ),
                        )
                    })
                    .when(entry.kind == VaultEntryKind::Link, |d| {
                        let url_copy_id = entry.id.clone();
                        let url_text = entry.target.clone();
                        d.child(
                            div()
                                .p_3p5()
                                .rounded_xl()
                                .bg(c(BG_PANEL))
                                .border_1()
                                .border_color(c(BORDER_SUBTLE))
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(fs(12.5))
                                        .text_color(c(ACCENT_BLUE))
                                        .child(entry.target.clone()),
                                )
                                .child(
                                    action_button("vault-link-inline-copy")
                                        .icon(IconName::Copy)
                                        .tooltip("复制 URL")
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.copy_plain(
                                                &url_copy_id,
                                                "链接",
                                                url_text.clone(),
                                                cx,
                                            );
                                        })),
                                ),
                        )
                    })
                    .when(!entry.notes.trim().is_empty(), |d| {
                        d.child(
                            div()
                                .p_3p5()
                                .rounded_xl()
                                .bg(c(BG_PANEL))
                                .border_1()
                                .border_color(c(BORDER_SUBTLE))
                                .flex()
                                .flex_col()
                                .gap_1p5()
                                .child(
                                    div()
                                        .text_size(fs(11.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(c(TEXT_MUTED))
                                        .child("备注"),
                                )
                                .child(
                                    div()
                                        .text_size(fs(12.5))
                                        .text_color(c(TEXT_SECONDARY))
                                        .child(entry.notes.clone()),
                                ),
                        )
                    })
                    .child(
                        div()
                            .pt_2()
                            .text_size(fs(11.0))
                            .text_color(c(TEXT_MUTED))
                            .child(format!(
                                "已使用 {} 次 · 更新于 {}",
                                entry.use_count,
                                entry.updated_at.get(..19).unwrap_or(&entry.updated_at).replace('T', " ")
                            )),
                    ),
            )
            .into_any_element()
    }

    fn render_secret_fields_card(
        &self,
        entry: &VaultEntry,
        revealed: Option<&aio_workbench::VaultSecretPayload>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut rows: Vec<AnyElement> = Vec::new();
        if !entry.target.trim().is_empty() {
            let id = entry.id.clone();
            let val = entry.target.clone();
            rows.push(self.kv_row("地址 / 主机", val.clone(), false, "vault-cp-target", move |this, cx| {
                this.copy_plain(&id, "地址", val.clone(), cx);
            }, cx));
        }
        if !entry.username.trim().is_empty() {
            let id = entry.id.clone();
            let val = entry.username.clone();
            rows.push(self.kv_row("账号 / 用户名", val.clone(), false, "vault-cp-user", move |this, cx| {
                this.copy_plain(&id, "账号", val.clone(), cx);
            }, cx));
        }
        if entry.has_secret {
            let id = entry.id.clone();
            let display = revealed
                .map(|r| r.primary.clone())
                .unwrap_or_else(|| "••••••••••••••••".to_owned());
            rows.push(self.kv_row("密码 / 密钥", display, true, "vault-cp-primary", move |this, cx| {
                this.copy_primary_secret(&id, cx);
            }, cx));
        }
        for (idx, label) in entry.extra_secret_labels.iter().enumerate() {
            let id = entry.id.clone();
            let lbl_copy = label.clone();
            let display = revealed
                .and_then(|r| r.extras.iter().find(|f| &f.label == label))
                .map(|f| f.value.clone())
                .unwrap_or_else(|| "••••••••••••".to_owned());
            rows.push(self.kv_row(
                label,
                display,
                true,
                SharedString::from(format!("vault-cp-extra-{idx}")),
                move |this, cx| {
                    this.copy_extra_secret(&id, &lbl_copy, cx);
                },
                cx,
            ));
        }
        if let Some(binding) = &entry.terminal_binding {
            rows.push(
                div()
                    .py_2()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(
                        div()
                            .w(px(110.0))
                            .flex_shrink_0()
                            .text_size(fs(12.0))
                            .text_color(c(TEXT_MUTED))
                            .child("终端自动填密"),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .child(icon(IconName::Terminal, 12.5).text_color(c(ACCENT_BLUE)))
                            .child(
                                div()
                                    .text_size(fs(12.0))
                                    .text_color(c(TEXT_PRIMARY))
                                    .child(binding.display_label()),
                            ),
                    )
                    .into_any_element(),
            );
        }

        div()
            .p_3p5()
            .rounded_xl()
            .bg(c(BG_PANEL))
            .border_1()
            .border_color(c(BORDER_SUBTLE))
            .flex()
            .flex_col()
            .gap_1()
            .when(rows.is_empty(), |d| {
                d.child(
                    div()
                        .py_2()
                        .text_xs()
                        .text_color(c(TEXT_MUTED))
                        .child("尚未填写账号或密码字段，点击右上角「编辑」补充"),
                )
            })
            .children(rows)
            .into_any_element()
    }

    fn kv_row(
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
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .child(
                div()
                    .w(px(110.0))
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
                action_button(btn_id)
                    .icon(IconName::Copy)
                    .tooltip("复制")
                    .on_click(cx.listener(move |this, _, _, cx| on_copy(this, cx))),
            )
            .into_any_element()
    }

    fn render_editor(&self, cx: &mut Context<Self>) -> AnyElement {
        let is_edit = self.editing_id.is_some();
        let kind = self.form_kind;

        let mut binding_choices: Vec<(String, Option<VaultTerminalBinding>)> = vec![
            ("不绑定".to_owned(), None),
            ("全部终端默认".to_owned(), Some(VaultTerminalBinding::All)),
            ("本地终端".to_owned(), Some(VaultTerminalBinding::Local)),
            (
                "WSL 终端".to_owned(),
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

        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(
                div()
                    .h(px(48.0))
                    .px_5()
                    .border_b_1()
                    .border_color(c(BORDER_SUBTLE))
                    .bg(c(BG_CHROME))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(fs(14.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(TEXT_PRIMARY))
                            .child(if is_edit { "编辑知识库条目" } else { "新建知识库条目" }),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                action_button("vault-edit-cancel")
                                    .label("取消")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.editing = false;
                                        this.form_error = None;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("vault-edit-save")
                                    .small()
                                    .primary()
                                    .icon(IconName::Save)
                                    .label("保存")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.save_form(window, cx);
                                    })),
                            ),
                    ),
            )
            .child(
                div()
                    .id("vault-editor-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p_5()
                    .flex()
                    .flex_col()
                    .gap_3p5()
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
                        // Kind selector
                        div()
                            .flex()
                            .flex_col()
                            .gap_1p5()
                            .child(field_label("条目类型"))
                            .child(div().flex().flex_wrap().gap_1p5().children(
                                VaultEntryKind::ALL.into_iter().map(|k| {
                                    let active = kind == k;
                                    let (ic, ic_c) = kind_icon(k);
                                    div()
                                        .id(SharedString::from(format!("vault-kind-{k:?}")))
                                        .px_2p5()
                                        .py_1()
                                        .rounded_md()
                                        .cursor_pointer()
                                        .bg(if active {
                                            c(ACCENT_BLUE_BG)
                                        } else {
                                            c(BG_CARD)
                                        })
                                        .border_1()
                                        .border_color(if active {
                                            c(ACCENT_BLUE)
                                        } else {
                                            c(BORDER_SUBTLE)
                                        })
                                        .flex()
                                        .items_center()
                                        .gap_1p5()
                                        .text_xs()
                                        .text_color(if active {
                                            c(TEXT_PRIMARY)
                                        } else {
                                            c(TEXT_SECONDARY)
                                        })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.form_kind = k;
                                            cx.notify();
                                        }))
                                        .child(icon(ic, 12.5).text_color(c(ic_c)))
                                        .child(k.label_zh())
                                }),
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1p5()
                            .child(field_label("标题 *"))
                            .child(Input::new(&self.title_input).small()),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1p5()
                            .child(field_label("环境标识（PROD 生产环境发给 AI 前会二次确认）"))
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .gap_1p5()
                                    .child(env_pill(
                                        "vault-env-none",
                                        "无",
                                        self.form_env.is_none(),
                                        None,
                                        cx,
                                    ))
                                    .children(VaultEnv::ALL.into_iter().map(|env| {
                                        env_pill(
                                            SharedString::from(format!("vault-env-{env:?}")),
                                            env.badge_text(),
                                            self.form_env == Some(env),
                                            Some(env),
                                            cx,
                                        )
                                    }))
                                    .child(
                                        div()
                                            .id("vault-form-pin-toggle")
                                            .ml_2()
                                            .px_2()
                                            .py(px(3.0))
                                            .rounded_md()
                                            .cursor_pointer()
                                            .bg(if self.form_pinned {
                                                c(ACCENT_AMBER_BG)
                                            } else {
                                                c(BG_CARD)
                                            })
                                            .border_1()
                                            .border_color(if self.form_pinned {
                                                c(ACCENT_AMBER)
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
                                            .child("置顶"),
                                    ),
                            ),
                    )
                    .when(matches!(kind, VaultEntryKind::Secret | VaultEntryKind::Link), |d| {
                        d.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_1p5()
                                .child(field_label(if kind == VaultEntryKind::Link {
                                    "URL 地址 *"
                                } else {
                                    "地址 / 主机 / 控制台 URL"
                                }))
                                .child(Input::new(&self.target_input).small()),
                        )
                    })
                    .when(kind == VaultEntryKind::Secret, |d| {
                        d.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_1p5()
                                .child(field_label("账号 / 用户名"))
                                .child(Input::new(&self.username_input).small()),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_1p5()
                                .child(field_label("密码 / Token / 密钥（系统凭据库加密，绝不明文落盘）"))
                                .child(Input::new(&self.secret_input).small().mask_toggle()),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_1p5()
                                .child(field_label("额外敏感字段（可选，每行 名称=值，例如 AK=xxx）"))
                                .child(Textarea::new(&self.extra_secrets_input)),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_1p5()
                                .child(field_label(
                                    "终端密码提示自动推荐绑定（sudo / Password: 时一键填入）",
                                ))
                                .child(div().flex().flex_wrap().gap_1p5().children(
                                    binding_choices.into_iter().enumerate().map(|(i, (lbl, val))| {
                                        let active = self.form_binding == val;
                                        div()
                                            .id(SharedString::from(format!("vault-bind-{i}")))
                                            .px_2()
                                            .py(px(3.0))
                                            .rounded_md()
                                            .cursor_pointer()
                                            .bg(if active {
                                                c(ACCENT_BLUE_BG)
                                            } else {
                                                c(BG_CARD)
                                            })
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
                                                this.form_binding = val.clone();
                                                cx.notify();
                                            }))
                                            .child(lbl)
                                    }),
                                )),
                        )
                    })
                    .when(matches!(kind, VaultEntryKind::Command | VaultEntryKind::Note), |d| {
                        d.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_1p5()
                                .child(field_label(if kind == VaultEntryKind::Command {
                                    "命令内容 *（支持 {{变量名}} 占位符）"
                                } else {
                                    "笔记正文（支持 Markdown）"
                                }))
                                .child(Textarea::new(&self.content_input)),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1p5()
                            .child(field_label("标签"))
                            .child(Input::new(&self.tags_input).small()),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1p5()
                            .child(field_label("备注"))
                            .child(Textarea::new(&self.notes_input)),
                    ),
            )
            .into_any_element()
    }

    fn render_empty_detail(&self, cx: &mut Context<Self>) -> AnyElement {
        div()
            .flex_1()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_3()
            .px_6()
            .child(icon(IconName::BookOpen, 28.0).text_color(c(TEXT_MUTED)))
            .child(
                div()
                    .text_size(fs(14.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(c(TEXT_PRIMARY))
                    .child("开发者知识库与凭据百宝箱"),
            )
            .child(
                div()
                    .max_w(px(420.0))
                    .text_center()
                    .text_size(fs(12.0))
                    .text_color(c(TEXT_MUTED))
                    .child("集中管理 sudo 密码、测试账密、常用命令、排障笔记与环境链接。按 Ctrl+Shift+K 在终端或 AI 对话中随时秒搜填入。"),
            )
            .child(
                div()
                    .pt_2()
                    .flex()
                    .items_center()
                    .gap_2()
                    .children(VaultEntryKind::ALL.into_iter().map(|kind| {
                        let (ic, _) = kind_icon(kind);
                        Button::new(SharedString::from(format!("vault-empty-new-{kind:?}")))
                            .small()
                            .icon(ic)
                            .label(format!("新建{}", kind.short_label_zh()))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.start_new_entry(kind, window, cx);
                            }))
                    })),
            )
            .into_any_element()
    }
}

fn field_label(text: &'static str) -> impl IntoElement {
    div()
        .text_size(fs(11.5))
        .font_weight(FontWeight::MEDIUM)
        .text_color(c(TEXT_SECONDARY))
        .child(text)
}

fn env_pill(
    id: impl Into<gpui::ElementId>,
    label: &'static str,
    active: bool,
    env: Option<VaultEnv>,
    cx: &mut Context<VaultView>,
) -> AnyElement {
    let (bg, border, fg) = match (active, env) {
        (true, Some(e)) => env_badge_colors(e),
        (true, None) => (ACCENT_BLUE_BG, ACCENT_BLUE, 0x97C4FF),
        (false, _) => (BG_CARD, BORDER_SUBTLE, TEXT_SECONDARY),
    };
    div()
        .id(id)
        .px_2()
        .py(px(3.0))
        .rounded_md()
        .cursor_pointer()
        .bg(c(bg))
        .border_1()
        .border_color(c(border))
        .text_size(fs(11.0))
        .font_weight(if active {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::NORMAL
        })
        .text_color(c(fg))
        .on_click(cx.listener(move |this, _, _, cx| {
            this.form_env = env;
            cx.notify();
        }))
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
            if parts.is_empty() && entry.has_secret {
                "已保存加密密码".to_owned()
            } else {
                parts.join(" @ ")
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
