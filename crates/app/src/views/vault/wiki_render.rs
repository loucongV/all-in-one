//! Native 3-column resizable AI Knowledge Base (LLM Wiki) UI inside All-in-One:
//! - Left column (resizable): FTS5 live search, `raw/` Inbox, `wiki/` pages, `index.md/log.md/SCHEMA.md`, local folder switcher
//! - Center stage: Markdown Reading view (clickable `[[wikilinks]]`, backlinks, `secret://` badges), integrated Markdown Toolbar Editor, Quick Raw Capture
//! - Right column (resizable): Reused main `AgentStage` split pane injected by `AioApp`

use aio_workbench::{WikiDocument, WikiDocumentSummary, WikiSection};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    Anchor, AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, Window, div, px,
};
use gpui_component::Sizable as _;
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::Input;
use gpui_component::popover::Popover;
use gpui_component::text::TextView;

use super::{VaultEvent, VaultView};
use crate::theme::{
    ACCENT_AMBER, ACCENT_AMBER_BG, ACCENT_BLUE, ACCENT_BLUE_BG, ACCENT_RED, ACCENT_RED_BG,
    BG_ACTIVE, BG_CARD, BG_CHROME, BG_HOVER, BG_PANEL, BORDER_STRONG, BORDER_SUBTLE,
    IconName, SUBBAR_HEIGHT, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, c, compact_button,
    compact_danger_button, compact_ghost_button, compact_primary_button, icon, icon_button,
    primary_button, search_input, tip,
};
use crate::ui::{menu_divider, menu_item_row, menu_label, menu_panel};
use crate::views::markdown_editor::{
    MarkdownEditorMode, render_markdown_code_canvas, render_markdown_mode_switcher,
};
use crate::views::workspace_sidebar::SidebarLayout;

impl VaultView {
    pub(super) fn render_wiki_workspace(
        &mut self,
        sidebar: Option<SidebarLayout>,
        ai_split_pane: Option<AnyElement>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let ai_open = ai_split_pane.is_some();

        div()
            .id("wiki-workspace")
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .pb_2()
            .bg(c(BG_CHROME))
            .flex()
            .overflow_hidden()
            .on_key_down(cx.listener(|this, ev: &gpui::KeyDownEvent, _, cx| {
                let k = &ev.keystroke;
                if (k.modifiers.control || k.modifiers.platform)
                    && !k.modifiers.alt
                    && !k.modifiers.shift
                    && k.key.eq_ignore_ascii_case("s")
                {
                    if this.capture_open {
                        this.save_raw_capture(cx);
                        cx.stop_propagation();
                    } else if this.doc_editing {
                        this.save_active_doc(cx);
                        cx.stop_propagation();
                    }
                }
            }))
            .when_some(sidebar, |row, layout| {
                row.child(self.render_wiki_left_sidebar(layout, cx))
            })
            .child(
                crate::ui::island_surface()
                    .flex_row()
                    .child(self.render_wiki_center_stage(ai_open, cx))
                    .when_some(ai_split_pane, |row, pane| row.child(pane)),
            )
            .into_any_element()
    }

    fn render_wiki_left_sidebar(
        &self,
        layout: SidebarLayout,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let query = self.wiki_search_input.read(cx).value().trim().to_owned();
        let raw_docs: Vec<&WikiDocumentSummary> = self
            .wiki_docs
            .iter()
            .filter(|d| d.section == WikiSection::Raw)
            .collect();
        let wiki_docs: Vec<&WikiDocumentSummary> = self
            .wiki_docs
            .iter()
            .filter(|d| d.section == WikiSection::Wiki)
            .collect();
        let mut meta_docs: Vec<&WikiDocumentSummary> = self
            .wiki_docs
            .iter()
            .filter(|d| d.section == WikiSection::Meta)
            .collect();
        meta_docs.sort_by_key(|d| match d.rel_path.as_str() {
            "index.md" => 0,
            "log.md" => 1,
            "SCHEMA.md" => 2,
            _ => 3,
        });
        let secret_count = self.secret_count();
        let root_display = self.wiki_root.to_string_lossy().into_owned();
        let root_folder_name = self.wiki_root_folder_name();
        let root_path_buf = self.wiki_root.clone();
        let is_custom_root = self.wiki_root_is_custom();
        let weak_vault = cx.entity().downgrade();

        layout
            .panel()
            .overflow_hidden()
            .child(
                // Full-text FTS5 search input + subtle refresh icon
                div()
                    .px_3()
                    .pt_3()
                    .pb_2p5()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .child(div().flex_1().min_w_0().child(search_input(&self.wiki_search_input)))
                    .child(
                        div().flex_shrink_0().child(
                            icon_button("wiki-refresh-btn")
                                .icon(IconName::RefreshCw)
                                .tooltip("刷新目录与全文索引")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.reload_wiki(cx);
                                })),
                        ),
                    ),
            )
            .child(
                // Scrollable tree or FTS5 search hits
                div()
                    .id("wiki-sidebar-tree-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px_3()
                    .pb_3()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .when(!query.is_empty(), |list| {
                        list.child(
                            div()
                                .px_2()
                                .pt_1()
                                .text_size(crate::theme::text_caption())
                                .text_color(c(TEXT_MUTED))
                                .child(format!("全文检索结果 ({})", self.wiki_search_hits.len())),
                        )
                        .when(self.wiki_search_hits.is_empty(), |d| {
                            d.child(
                                div()
                                    .px_2()
                                    .py_4()
                                    .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                                    .text_color(c(TEXT_MUTED))
                                    .child("未找到匹配文档"),
                            )
                        })
                        .children(self.wiki_search_hits.iter().enumerate().map(|(i, hit)| {
                            let path = hit.rel_path.clone();
                            let active = self.selected_doc_path.as_deref() == Some(path.as_str())
                                && !self.capture_open;
                            div()
                                .id(("wiki-hit", i))
                                .px_2()
                                .py_1p5()
                                .rounded_md()
                                .cursor_pointer()
                                .bg(if active { c(BG_ACTIVE) } else { c(BG_CHROME) })
                                .hover(|s| s.bg(if active { c(BG_ACTIVE) } else { c(BG_HOVER) }))
                                .flex()
                                .flex_col()
                                .gap_0p5()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.open_wiki_doc(path.clone(), cx);
                                }))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap_1()
                                        .child(
                                            div()
                                                .min_w_0()
                                                .truncate()
                                                .text_size(crate::theme::text_caption())
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(c(TEXT_PRIMARY))
                                                .child(hit.title.clone()),
                                        )
                                        .child(
                                            div()
                                                .flex_shrink_0()
                                                .text_size(crate::theme::text_micro())
                                                .text_color(c(TEXT_MUTED))
                                                .child(hit.section.label_zh()),
                                        ),
                                )
                                .when(!hit.snippet.is_empty(), |row| {
                                    row.child(
                                        div()
                                            .truncate()
                                            .text_size(crate::theme::text_caption())
                                            .text_color(c(TEXT_MUTED))
                                            .child(hit.snippet.clone()),
                                    )
                                })
                        }))
                    })
                    .when(query.is_empty(), |list| {
                        list.child(self.render_wiki_section_group(WikiSection::Raw, &raw_docs, cx))
                            .child(self.render_wiki_section_group(
                                WikiSection::Wiki,
                                &wiki_docs,
                                cx,
                            ))
                            .child(self.render_wiki_section_group(
                                WikiSection::Meta,
                                &meta_docs,
                                cx,
                            ))
                    }),
            )
            .child(
                // Footer: local folder path + inline path switcher
                div()
                    .px_3()
                    .py_2()
                    .border_t_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .child(
                        // Compact Encrypted Secrets Vault modal trigger
                        div()
                            .id("wiki-open-secrets-modal")
                            .cursor_pointer()
                            .rounded_md()
                            .px_2()
                            .py_1p5()
                            .bg(c(BG_PANEL))
                            .border_1()
                            .border_color(c(BORDER_SUBTLE))
                            .hover(|s| s.bg(c(BG_HOVER)).border_color(c(BORDER_STRONG)))
                            .tooltip(tip("打开常用片段与凭据 (Ctrl+Shift+K)"))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .on_click(cx.listener(|_, _, _, cx| {
                                cx.emit(VaultEvent::OpenSecretsModal { ref_name: None });
                            }))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .child(icon(IconName::KeyRound, 12.0).text_color(c(ACCENT_AMBER)))
                                    .child(
                                        div()
                                            .text_size(crate::theme::text_caption())
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(c(TEXT_PRIMARY))
                                            .child(if secret_count > 0 {
                                                format!("常用片段与凭据 ({secret_count})")
                                            } else {
                                                "常用片段与凭据".to_owned()
                                            }),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(crate::theme::text_micro())
                                    .text_color(c(TEXT_MUTED))
                                    .child("Ctrl+Shift+K"),
                            ),
                    )
                    .child({
                        let full_path = root_display.clone();
                        let reveal_path = root_path_buf.clone();
                        let weak_pick = weak_vault.clone();
                        let weak_copy = weak_vault.clone();
                        let weak_reset = weak_vault.clone();
                        Popover::new("wiki-root-popover")
                            .anchor(Anchor::BottomLeft)
                            .appearance(false)
                            .trigger(
                                Button::new("wiki-root-switcher")
                                    .ghost()
                                    .xsmall()
                                    .compact()
                                    .w_full()
                                    .h(px(28.0))
                                    .px_2()
                                    .rounded_md()
                                    .tooltip(format!("知识库目录：{root_display}"))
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
                                                        icon(IconName::Folder, 12.0)
                                                            .text_color(c(TEXT_MUTED)),
                                                    )
                                                    .child(
                                                        div()
                                                            .min_w_0()
                                                            .truncate()
                                                            .text_size(crate::theme::text_caption())
                                                            .text_color(c(TEXT_SECONDARY))
                                                            .child(root_folder_name),
                                                    ),
                                            )
                                            .child(
                                                icon(IconName::ChevronsUpDown, 11.0)
                                                    .text_color(c(TEXT_MUTED)),
                                            ),
                                    ),
                            )
                            .content(move |_, _, cx| {
                                let pop = cx.entity();
                                let pop_pick = pop.clone();
                                let pop_reveal = pop.clone();
                                let pop_copy = pop.clone();
                                let pop_reset = pop.clone();
                                let weak_pick = weak_pick.clone();
                                let weak_copy = weak_copy.clone();
                                let weak_reset = weak_reset.clone();
                                let reveal_path = reveal_path.clone();
                                menu_panel()
                                    .w(px(264.0))
                                    .child(
                                        div()
                                            .px_3()
                                            .py_1p5()
                                            .flex()
                                            .flex_col()
                                            .gap_0p5()
                                            .child(
                                                div()
                                                    .text_size(crate::theme::text_caption())
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(c(TEXT_MUTED))
                                                    .child("本地知识库目录"),
                                            )
                                            .child(
                                                div()
                                                    .font_family("JetBrains Mono")
                                                    .text_size(crate::theme::text_micro())
                                                    .line_height(px(15.0))
                                                    .text_color(c(TEXT_SECONDARY))
                                                    .whitespace_normal()
                                                    .child(full_path.clone()),
                                            ),
                                    )
                                    .child(menu_divider())
                                    .child(
                                        menu_item_row("wiki-root-pick", false)
                                            .on_click(move |_, window, cx| {
                                                pop_pick.update(cx, |st, cx| {
                                                    st.dismiss(window, cx);
                                                });
                                                let _ = weak_pick.update(cx, |this, cx| {
                                                    this.pick_wiki_root(window, cx);
                                                });
                                            })
                                            .child(menu_label(
                                                IconName::FolderOpen,
                                                TEXT_PRIMARY,
                                                "切换目录…",
                                            )),
                                    )
                                    .child(
                                        menu_item_row("wiki-root-reveal", false)
                                            .on_click(move |_, window, cx| {
                                                pop_reveal.update(cx, |st, cx| {
                                                    st.dismiss(window, cx);
                                                });
                                                cx.reveal_path(&reveal_path);
                                            })
                                            .child(menu_label(
                                                IconName::Folder,
                                                TEXT_SECONDARY,
                                                "在文件管理器中打开",
                                            )),
                                    )
                                    .child(
                                        menu_item_row("wiki-root-copy", false)
                                            .on_click(move |_, window, cx| {
                                                pop_copy.update(cx, |st, cx| {
                                                    st.dismiss(window, cx);
                                                });
                                                let _ = weak_copy.update(cx, |this, cx| {
                                                    this.copy_wiki_root_path(cx);
                                                });
                                            })
                                            .child(menu_label(
                                                IconName::Copy,
                                                TEXT_SECONDARY,
                                                "复制目录路径",
                                            )),
                                    )
                                    .when(is_custom_root, |panel| {
                                        panel.child(menu_divider()).child(
                                            menu_item_row("wiki-root-reset", false)
                                                .on_click(move |_, window, cx| {
                                                    pop_reset.update(cx, |st, cx| {
                                                        st.dismiss(window, cx);
                                                    });
                                                    let _ = weak_reset.update(cx, |this, cx| {
                                                        this.apply_wiki_root(None, cx);
                                                    });
                                                })
                                                .child(menu_label(
                                                    IconName::Undo2,
                                                    TEXT_SECONDARY,
                                                    "恢复默认目录",
                                                )),
                                        )
                                    })
                            })
                    }),
            )
            .into_any_element()
    }

    fn render_wiki_section_group(
        &self,
        section: WikiSection,
        docs: &[&WikiDocumentSummary],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (heading, ic, ic_color, empty_hint, show_add_raw) = match section {
            WikiSection::Raw => ("收件箱", IconName::Inbox, ACCENT_AMBER, "暂无原始素材", true),
            WikiSection::Wiki => (
                "知识 Wiki",
                IconName::FileText,
                ACCENT_BLUE,
                "暂无专题页",
                false,
            ),
            WikiSection::Meta => ("系统索引", IconName::BookOpen, TEXT_MUTED, "", false),
        };
        div()
            .flex()
            .flex_col()
            .gap_0p5()
            .child(
                div()
                    .px_1()
                    .py_1()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .child(icon(ic, 12.0).text_color(c(ic_color)))
                            .child(
                                div()
                                    .text_size(crate::theme::text_caption())
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(c(TEXT_SECONDARY))
                                    .child(heading),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(
                                div()
                                    .text_size(crate::theme::text_micro())
                                    .text_color(c(TEXT_MUTED))
                                    .child(docs.len().to_string()),
                            )
                            .when(show_add_raw, |d| {
                                d.child(
                                    div()
                                        .id("wiki-quick-capture-btn")
                                        .w(px(20.0))
                                        .h(px(20.0))
                                        .rounded_sm()
                                        .cursor_pointer()
                                        .hover(|s| s.bg(c(BG_HOVER)))
                                        .tooltip(tip("投喂原始素材到收件箱"))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.open_raw_capture(window, cx);
                                        }))
                                        .child(
                                            icon(IconName::Plus, 12.0)
                                                .text_color(c(TEXT_SECONDARY)),
                                        ),
                                )
                            }),
                    ),
            )
            .when(docs.is_empty() && !empty_hint.is_empty(), |col| {
                col.child(
                    div()
                        .pl_5()
                        .py_1()
                        .text_size(crate::theme::text_caption())
                        .text_color(c(TEXT_MUTED))
                        .child(empty_hint),
                )
            })
            .children(docs.iter().enumerate().map(|(i, doc)| {
                let path = doc.rel_path.clone();
                let active = self.selected_doc_path.as_deref() == Some(path.as_str())
                    && !self.capture_open;
                let (display_title, trailing_badge) = match doc.rel_path.as_str() {
                    "index.md" => ("总目录".to_owned(), Some("index.md".to_owned())),
                    "log.md" => ("变更日志".to_owned(), Some("log.md".to_owned())),
                    "SCHEMA.md" => ("维护规范".to_owned(), Some("SCHEMA".to_owned())),
                    _ => {
                        let sub = doc
                            .folder
                            .strip_prefix("wiki/")
                            .or_else(|| doc.folder.strip_prefix("raw/"))
                            .filter(|s| !s.is_empty())
                            .map(ToOwned::to_owned);
                        (doc.title.clone(), sub)
                    }
                };
                let backlinks = doc.backlinks_count;

                div()
                    .id(SharedString::from(format!("wiki-doc-{heading}-{i}")))
                    .h(px(30.0))
                    .pl_4()
                    .pr_2()
                    .rounded_md()
                    .cursor_pointer()
                    .bg(if active { c(BG_ACTIVE) } else { c(BG_CHROME) })
                    .hover(|s| s.bg(if active { c(BG_ACTIVE) } else { c(BG_HOVER) }))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_1p5()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.open_wiki_doc(path.clone(), cx);
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(crate::theme::text_caption())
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
                                    .child(display_title),
                            ),
                    )
                    .when_some(trailing_badge, |row, tag| {
                        row.child(
                            div()
                                .flex_shrink_0()
                                .font_family("JetBrains Mono")
                                .text_size(crate::theme::text_micro())
                                .text_color(c(TEXT_MUTED))
                                .child(tag),
                        )
                    })
                    .when(backlinks > 0, |row| {
                        row.child(
                            div()
                                .flex_shrink_0()
                                .text_size(crate::theme::text_micro())
                                .text_color(c(TEXT_MUTED))
                                .child(format!("↗{backlinks}")),
                        )
                    })
            }))
            .into_any_element()
    }

    fn render_wiki_center_stage(
        &mut self,
        ai_open: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(if self.capture_open {
                self.render_wiki_capture_view(cx)
            } else if let Some(doc) = self.active_doc.clone() {
                self.render_wiki_document_view(&doc, ai_open, cx)
            } else {
                self.render_wiki_empty_stage(cx)
            })
            .into_any_element()
    }

    fn render_wiki_empty_stage(&self, cx: &mut Context<Self>) -> AnyElement {
        div()
            .flex_1()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_3()
            .p_8()
            .child(icon(IconName::BookOpen, 28.0).text_color(c(TEXT_MUTED)))
            .child(
                div()
                    .text_size(crate::theme::text_ui()).line_height(crate::theme::lh_ui())
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(c(TEXT_PRIMARY))
                    .child("AI 驱动的本地 Markdown 知识库"),
            )
            .child(
                div()
                    .max_w(px(420.0))
                    .text_center()
                    .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                    .text_color(c(TEXT_MUTED))
                    .child("把零散笔记、报错日志或文档丢进「收件箱」，在右侧 AI 知识库助手选中「整理收件箱」即可自动归档整理并建立双向链接。"),
            )
            .child(
                primary_button("wiki-empty-capture")
                    .icon(IconName::Inbox)
                    .label("投喂第一条素材")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_raw_capture(window, cx);
                    })),
            )
            .into_any_element()
    }

    fn render_wiki_capture_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let set_capture_mode =
            |this: &mut Self, next: MarkdownEditorMode, cx: &mut Context<Self>| {
                this.capture_editor_mode = next;
                cx.notify();
            };

        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(
                div()
                    .h(px(SUBBAR_HEIGHT))
                    .px_4()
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
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .child(
                                icon(IconName::Inbox, 13.0)
                                    .flex_shrink_0()
                                    .text_color(c(ACCENT_AMBER)),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .font_family("JetBrains Mono")
                                    .text_size(crate::theme::text_caption())
                                    .text_color(c(TEXT_MUTED))
                                    .child("raw/"),
                            )
                            .child(
                                div().flex_1().min_w_0().child(
                                    Input::new(&self.capture_title_input)
                                        .appearance(false)
                                        .bordered(false)
                                        .h(px(26.0))
                                        .px_0()
                                        .text_size(crate::theme::text_ui())
                                        .font_weight(FontWeight::MEDIUM),
                                ),
                            ),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .child(render_markdown_mode_switcher(
                                "wiki-capture-mode",
                                self.capture_editor_mode,
                                set_capture_mode,
                                cx,
                            ))
                            .child(
                                compact_ghost_button("capture-cancel")
                                    .label("取消")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.capture_open = false;
                                        this.capture_error = None;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                compact_primary_button("capture-save")
                                    .icon(IconName::Save)
                                    .label("保存")
                                    .tooltip("保存到收件箱 (Ctrl+S)")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.save_raw_capture(cx);
                                    })),
                            ),
                    ),
            )
            .when_some(self.capture_error.clone(), |d, err| {
                d.child(
                    div()
                        .px_4()
                        .py_2()
                        .bg(c(ACCENT_RED_BG))
                        .border_b_1()
                        .border_color(c(ACCENT_RED))
                        .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                        .text_color(c(crate::theme::ACCENT_RED_TEXT))
                        .child(err),
                )
            })
            .child(render_markdown_code_canvas(
                "wiki-capture-editor",
                &self.capture_body_input,
                self.capture_editor_mode,
                &self.markdown_cache,
                cx,
            ))
            .into_any_element()
    }

    fn render_wiki_document_view(
        &self,
        doc: &WikiDocument,
        ai_open: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let rel_path = doc.summary.rel_path.clone();
        let is_raw = doc.summary.section == WikiSection::Raw;
        let is_meta = doc.summary.section == WikiSection::Meta;
        let confirm_del = self.confirm_delete_doc.as_deref() == Some(rel_path.as_str());
        let set_mode = |this: &mut Self, next: MarkdownEditorMode, cx: &mut Context<Self>| {
            this.doc_editor_mode = next;
            cx.notify();
        };

        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(
                // Document header bar
                div()
                    .h(px(SUBBAR_HEIGHT))
                    .px_5()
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
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .px_1p5()
                                    .py(px(2.0))
                                    .rounded_sm()
                                    .bg(c(if is_raw {
                                        ACCENT_AMBER_BG
                                    } else {
                                        ACCENT_BLUE_BG
                                    }))
                                    .text_size(crate::theme::text_micro())
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(c(if is_raw {
                                        ACCENT_AMBER
                                    } else {
                                        crate::theme::ACCENT_BLUE_TEXT
                                    }))
                                    .child(if is_raw {
                                        "收件箱 · AI只读"
                                    } else {
                                        doc.summary.section.label_zh()
                                    }),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .font_family("JetBrains Mono")
                                    .text_size(crate::theme::text_caption())
                                    .text_color(c(TEXT_MUTED))
                                    .child(rel_path.clone()),
                            ),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .when(is_raw && !self.doc_editing, |row| {
                                let target_path = rel_path.clone();
                                row.child(
                                    compact_primary_button("wiki-ingest-current-raw")
                                        .icon(IconName::Sparkles)
                                        .label("AI 整理此素材")
                                        .on_click(cx.listener(move |_, _, _, cx| {
                                            cx.emit(VaultEvent::TriggerWikiIngest {
                                                raw_paths: vec![target_path.clone()],
                                            });
                                        })),
                                )
                            })
                            .when(!self.doc_editing, |row| {
                                row.child(
                                    compact_button("wiki-edit-doc-btn")
                                        .icon(IconName::PenLine)
                                        .label("编辑")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.begin_edit_active_doc(window, cx);
                                        })),
                                )
                            })
                            .when(self.doc_editing, |row| {
                                row.child(render_markdown_mode_switcher(
                                    "wiki-doc-mode",
                                    self.doc_editor_mode,
                                    set_mode,
                                    cx,
                                ))
                                .child(
                                    compact_ghost_button("wiki-cancel-edit-btn")
                                        .label("取消")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.doc_editing = false;
                                            this.doc_dirty = false;
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    compact_primary_button("wiki-save-doc-btn")
                                        .icon(IconName::Save)
                                        .label(if self.doc_dirty { "保存 *" } else { "保存" })
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.save_active_doc(cx);
                                        })),
                                )
                            })
                            .when(!is_meta && !self.doc_editing, |row| {
                                let del_path = rel_path.clone();
                                if confirm_del {
                                    row.child(
                                        compact_danger_button("wiki-confirm-del-btn")
                                            .label("确认删除")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.delete_selected_wiki_doc(&del_path, cx);
                                            })),
                                    )
                                } else {
                                    row.child(
                                        icon_button("wiki-del-doc-btn")
                                            .icon(IconName::Trash)
                                            .tooltip("删除此文档")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.confirm_delete_doc = Some(del_path.clone());
                                                cx.notify();
                                            })),
                                    )
                                }
                            })
                            .child(
                                compact_ghost_button("wiki-toggle-ai-panel")
                                    .icon(IconName::Sparkles)
                                    .label(if ai_open {
                                        "收起 AI"
                                    } else {
                                        "AI 助手"
                                    })
                                    .on_click(cx.listener(|_, _, _, cx| {
                                        cx.emit(VaultEvent::ToggleWikiAiPanel);
                                    })),
                            ),
                    ),
            )
            .child(if self.doc_editing {
                render_markdown_code_canvas(
                    "wiki-doc-editor",
                    &self.doc_editor_input,
                    self.doc_editor_mode,
                    &self.markdown_cache,
                    cx,
                )
            } else {
                let tv_state = self.markdown_cache.get_or_update(
                    &format!("wiki-md-{rel_path}"),
                    &doc.content,
                    cx,
                );
                div()
                    .id("wiki-doc-reader-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px_8()
                    .py_6()
                    .flex()
                    .flex_col()
                    .gap_5()
                    .when(
                        !doc.summary.tags.is_empty()
                            || !doc.sources.is_empty()
                            || !doc.secret_refs.is_empty(),
                        |col| {
                            col.child(
                                div()
                                    .pb_3()
                                    .border_b_1()
                                    .border_color(c(BORDER_SUBTLE))
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .gap_1p5()
                                    .children(doc.summary.tags.iter().map(|tag| {
                                        div()
                                            .px_2()
                                            .py(px(2.0))
                                            .rounded_md()
                                            .bg(c(BG_PANEL))
                                            .border_1()
                                            .border_color(c(BORDER_SUBTLE))
                                            .text_size(crate::theme::text_caption())
                                            .text_color(c(TEXT_SECONDARY))
                                            .child(format!("#{tag}"))
                                    }))
                                    .children(doc.secret_refs.iter().enumerate().map(|(i, sref)| {
                                        let target_ref = sref.clone();
                                        div()
                                            .id(("wiki-secret-ref", i))
                                            .px_2()
                                            .py(px(2.0))
                                            .rounded_md()
                                            .cursor_pointer()
                                            .bg(c(ACCENT_AMBER_BG))
                                            .border_1()
                                            .border_color(c(crate::theme::ACCENT_AMBER_BORDER))
                                            .hover(|s| s.border_color(c(ACCENT_AMBER)))
                                            .tooltip(tip("点击前往加密凭据区查看此凭据"))
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .text_size(crate::theme::text_caption())
                                            .text_color(c(ACCENT_AMBER))
                                            .on_click(cx.listener(move |_, _, _, cx| {
                                                cx.emit(VaultEvent::OpenSecretsModal {
                                                    ref_name: Some(target_ref.clone()),
                                                });
                                            }))
                                            .child(icon(IconName::Lock, 10.5))
                                            .child(format!("secret://{sref}"))
                                    }))
                                    .children(doc.sources.iter().enumerate().map(|(i, src)| {
                                        let target = src.clone();
                                        div()
                                            .id(("wiki-src-ref", i))
                                            .px_2()
                                            .py(px(2.0))
                                            .rounded_md()
                                            .cursor_pointer()
                                            .bg(c(BG_CARD))
                                            .border_1()
                                            .border_color(c(BORDER_SUBTLE))
                                            .hover(|s| s.border_color(c(ACCENT_BLUE)))
                                            .tooltip(tip("溯源到原始素材"))
                                            .text_size(crate::theme::text_caption())
                                            .text_color(c(TEXT_MUTED))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.open_wikilink(&target, cx);
                                            }))
                                            .child(format!("溯源: {src}"))
                                    })),
                            )
                        },
                    )
                    .child(
                        div()
                            .w_full()
                            .max_w(gpui::rems(crate::theme::PROSE_MAX_WIDTH_REMS))
                            .text_size(crate::theme::text_body())
                            .line_height(crate::theme::lh_body())
                            .text_color(c(TEXT_PRIMARY))
                            .child(
                                TextView::new(&tv_state)
                                    .style(crate::theme::markdown_prose_style())
                                    .selectable(true),
                            ),
                    )
                    .when(
                        !doc.resolved_outgoing.is_empty() || !doc.backlinks.is_empty(),
                        |col| {
                            col.child(
                                div()
                                    .mt_4()
                                    .pt_4()
                                    .border_t_1()
                                    .border_color(c(BORDER_SUBTLE))
                                    .flex()
                                    .flex_col()
                                    .gap_3()
                                    .when(!doc.resolved_outgoing.is_empty(), |box_d| {
                                        box_d.child(
                                            div()
                                                .flex()
                                                .flex_wrap()
                                                .items_center()
                                                .gap_1p5()
                                                .child(
                                                    div()
                                                        .text_size(crate::theme::text_caption())
                                                        .text_color(c(TEXT_MUTED))
                                                        .child("关联出链："),
                                                )
                                                .children(doc.resolved_outgoing.iter().enumerate().map(
                                                    |(i, link)| {
                                                        let target = link.rel_path.clone();
                                                        div()
                                                            .id(("wiki-outlink", i))
                                                            .px_2()
                                                            .py(px(2.0))
                                                            .rounded_md()
                                                            .cursor_pointer()
                                                            .bg(c(ACCENT_BLUE_BG))
                                                            .border_1()
                                                            .border_color(c(crate::theme::ACCENT_BLUE_BORDER))
                                                            .hover(|s| {
                                                                s.border_color(c(ACCENT_BLUE))
                                                            })
                                                            .text_size(crate::theme::text_caption())
                                                            .text_color(c(crate::theme::ACCENT_BLUE_TEXT))
                                                            .on_click(cx.listener(
                                                                move |this, _, _, cx| {
                                                                    this.open_wiki_doc(
                                                                        target.clone(),
                                                                        cx,
                                                                    );
                                                                },
                                                            ))
                                                            .child(format!("[[{}]]", link.title))
                                                    },
                                                )),
                                        )
                                    })
                                    .when(!doc.backlinks.is_empty(), |box_d| {
                                        box_d.child(
                                            div()
                                                .flex()
                                                .flex_wrap()
                                                .items_center()
                                                .gap_1p5()
                                                .child(
                                                    div()
                                                        .text_size(crate::theme::text_caption())
                                                        .text_color(c(TEXT_MUTED))
                                                        .child(format!(
                                                            "反向链接（被 {} 篇引用）：",
                                                            doc.backlinks.len()
                                                        )),
                                                )
                                                .children(doc.backlinks.iter().enumerate().map(
                                                    |(i, link)| {
                                                        let target = link.rel_path.clone();
                                                        div()
                                                            .id(("wiki-backlink", i))
                                                            .px_2()
                                                            .py(px(2.0))
                                                            .rounded_md()
                                                            .cursor_pointer()
                                                            .bg(c(BG_PANEL))
                                                            .border_1()
                                                            .border_color(c(BORDER_SUBTLE))
                                                            .hover(|s| {
                                                                s.bg(c(BG_HOVER))
                                                                    .border_color(c(ACCENT_BLUE))
                                                            })
                                                            .text_size(crate::theme::text_caption())
                                                            .text_color(c(TEXT_PRIMARY))
                                                            .on_click(cx.listener(
                                                                move |this, _, _, cx| {
                                                                    this.open_wiki_doc(
                                                                        target.clone(),
                                                                        cx,
                                                                    );
                                                                },
                                                            ))
                                                            .child(format!("↗ {}", link.title))
                                                    },
                                                )),
                                        )
                                    }),
                            )
                        },
                    )
                    .into_any_element()
            })
            .into_any_element()
    }

}
