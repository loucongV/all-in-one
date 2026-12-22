//! Native 3-column resizable AI Knowledge Base (LLM Wiki) UI inside All-in-One:
//! - Left column (resizable): Wiki/Secrets mode switch, FTS5 live search, `raw/` Inbox, `wiki/` pages, `index.md/log.md/SCHEMA.md`, local folder switcher
//! - Center stage: Markdown Reading view (clickable `[[wikilinks]]`, backlinks, `secret://` badges), integrated Markdown Toolbar Editor, Quick Raw Capture, and AI Diff Proposal Review
//! - Right column (resizable): AI Knowledge Base Manager (Ingest / Query / Lint / custom chat + Save Answer to Wiki)

use aio_agent::AgentKind;
use aio_workbench::{
    DiffLineKind, WikiAiTaskKind, WikiChangeKind, WikiChangeProposal, WikiDocument,
    WikiDocumentSummary, WikiSection,
};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    Anchor, AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, Window, div, px,
};
use gpui_component::{Disableable as _, Sizable as _};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::Input;
use gpui_component::popover::Popover;
use gpui_component::text::TextView;

use super::{VaultEvent, VaultView, WikiAiRole};
use crate::theme::{
    ACCENT_AMBER, ACCENT_AMBER_BG, ACCENT_BLUE, ACCENT_BLUE_BG, ACCENT_GREEN, ACCENT_GREEN_BG,
    ACCENT_RED, ACCENT_RED_BG, BG_ACTIVE, BG_CANVAS, BG_CARD, BG_CHROME, BG_HOVER, BG_PANEL,
    BORDER_STRONG, BORDER_SUBTLE, IconName, SUBBAR_HEIGHT, TEXT_MUTED, TEXT_PRIMARY,
    TEXT_SECONDARY, action_button, agent_icon, c, compact_button, compact_danger_button,
    compact_primary_button, field_input, fs, icon, icon_button, primary_button, search_input,
    secondary_button, tip,
};
use crate::views::markdown_editor::{MarkdownEditorMode, render_markdown_toolbar_editor};
use crate::views::modals::modal_shadow;
use crate::views::workspace_sidebar::{InspectorLayout, SidebarLayout};

impl VaultView {
    pub(super) fn render_wiki_workspace(
        &mut self,
        sidebar: Option<SidebarLayout>,
        inspector: InspectorLayout,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let ai_open = self.wiki_ai_open;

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
            .child(self.render_wiki_center_stage(window, cx))
            .when(ai_open, |row| {
                row.child(self.render_wiki_ai_panel(inspector, cx))
            })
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
                // Quick capture & new page action bar — primary button fills flex_1 while icon
                // buttons stay fixed 28x28 so icons are never squished.
                div()
                    .px_3()
                    .pt_3()
                    .pb_2()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .child(
                        div().flex_1().min_w_0().child(
                            primary_button("wiki-quick-capture-btn")
                                .w_full()
                                .icon(IconName::Inbox)
                                .label("投喂素材")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.open_raw_capture(window, cx);
                                })),
                        ),
                    )
                    .child(
                        div().flex_shrink_0().child(
                            icon_button("wiki-new-page-btn")
                                .icon(IconName::FilePlus)
                                .tooltip("新建 Wiki 页面")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.new_page_open = !this.new_page_open;
                                    if this.new_page_open {
                                        this.new_page_name_input
                                            .update(cx, |s, cx| s.focus(window, cx));
                                    }
                                    cx.notify();
                                })),
                        ),
                    )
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
            .when(self.new_page_open, |col| {
                col.child(
                    div()
                        .mx_3()
                        .mb_2()
                        .p_2()
                        .rounded_lg()
                        .bg(c(BG_PANEL))
                        .border_1()
                        .border_color(c(BORDER_STRONG))
                        .flex()
                        .flex_col()
                        .gap_1p5()
                        .child(
                            div()
                                .text_size(fs(11.0))
                                .text_color(c(TEXT_SECONDARY))
                                .child("新建 Wiki 页面（回车创建）"),
                        )
                        .child(field_input(&self.new_page_name_input).h(px(28.0))),
                )
            })
            .child(
                // Full-text FTS5 search input
                div()
                    .px_3()
                    .pb_2p5()
                    .child(search_input(&self.wiki_search_input)),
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
                                && !self.reviewing_proposals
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
                        list.child(self.render_wiki_section_group(
                            "收件箱",
                            IconName::Inbox,
                            ACCENT_AMBER,
                            &raw_docs,
                            "暂无原始素材",
                            cx,
                        ))
                        .child(self.render_wiki_section_group(
                            "知识 Wiki",
                            IconName::FileText,
                            ACCENT_BLUE,
                            &wiki_docs,
                            "暂无专题页",
                            cx,
                        ))
                        .child(self.render_wiki_section_group(
                            "系统索引",
                            IconName::BookOpen,
                            TEXT_MUTED,
                            &meta_docs,
                            "",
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
        heading: &'static str,
        ic: IconName,
        ic_color: u32,
        docs: &[&WikiDocumentSummary],
        empty_hint: &'static str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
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
                            .text_size(fs(10.5))
                            .text_color(c(TEXT_MUTED))
                            .child(docs.len().to_string()),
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
                    && !self.reviewing_proposals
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
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let proposal_count = self.pending_proposals.len();

        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .bg(c(BG_CANVAS))
            .flex()
            .flex_col()
            .overflow_hidden()
            .when(proposal_count > 0 && !self.reviewing_proposals, |col| {
                col.child(
                    div()
                        .px_5()
                        .py_2()
                        .bg(c(ACCENT_BLUE_BG))
                        .border_b_1()
                        .border_color(c(0x264470))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_3()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(c(0x97C4FF))
                                .child(icon(IconName::Sparkles, 13.0).text_color(c(ACCENT_BLUE)))
                                .child(format!(
                                    "AI 提出了 {proposal_count} 处 Wiki 变更等待你审阅（原始文件尚未改动）"
                                )),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .child(
                                    compact_primary_button("wiki-banner-review")
                                        .label("审阅 Diff")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.reviewing_proposals = true;
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    compact_button("wiki-banner-accept-all")
                                        .label("全部采纳")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.accept_all_proposals(cx);
                                        })),
                                )
                                .child(
                                    action_button("wiki-banner-discard")
                                        .h(px(26.))
                                        .text_size(fs(12.0))
                                        .label("忽略")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.discard_all_proposals(cx);
                                        })),
                                ),
                        ),
                )
            })
            .child(if self.reviewing_proposals && !self.pending_proposals.is_empty() {
                self.render_wiki_diff_review(cx)
            } else if self.capture_open {
                self.render_wiki_capture_view(window, cx)
            } else if let Some(doc) = self.active_doc.clone() {
                self.render_wiki_document_view(&doc, window, cx)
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
                    .child("把零散笔记、报错日志或文档丢进「收件箱」，点击右侧 AI 知识库助手即可自动归档整理、建立双向链接并生成可审阅的 Diff。"),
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

    fn render_wiki_diff_review(&self, cx: &mut Context<Self>) -> AnyElement {
        let selected_id = self
            .selected_proposal_id
            .as_deref()
            .or_else(|| self.pending_proposals.first().map(|p| p.id.as_str()));
        let active: Option<&WikiChangeProposal> = selected_id
            .and_then(|id| self.pending_proposals.iter().find(|p| p.id == id))
            .or_else(|| self.pending_proposals.first());

        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(
                // Diff review top bar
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
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                icon_button("diff-back-btn")
                                    .icon(IconName::ArrowLeft)
                                    .tooltip("返回文档阅读")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.reviewing_proposals = false;
                                        cx.notify();
                                    })),
                            )
                            .child(icon(IconName::GitCompare, 14.0).text_color(c(ACCENT_BLUE)))
                            .child(
                                div()
                                    .text_size(fs(13.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(c(TEXT_PRIMARY))
                                    .child(format!(
                                        "AI 变更提案审阅（共 {} 个文件）",
                                        self.pending_proposals.len()
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                secondary_button("diff-discard-all")
                                    .label("全部拒绝")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.discard_all_proposals(cx);
                                    })),
                            )
                            .child(
                                primary_button("diff-accept-all")
                                    .icon(IconName::Check)
                                    .label("全部采纳落盘")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.accept_all_proposals(cx);
                                    })),
                            ),
                    ),
            )
            .child(
                // File pill tabs
                div()
                    .px_5()
                    .py_2()
                    .border_b_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .flex_wrap()
                    .gap_1p5()
                    .children(self.pending_proposals.iter().enumerate().map(|(i, p)| {
                        let pid = p.id.clone();
                        let is_sel = active.is_some_and(|a| a.id == p.id);
                        let (badge, col) = match p.kind {
                            WikiChangeKind::Create => ("+", ACCENT_GREEN),
                            WikiChangeKind::Modify => ("~", ACCENT_BLUE),
                            WikiChangeKind::Delete => ("-", ACCENT_RED),
                        };
                        div()
                            .id(("diff-file-tab", i))
                            .px_2p5()
                            .py_1()
                            .rounded_md()
                            .cursor_pointer()
                            .bg(if is_sel { c(BG_ACTIVE) } else { c(BG_PANEL) })
                            .border_1()
                            .border_color(if !p.secret_warnings.is_empty() {
                                c(ACCENT_RED)
                            } else if is_sel {
                                c(ACCENT_BLUE)
                            } else {
                                c(BORDER_SUBTLE)
                            })
                            .hover(|s| s.bg(c(BG_HOVER)))
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.selected_proposal_id = Some(pid.clone());
                                cx.notify();
                            }))
                            .child(
                                div()
                                    .text_size(fs(11.0))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(c(col))
                                    .child(badge),
                            )
                            .child(
                                div()
                                    .text_size(fs(11.5))
                                    .text_color(c(TEXT_PRIMARY))
                                    .child(p.rel_path.clone()),
                            )
                            .child(
                                div()
                                    .text_size(fs(10.5))
                                    .text_color(c(TEXT_MUTED))
                                    .child(format!("+{} -{}", p.added_lines, p.removed_lines)),
                            )
                    })),
            )
            .when_some(active.cloned(), |col, proposal| {
                let pid_accept = proposal.id.clone();
                let pid_reject = proposal.id.clone();
                let has_secrets = !proposal.secret_warnings.is_empty();
                col.child(
                    div()
                        .px_5()
                        .py_2()
                        .bg(c(BG_PANEL))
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
                                .child(
                                    div()
                                        .px_1p5()
                                        .py(px(1.0))
                                        .rounded_sm()
                                        .bg(c(ACCENT_BLUE_BG))
                                        .text_size(fs(10.5))
                                        .text_color(c(0x97C4FF))
                                        .child(proposal.kind.label_zh()),
                                )
                                .child(
                                    div()
                                        .font_family("JetBrains Mono")
                                        .text_size(fs(12.0))
                                        .text_color(c(TEXT_PRIMARY))
                                        .child(proposal.rel_path.clone()),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .child(
                                    compact_button("diff-reject-one")
                                        .label("拒绝此文件")
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.reject_proposal(&pid_reject, cx);
                                        })),
                                )
                                .child(
                                    compact_primary_button("diff-accept-one")
                                        .disabled(has_secrets)
                                        .label("采纳此文件")
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.accept_proposal(&pid_accept, cx);
                                        })),
                                ),
                        ),
                )
                .when(has_secrets, |d| {
                    d.child(
                        div()
                            .mx_5()
                            .mt_3()
                            .px_3()
                            .py_2()
                            .rounded_lg()
                            .bg(c(ACCENT_RED_BG))
                            .border_1()
                            .border_color(c(ACCENT_RED))
                            .text_xs()
                            .text_color(c(0xFF9DA5))
                            .child(format!(
                                "安全门禁已拦截：{}（请拒绝此提案并将密钥存入「加密凭据」）",
                                proposal.secret_warnings.join("；")
                            )),
                    )
                })
                .child(
                    div()
                        .id("wiki-diff-lines-scroll")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .p_4()
                        .font_family("JetBrains Mono")
                        .text_size(fs(12.0))
                        .flex()
                        .flex_col()
                        .children(proposal.diff_lines.iter().map(|line| {
                            let (bg, fg, prefix) = match line.kind {
                                DiffLineKind::Added => (ACCENT_GREEN_BG, 0x8CE99A, "+ "),
                                DiffLineKind::Removed => (ACCENT_RED_BG, 0xFF9DA5, "- "),
                                DiffLineKind::Context => (BG_CANVAS, TEXT_SECONDARY, "  "),
                            };
                            div()
                                .w_full()
                                .px_2()
                                .py(px(1.5))
                                .bg(c(bg))
                                .text_color(c(fg))
                                .child(format!("{prefix}{}", line.text))
                        })),
                )
            })
            .into_any_element()
    }

    fn render_wiki_document_view(
        &self,
        doc: &WikiDocument,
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
                                        .disabled(self.wiki_ai_running)
                                        .icon(IconName::Sparkles)
                                        .label("AI 整理此素材")
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.run_wiki_ai_task(
                                                WikiAiTaskKind::Ingest,
                                                String::new(),
                                                vec![target_path.clone()],
                                                window,
                                                cx,
                                            );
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
                                    .label(if self.wiki_ai_open {
                                        "收起 AI"
                                    } else {
                                        "AI 助手"
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.wiki_ai_open = !this.wiki_ai_open;
                                        cx.notify();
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

    fn render_wiki_ai_panel(
        &self,
        inspector: InspectorLayout,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let running = self.wiki_ai_running;
        let raw_count = self
            .wiki_docs
            .iter()
            .filter(|d| d.section == WikiSection::Raw)
            .count();

        let has_draft = !self.wiki_ai_input.read(cx).value().trim().is_empty();
        let agent_settings = self.service.agent_settings();
        let active_agent = self.wiki_ai_agent;
        let active_model = self.wiki_ai_model.clone();
        let available_models = self.service.provider(active_agent).options().available_models;
        let active_model_label = active_model
            .as_deref()
            .and_then(|val| {
                available_models
                    .iter()
                    .find(|opt| opt.value == val)
                    .map(|opt| opt.name.clone())
                    .or_else(|| Some(val.to_owned()))
            })
            .unwrap_or_else(|| "默认模型".to_owned());

        let weak_agent = cx.entity().downgrade();
        let agent_choices: Vec<(AgentKind, bool)> = AgentKind::ALL
            .into_iter()
            .map(|k| {
                let enabled = agent_settings.agents.get(&k).is_some_and(|cfg| cfg.enabled);
                (k, enabled)
            })
            .collect();
        let agent_selector = Popover::new("wiki-ai-agent-popover")
            .anchor(Anchor::BottomLeft)
            .appearance(false)
            .trigger(
                Button::new("wiki-ai-agent-trigger")
                    .ghost()
                    .xsmall()
                    .compact()
                    .disabled(running)
                    .tooltip("切换知识库 AI Agent")
                    .child(
                        div()
                            .px_1p5()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .child(agent_icon(active_agent, 13.5))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(c(TEXT_PRIMARY))
                                    .child(active_agent.name()),
                            )
                            .child(icon(IconName::ChevronDown, 11.0).text_color(c(TEXT_MUTED))),
                    ),
            )
            .content(move |_, _, cx| {
                let pop = cx.entity();
                let weak = weak_agent.clone();
                div()
                    .w(px(210.0))
                    .p_1p5()
                    .rounded_xl()
                    .bg(c(BG_CARD))
                    .border_1()
                    .border_color(c(BORDER_STRONG))
                    .shadow(modal_shadow())
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .child(
                        div()
                            .px_2p5()
                            .py_1()
                            .text_size(fs(11.0))
                            .text_color(c(TEXT_MUTED))
                            .child("选择 Agent"),
                    )
                    .children(agent_choices.iter().map(move |&(kind, enabled)| {
                        let selected = kind == active_agent;
                        let pop_c = pop.clone();
                        let weak_c = weak.clone();
                        div()
                            .id(SharedString::from(format!("wiki-agent-opt-{}", kind.id())))
                            .px_2p5()
                            .py_1p5()
                            .rounded_lg()
                            .when(enabled, |d| {
                                d.cursor_pointer()
                                    .bg(if selected { c(BG_ACTIVE) } else { c(BG_CARD) })
                                    .hover(|s| s.bg(c(BG_HOVER)))
                                    .on_click(move |_, window, cx| {
                                        pop_c.update(cx, |st, cx| st.dismiss(window, cx));
                                        let _ = weak_c.update(cx, |this, cx| {
                                            this.select_wiki_ai_agent(kind, cx);
                                        });
                                    })
                            })
                            .when(!enabled, |d| d.opacity(0.45))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(agent_icon(kind, 15.0))
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(c(TEXT_PRIMARY))
                                            .child(if enabled {
                                                kind.name().to_owned()
                                            } else {
                                                format!("{} (未启用)", kind.name())
                                            }),
                                    ),
                            )
                            .when(selected, |d| {
                                d.child(icon(IconName::Check, 13.0).text_color(c(TEXT_PRIMARY)))
                            })
                    }))
            });

        let weak_model = cx.entity().downgrade();
        let model_selector = (!available_models.is_empty()).then(|| {
            let current_model = active_model.clone();
            let models = available_models.clone();
            Popover::new("wiki-ai-model-popover")
                .anchor(Anchor::BottomRight)
                .appearance(false)
                .trigger(
                    Button::new("wiki-ai-model-trigger")
                        .ghost()
                        .xsmall()
                        .compact()
                        .disabled(running)
                        .tooltip("切换模型")
                        .child(
                            div()
                                .max_w(px(148.0))
                                .px_1p5()
                                .flex()
                                .items_center()
                                .gap_1()
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_xs()
                                        .text_color(c(TEXT_SECONDARY))
                                        .child(active_model_label),
                                )
                                .child(icon(IconName::ChevronDown, 11.0).text_color(c(TEXT_MUTED))),
                        ),
                )
                .content(move |_, _, cx| {
                    let pop = cx.entity();
                    let weak = weak_model.clone();
                    let cur = current_model.clone();
                    let pop_def = pop.clone();
                    let weak_def = weak.clone();
                    let is_default = cur.is_none();
                    div()
                        .id("wiki-model-popover-scroll")
                        .w(px(248.0))
                        .max_h(px(280.0))
                        .overflow_y_scroll()
                        .p_1p5()
                        .rounded_xl()
                        .bg(c(BG_CARD))
                        .border_1()
                        .border_color(c(BORDER_STRONG))
                        .shadow(modal_shadow())
                        .flex()
                        .flex_col()
                        .gap_0p5()
                        .child(
                            div()
                                .px_2p5()
                                .py_1()
                                .text_size(fs(11.0))
                                .text_color(c(TEXT_MUTED))
                                .child("选择模型"),
                        )
                        .child(
                            div()
                                .id("wiki-model-opt-default")
                                .px_2p5()
                                .py_1p5()
                                .rounded_lg()
                                .cursor_pointer()
                                .bg(if is_default { c(BG_ACTIVE) } else { c(BG_CARD) })
                                .hover(|s| s.bg(c(BG_HOVER)))
                                .flex()
                                .items_center()
                                .justify_between()
                                .on_click(move |_, window, cx| {
                                    pop_def.update(cx, |st, cx| st.dismiss(window, cx));
                                    let _ = weak_def.update(cx, |this, cx| {
                                        this.select_wiki_ai_model(None, cx);
                                    });
                                })
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(c(TEXT_PRIMARY))
                                        .child("跟随默认"),
                                )
                                .when(is_default, |d| {
                                    d.child(icon(IconName::Check, 13.0).text_color(c(TEXT_PRIMARY)))
                                }),
                        )
                        .children(models.iter().map(move |opt| {
                            let selected = cur.as_deref() == Some(opt.value.as_str());
                            let val = opt.value.clone();
                            let name = opt.name.clone();
                            let pop_c = pop.clone();
                            let weak_c = weak.clone();
                            div()
                                .id(SharedString::from(format!("wiki-model-opt-{val}")))
                                .px_2p5()
                                .py_1p5()
                                .rounded_lg()
                                .cursor_pointer()
                                .bg(if selected { c(BG_ACTIVE) } else { c(BG_CARD) })
                                .hover(|s| s.bg(c(BG_HOVER)))
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .on_click(move |_, window, cx| {
                                    pop_c.update(cx, |st, cx| st.dismiss(window, cx));
                                    let _ = weak_c.update(cx, |this, cx| {
                                        this.select_wiki_ai_model(Some(val.clone()), cx);
                                    });
                                })
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_xs()
                                        .text_color(c(TEXT_PRIMARY))
                                        .child(name),
                                )
                                .when(selected, |d| {
                                    d.child(icon(IconName::Check, 13.0).text_color(c(TEXT_PRIMARY)))
                                })
                        }))
                })
        });

        inspector
            .panel()
            .bg(c(BG_PANEL))
            .overflow_hidden()
            .child(
                // Unified right panel subbar header (matches Inspector & Code split panels)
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
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(icon(IconName::Sparkles, 13.0).text_color(c(ACCENT_BLUE)))
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(c(TEXT_PRIMARY))
                                    .child("AI 知识库管理员"),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .when(!self.wiki_ai_messages.is_empty() && !running, |row| {
                                row.child(
                                    icon_button("wiki-ai-clear")
                                        .icon(IconName::Trash)
                                        .tooltip("清空对话记录")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.wiki_ai_messages.clear();
                                            cx.notify();
                                        })),
                                )
                            })
                            .child(
                                icon_button("wiki-ai-close")
                                    .icon(IconName::X)
                                    .tooltip("收起右侧面板")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.wiki_ai_open = false;
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
            .child(
                // Conversation / activity feed
                div()
                    .id("wiki-ai-feed-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p_3()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .when(self.wiki_ai_messages.is_empty(), |col| {
                        col.child(
                            div()
                                .p_3()
                                .rounded_lg()
                                .bg(c(BG_CARD))
                                .border_1()
                                .border_color(c(BORDER_SUBTLE))
                                .flex()
                                .flex_col()
                                .gap_1p5()
                                .child(
                                    div()
                                        .text_size(fs(12.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(c(TEXT_PRIMARY))
                                        .child("让 AI 替你读、替你管知识库"),
                                )
                                .child(
                                    div()
                                        .text_size(fs(11.5))
                                        .text_color(c(TEXT_MUTED))
                                        .child("• 整理收件箱 (Ingest)：读取 raw/ 原素材，自动编译更新 wiki/ 专题页、双向链接与 index.md\n• 知识库问答 (Query)：先查 index.md 精准定位，好结论可一键沉淀为 Wiki 页\n• 知识库体检 (Lint)：找出矛盾、过期、重复与孤儿页面\n• 所有写入先在隔离沙箱生成 Diff，经你确认后才落盘"),
                                ),
                        )
                    })
                    .children(self.wiki_ai_messages.iter().enumerate().map(|(i, msg)| {
                        let is_user = msg.role == WikiAiRole::User;
                        let can_save = !is_user && !running && !msg.text.trim().is_empty();
                        let save_text = msg.text.clone();
                        let normalized =
                            crate::views::markdown::normalize_cjk_markdown_emphasis(&msg.text);
                        div()
                            .w_full()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .p_2p5()
                                    .rounded_lg()
                                    .bg(c(if is_user { BG_CARD } else { BG_CHROME }))
                                    .border_1()
                                    .border_color(c(BORDER_SUBTLE))
                                    .flex()
                                    .flex_col()
                                    .gap_1p5()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .child(
                                                div()
                                                    .text_size(fs(10.5))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(c(if is_user {
                                                        TEXT_SECONDARY
                                                    } else {
                                                        ACCENT_BLUE
                                                    }))
                                                    .child(if is_user {
                                                        format!("你 · {}", msg.kind.label_zh())
                                                    } else {
                                                        "AI 管理员".to_owned()
                                                    }),
                                            )
                                            .when(can_save, |hdr| {
                                                hdr.child(
                                                    action_button(("wiki-save-ans", i))
                                                        .h(px(24.))
                                                        .px_2()
                                                        .text_size(fs(11.0))
                                                        .label("沉淀为 Wiki 页")
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                this.save_ai_answer_as_proposal(
                                                                    &save_text, cx,
                                                                );
                                                            },
                                                        )),
                                                )
                                            }),
                                    )
                                    .when(!msg.tool_logs.is_empty(), |box_d| {
                                        box_d.child(
                                            div()
                                                .px_2()
                                                .py_1()
                                                .rounded_sm()
                                                .bg(c(BG_CANVAS))
                                                .text_size(fs(10.5))
                                                .text_color(c(TEXT_MUTED))
                                                .child(format!(
                                                    "执行步骤 ({})：{}",
                                                    msg.tool_logs.len(),
                                                    msg.tool_logs
                                                        .last()
                                                        .cloned()
                                                        .unwrap_or_default()
                                                )),
                                        )
                                    })
                                    .when(!msg.text.trim().is_empty(), |box_d| {
                                        box_d.child(
                                            div().text_xs().text_color(c(TEXT_PRIMARY)).child(
                                                TextView::markdown(
                                                    SharedString::from(format!(
                                                        "wiki-ai-msg-{}",
                                                        msg.id
                                                    )),
                                                    normalized,
                                                )
                                                .selectable(true),
                                            ),
                                        )
                                    }),
                            )
                    }))
                    .when_some(self.wiki_ai_status.clone(), |col, status| {
                        col.child(
                            div()
                                .px_3()
                                .py_1p5()
                                .rounded_full()
                                .bg(c(ACCENT_BLUE_BG))
                                .border_1()
                                .border_color(c(0x264470))
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .w(px(6.0))
                                        .h(px(6.0))
                                        .rounded_full()
                                        .bg(c(ACCENT_BLUE)),
                                )
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(fs(11.0))
                                        .text_color(c(0x97C4FF))
                                        .child(status),
                                ),
                        )
                    }),
            )
            .child(
                // Unified Agent-style composer card + whisper-quiet quick command pills underneath
                div()
                    .px_3()
                    .pt_2p5()
                    .pb_3()
                    .border_t_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .rounded_xl()
                            .bg(c(BG_CANVAS))
                            .border_1()
                            .border_color(c(BORDER_STRONG))
                            .px_3()
                            .pt_2p5()
                            .pb_2()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(
                                Input::new(&self.wiki_ai_input)
                                    .appearance(false)
                                    .bordered(false)
                                    .h(px(32.0))
                                    .px_0()
                                    .text_size(fs(12.5)),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_1p5()
                                    .child(agent_selector)
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .when_some(model_selector, |row, picker| {
                                                row.child(picker)
                                            })
                                            .child(
                                                Button::new("wiki-ai-send-btn")
                                                    .small()
                                                    .primary()
                                                    .size(px(28.))
                                                    .rounded(px(14.))
                                                    .disabled(running || !has_draft)
                                                    .tooltip("发送 (Enter)")
                                                    .icon(IconName::ArrowUp)
                                                    .on_click(cx.listener(|this, _, window, cx| {
                                                        this.submit_wiki_ai_prompt(
                                                            WikiAiTaskKind::Custom,
                                                            window,
                                                            cx,
                                                        );
                                                    })),
                                            ),
                                    ),
                            ),
                    )
                    .child(
                        // Minimal ghost quick-action triggers underneath the composer
                        div()
                            .px_1()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_1()
                            .child(
                                action_button("wiki-ai-ingest-all")
                                    .h(px(24.))
                                    .px_2()
                                    .text_size(fs(11.5))
                                    .disabled(running)
                                    .icon(IconName::Sparkles)
                                    .label(if raw_count > 0 {
                                        format!("整理收件箱 ({raw_count})")
                                    } else {
                                        "整理收件箱".to_owned()
                                    })
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.run_wiki_ai_task(
                                            WikiAiTaskKind::Ingest,
                                            String::new(),
                                            Vec::new(),
                                            window,
                                            cx,
                                        );
                                    })),
                            )
                            .child(
                                action_button("wiki-ai-lint")
                                    .h(px(24.))
                                    .px_2()
                                    .text_size(fs(11.5))
                                    .disabled(running)
                                    .icon(IconName::ShieldCheck)
                                    .label("知识库体检")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.run_wiki_ai_task(
                                            WikiAiTaskKind::Lint,
                                            String::new(),
                                            Vec::new(),
                                            window,
                                            cx,
                                        );
                                    })),
                            ),
                    ),
            )
            .into_any_element()
    }
}
