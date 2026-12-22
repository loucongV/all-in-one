//! Native 3-column resizable AI Knowledge Base (LLM Wiki) UI inside All-in-One:
//! - Left column (resizable): FTS5 live search, `raw/` Inbox, `wiki/` pages, `index.md/log.md/SCHEMA.md`, local folder switcher
//! - Center stage: Markdown Reading view (clickable `[[wikilinks]]`, backlinks, `secret://` badges), integrated Markdown Toolbar Editor, Quick Raw Capture
//! - Right column (resizable): Reused main `AgentStage` split pane injected by `AioApp`

use aio_workbench::{WikiDocument, WikiDocumentSummary, WikiSection};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, px,
};
use gpui_component::input::Input;
use gpui_component::text::TextView;

use super::{VaultEvent, VaultView};
use crate::theme::{
    ACCENT_AMBER, ACCENT_AMBER_BG, ACCENT_BLUE, ACCENT_BLUE_BG, ACCENT_RED, ACCENT_RED_BG,
    BG_ACTIVE, BG_CANVAS, BG_CARD, BG_CHROME, BG_HOVER, BG_PANEL, BORDER_STRONG, BORDER_SUBTLE,
    IconName, SUBBAR_HEIGHT, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, action_button, c,
    compact_button, compact_danger_button, compact_primary_button, field_input, fs, icon,
    icon_button, primary_button, search_input, secondary_button, tip,
};
use crate::views::markdown_editor::{MarkdownEditorMode, render_markdown_toolbar_editor};
use crate::views::workspace_sidebar::SidebarLayout;

impl VaultView {
    pub(super) fn render_wiki_workspace(
        &mut self,
        sidebar: Option<SidebarLayout>,
        ai_split_pane: Option<AnyElement>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let ai_open = ai_split_pane.is_some();

        div()
            .id("wiki-workspace")
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .bg(c(BG_CANVAS))
            .flex()
            .overflow_hidden()
            .when_some(sidebar, |row, layout| {
                row.child(self.render_wiki_left_sidebar(layout, cx))
            })
            .child(self.render_wiki_center_stage(ai_open, window, cx))
            .when_some(ai_split_pane, |row, pane| row.child(pane))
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
                                .text_size(fs(11.0))
                                .text_color(c(TEXT_MUTED))
                                .child(format!("全文检索结果 ({})", self.wiki_search_hits.len())),
                        )
                        .when(self.wiki_search_hits.is_empty(), |d| {
                            d.child(
                                div()
                                    .px_2()
                                    .py_4()
                                    .text_xs()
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
                                                .text_size(fs(12.0))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(c(TEXT_PRIMARY))
                                                .child(hit.title.clone()),
                                        )
                                        .child(
                                            div()
                                                .flex_shrink_0()
                                                .text_size(fs(10.0))
                                                .text_color(c(TEXT_MUTED))
                                                .child(hit.section.label_zh()),
                                        ),
                                )
                                .when(!hit.snippet.is_empty(), |row| {
                                    row.child(
                                        div()
                                            .truncate()
                                            .text_size(fs(11.0))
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
                            .tooltip(tip("打开加密凭据保险箱弹窗 (Ctrl+Shift+K)"))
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
                                    .child(icon(IconName::Lock, 12.0).text_color(c(ACCENT_AMBER)))
                                    .child(
                                        div()
                                            .text_size(fs(11.5))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(c(TEXT_PRIMARY))
                                            .child(if secret_count > 0 {
                                                format!("加密凭据 ({secret_count})")
                                            } else {
                                                "加密凭据".to_owned()
                                            }),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(fs(10.0))
                                    .text_color(c(TEXT_MUTED))
                                    .child("Ctrl+Shift+K"),
                            ),
                    )
                    .when(self.wiki_root_editing, |f| {
                        f.child(
                            div()
                                .text_size(fs(10.5))
                                .text_color(c(TEXT_SECONDARY))
                                .child("自定义知识库目录（留空恢复默认，回车确认）"),
                        )
                        .child(field_input(&self.wiki_root_input).h(px(28.0)))
                    })
                    .child(
                        div()
                            .id("wiki-root-switcher")
                            .cursor_pointer()
                            .rounded_sm()
                            .px_1()
                            .py_0p5()
                            .hover(|s| s.bg(c(BG_HOVER)))
                            .tooltip(tip("点击切换本地知识库文件夹路径"))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_1p5()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.wiki_root_editing = !this.wiki_root_editing;
                                if this.wiki_root_editing {
                                    let cur = this.wiki_root.to_string_lossy().into_owned();
                                    this.wiki_root_input.update(cx, |s, cx| {
                                        s.set_value(cur, window, cx);
                                        s.focus(window, cx);
                                    });
                                }
                                cx.notify();
                            }))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .child(icon(IconName::Folder, 11.5).text_color(c(TEXT_MUTED)))
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(fs(10.5))
                                            .text_color(c(TEXT_MUTED))
                                            .child(root_display),
                                    ),
                            )
                            .child(icon(IconName::SlidersHorizontal, 11.0).text_color(c(TEXT_MUTED))),
                    ),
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
                                    .text_size(fs(11.5))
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
                                    .text_size(fs(10.5))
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
                        .text_size(fs(11.0))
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
                                    .child(display_title),
                            ),
                    )
                    .when_some(trailing_badge, |row, tag| {
                        row.child(
                            div()
                                .flex_shrink_0()
                                .font_family("JetBrains Mono")
                                .text_size(fs(10.0))
                                .text_color(c(TEXT_MUTED))
                                .child(tag),
                        )
                    })
                    .when(backlinks > 0, |row| {
                        row.child(
                            div()
                                .flex_shrink_0()
                                .text_size(fs(10.0))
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
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .bg(c(BG_CANVAS))
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(if self.capture_open {
                self.render_wiki_capture_view(window, cx)
            } else if let Some(doc) = self.active_doc.clone() {
                self.render_wiki_document_view(&doc, ai_open, window, cx)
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
                    .text_sm()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(c(TEXT_PRIMARY))
                    .child("AI 驱动的本地 Markdown 知识库"),
            )
            .child(
                div()
                    .max_w(px(420.0))
                    .text_center()
                    .text_xs()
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

    fn render_wiki_capture_view(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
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
                    .px_5()
                    .bg(c(BG_PANEL))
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
                            .child(icon(IconName::Inbox, 13.5).text_color(c(ACCENT_AMBER)))
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(c(TEXT_PRIMARY))
                                    .child("投喂原始素材到收件箱 (raw/)"),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                action_button("capture-cancel")
                                    .label("取消")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.capture_open = false;
                                        this.capture_error = None;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                secondary_button("capture-save-only")
                                    .label("仅存入收件箱")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.save_raw_capture(false, window, cx);
                                    })),
                            )
                            .child(
                                primary_button("capture-save-ingest")
                                    .icon(IconName::Sparkles)
                                    .label("保存并让 AI 整理")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.save_raw_capture(true, window, cx);
                                    })),
                            ),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .px_8()
                    .py_6()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .when_some(self.capture_error.clone(), |d, err| {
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
                            .pb_2p5()
                            .border_b_1()
                            .border_color(c(BORDER_SUBTLE))
                            .child(
                                Input::new(&self.capture_title_input)
                                    .appearance(false)
                                    .bordered(false)
                                    .h(px(38.0))
                                    .px_0()
                                    .text_size(fs(18.0))
                                    .font_weight(FontWeight::SEMIBOLD),
                            ),
                    )
                    .child(render_markdown_toolbar_editor(
                        "wiki-capture-editor",
                        &self.capture_body_input,
                        self.capture_editor_mode,
                        260.0,
                        set_capture_mode,
                        window,
                        cx,
                    )),
            )
            .into_any_element()
    }

    fn render_wiki_document_view(
        &self,
        doc: &WikiDocument,
        ai_open: bool,
        window: &mut Window,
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
                                    .text_size(fs(10.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(c(if is_raw { ACCENT_AMBER } else { 0x97C4FF }))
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
                                    .text_size(fs(11.5))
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
                                row.child(
                                    action_button("wiki-cancel-edit-btn")
                                        .h(px(26.))
                                        .text_size(fs(12.0))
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
                                action_button("wiki-toggle-ai-panel")
                                    .h(px(26.))
                                    .text_size(fs(12.0))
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
                div()
                    .flex_1()
                    .min_h_0()
                    .px_6()
                    .py_4()
                    .flex()
                    .flex_col()
                    .child(render_markdown_toolbar_editor(
                        "wiki-doc-editor",
                        &self.doc_editor_input,
                        self.doc_editor_mode,
                        320.0,
                        set_mode,
                        window,
                        cx,
                    ))
                    .into_any_element()
            } else {
                let normalized =
                    crate::views::markdown::normalize_cjk_markdown_emphasis(&doc.content);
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
                                            .text_size(fs(11.0))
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
                                            .border_color(c(0x5A4216))
                                            .hover(|s| s.border_color(c(ACCENT_AMBER)))
                                            .tooltip(tip("点击前往加密凭据区查看此凭据"))
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .text_size(fs(11.0))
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
                                            .text_size(fs(11.0))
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
                            .max_w(gpui::rems(58.0))
                            .child(
                                TextView::markdown(
                                    SharedString::from(format!("wiki-md-{rel_path}")),
                                    normalized,
                                )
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
                                                        .text_size(fs(11.5))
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
                                                            .border_color(c(0x264470))
                                                            .hover(|s| {
                                                                s.border_color(c(ACCENT_BLUE))
                                                            })
                                                            .text_size(fs(11.5))
                                                            .text_color(c(0x97C4FF))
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
                                                        .text_size(fs(11.5))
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
                                                            .text_size(fs(11.5))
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
