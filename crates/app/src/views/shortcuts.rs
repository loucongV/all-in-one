//! Global Keyboard Shortcuts preview modal (`Ctrl + /`).
//!
//! Single Source of Truth for user-facing shortcut discovery across all AIO workbenches,
//! replacing scattered shortcut remarks inside individual feature pages.

use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, MouseButton, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, div, prelude::FluentBuilder as _, px,
};
use gpui_component::Sizable as _;
use gpui_component::button::{Button, ButtonVariants as _};

use crate::app_view::AioApp;
use crate::theme::{
    ACCENT_BLUE, BG_CANVAS, BG_CARD, BG_HOVER, BG_PANEL, BORDER_STRONG, BORDER_SUBTLE, IconName,
    ModalSize, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, c, icon,
};
use crate::views::modals::{form_input, modal_shadow};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShortcutCategory {
    All,
    Global,
    Agent,
    Code,
    Terminal,
    Sql,
}

impl ShortcutCategory {
    pub const ALL: [Self; 6] = [
        Self::All,
        Self::Global,
        Self::Agent,
        Self::Code,
        Self::Terminal,
        Self::Sql,
    ];

    pub const SECTIONS: [Self; 5] = [
        Self::Global,
        Self::Agent,
        Self::Code,
        Self::Terminal,
        Self::Sql,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "全部",
            Self::Global => "全局",
            Self::Agent => "智能体",
            Self::Code => "工作区",
            Self::Terminal => "终端",
            Self::Sql => "数据库",
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct ShortcutEntry {
    pub category: ShortcutCategory,
    pub title: &'static str,
    pub description: &'static str,
    pub keys: &'static [&'static str],
}

pub const SHORTCUT_CATALOG: &[ShortcutEntry] = &[
    // 全局
    ShortcutEntry {
        category: ShortcutCategory::Global,
        title: "全局快捷检索",
        description: "打开全局命令面板，快速搜索会话或切换功能",
        keys: &["Ctrl+K"],
    },
    ShortcutEntry {
        category: ShortcutCategory::Global,
        title: "展开 / 收起总控管家",
        description: "在任意工作域右侧停靠打开跨项目总控管家面板，并与微信对话双向同步",
        keys: &["Ctrl+Shift+B"],
    },
    ShortcutEntry {
        category: ShortcutCategory::Global,
        title: "展开 / 收起待办需求池",
        description: "在任意工作域右侧打开轻量需求池，支持对话 MCP 自动记录、手动管理与一键开始实现",
        keys: &["Ctrl+Shift+T"],
    },
    ShortcutEntry {
        category: ShortcutCategory::Global,
        title: "知识库快捷调用",
        description: "随时秒搜密码、常用命令、笔记与链接，直输终端或脱敏引用给 AI",
        keys: &["Ctrl+Shift+K"],
    },
    ShortcutEntry {
        category: ShortcutCategory::Global,
        title: "键盘快捷键",
        description: "打开或关闭全局键盘快捷键预览窗口",
        keys: &["Ctrl+/"],
    },
    ShortcutEntry {
        category: ShortcutCategory::Global,
        title: "展开 / 收起左侧边栏",
        description: "切换当前工作区侧栏显示（代码与数据库工作台使用 Alt+1）",
        keys: &["Ctrl+B", "Alt+1"],
    },
    ShortcutEntry {
        category: ShortcutCategory::Global,
        title: "界面字号放大 / 缩小 / 重置",
        description: "调节全局界面文字缩放（终端聚焦时仅调节终端字号）",
        keys: &["Ctrl+=", "Ctrl+-", "Ctrl+0"],
    },
    ShortcutEntry {
        category: ShortcutCategory::Global,
        title: "切换全屏模式",
        description: "进入或退出应用全屏窗口",
        keys: &["F11"],
    },
    ShortcutEntry {
        category: ShortcutCategory::Global,
        title: "关闭当前弹窗",
        description: "关闭任意居中弹窗、搜索浮层或对话框",
        keys: &["Esc"],
    },
    // 智能体
    ShortcutEntry {
        category: ShortcutCategory::Agent,
        title: "发送消息",
        description: "发送当前消息给智能体（执行中按默认设置加入队列或立即插话）",
        keys: &["Enter"],
    },
    ShortcutEntry {
        category: ShortcutCategory::Agent,
        title: "运行中插话 / 切换排队",
        description: "智能体执行期间执行与 Enter 相反的发送方式（默认立即插话；草稿为空时将队首消息立即插话）",
        keys: &["Alt+M"],
    },
    ShortcutEntry {
        category: ShortcutCategory::Agent,
        title: "输入框换行",
        description: "在提示词中插入换行而不触发发送",
        keys: &["Shift+Enter"],
    },
    ShortcutEntry {
        category: ShortcutCategory::Agent,
        title: "粘贴剪贴板图片",
        description: "直接将剪贴板截图作为图片附件添加到当前对话",
        keys: &["Ctrl+V"],
    },
    ShortcutEntry {
        category: ShortcutCategory::Agent,
        title: "斜杠命令 / 引用文件",
        description: "呼出斜杠命令或工作区文件补全，支持 ↑↓ 选择与 Tab/Enter 补全",
        keys: &["/", "@"],
    },
    ShortcutEntry {
        category: ShortcutCategory::Agent,
        title: "展开 / 收起底部终端",
        description: "在智能体会话中快速切换内置底部终端面板",
        keys: &["Ctrl+`"],
    },
    // 代码
    ShortcutEntry {
        category: ShortcutCategory::Code,
        title: "全局搜索（Search Everywhere）",
        description: "统一检索文件、类、符号、HTTP 接口与全文内容",
        keys: &["Shift×2"],
    },
    ShortcutEntry {
        category: ShortcutCategory::Code,
        title: "搜索文件",
        description: "按文件名快速定位并打开项目文件",
        keys: &["Ctrl+Shift+N"],
    },
    ShortcutEntry {
        category: ShortcutCategory::Code,
        title: "搜索类与符号",
        description: "按类名、接口名、方法名或函数名跳转",
        keys: &["Ctrl+N"],
    },
    ShortcutEntry {
        category: ShortcutCategory::Code,
        title: "搜索 HTTP 接口",
        description: "检索 Spring / FastAPI / Flask / Go 路由并直跳实现方法",
        keys: &["Ctrl+\\"],
    },
    ShortcutEntry {
        category: ShortcutCategory::Code,
        title: "工作空间全文检索",
        description: "在当前工作区内并行搜索文本内容",
        keys: &["Ctrl+Shift+F"],
    },
    ShortcutEntry {
        category: ShortcutCategory::Code,
        title: "文件内查找",
        description: "在当前打开的文件内查找文本，支持大小写敏感与全字匹配，按 Esc 关闭",
        keys: &["Ctrl+F"],
    },
    ShortcutEntry {
        category: ShortcutCategory::Code,
        title: "文件内查找与替换",
        description: "在当前文件内查找并逐个或全部替换（IDEA Ctrl+R / Ctrl+H，Tab 切换输入框，Ctrl+Alt+Enter 全部替换）",
        keys: &["Ctrl+R", "Ctrl+H"],
    },
    ShortcutEntry {
        category: ShortcutCategory::Code,
        title: "下一个 / 上一个匹配项",
        description: "在文件内查找结果之间前后跳转",
        keys: &["F3", "Shift+F3"],
    },
    ShortcutEntry {
        category: ShortcutCategory::Code,
        title: "跳转到定义 / 调用处",
        description: "在调用处跳转到定义；在方法或类声明处直接查找所有调用处与用法（IDEA 默认）",
        keys: &["Ctrl+B", "Ctrl+左键"],
    },
    ShortcutEntry {
        category: ShortcutCategory::Code,
        title: "查找用法 / 调用处",
        description: "跨工作空间检索光标处方法、类或字段的所有调用处（IDEA 默认）",
        keys: &["Alt+F7"],
    },
    ShortcutEntry {
        category: ShortcutCategory::Code,
        title: "跳转到实现",
        description: "查找并跳转到接口或抽象方法的具体实现",
        keys: &["Ctrl+Alt+B"],
    },
    ShortcutEntry {
        category: ShortcutCategory::Code,
        title: "后退 / 前进导航",
        description: "在跨文件代码跳转历史中返回上一位置或前进",
        keys: &["Ctrl+Alt+←", "Ctrl+Alt+→"],
    },
    ShortcutEntry {
        category: ShortcutCategory::Code,
        title: "最近打开的文件",
        description: "快速检索并切换近期浏览过的文件",
        keys: &["Ctrl+E"],
    },
    ShortcutEntry {
        category: ShortcutCategory::Code,
        title: "跳转到指定行",
        description: "输入行号或 行:列 精确定位到目标位置",
        keys: &["Ctrl+G"],
    },
    ShortcutEntry {
        category: ShortcutCategory::Code,
        title: "智能扩展 / 收缩选区",
        description: "沿语法树结构逐层扩大或缩小当前代码选中范围",
        keys: &["Alt+Shift+→", "Alt+Shift+←"],
    },
    ShortcutEntry {
        category: ShortcutCategory::Code,
        title: "智能退格 / 智能回车",
        description: "空缩进行一次退格直回上一行末尾；行首缩进按缩进位回退；括号内回车自动展开并对齐缩进",
        keys: &["Backspace", "Enter"],
    },
    ShortcutEntry {
        category: ShortcutCategory::Code,
        title: "复制当前行 / 选区",
        description: "向下复制当前整行或选中文本（IDEA 默认）",
        keys: &["Ctrl+D"],
    },
    ShortcutEntry {
        category: ShortcutCategory::Code,
        title: "删除整行",
        description: "删除当前行或选区覆盖的全部行（IDEA 默认）",
        keys: &["Ctrl+Y"],
    },
    ShortcutEntry {
        category: ShortcutCategory::Code,
        title: "切换行注释",
        description: "按当前语言语法注释或取消注释当前行 / 选中块（IDEA 默认）",
        keys: &["Ctrl+/"],
    },
    ShortcutEntry {
        category: ShortcutCategory::Code,
        title: "在下方 / 上方开启新行",
        description: "在行内任意位置直接开启带自动缩进的新行，不截断当前语句（IDEA 默认）",
        keys: &["Shift+Enter", "Ctrl+Alt+Enter"],
    },
    ShortcutEntry {
        category: ShortcutCategory::Code,
        title: "上下移动当前行 / 选区",
        description: "整行或整块上下移动代码（IDEA 默认）",
        keys: &["Alt+Shift+↑", "Alt+Shift+↓"],
    },
    ShortcutEntry {
        category: ShortcutCategory::Code,
        title: "保存当前文件",
        description: "将当前编辑器的修改写入磁盘",
        keys: &["Ctrl+S"],
    },
    ShortcutEntry {
        category: ShortcutCategory::Code,
        title: "关闭当前文件标签",
        description: "关闭当前聚焦的代码编辑器标签页（打开 Diff 时关闭对比视图）",
        keys: &["Ctrl+W", "Ctrl+F4"],
    },
    ShortcutEntry {
        category: ShortcutCategory::Code,
        title: "打开 Git 提交 / Stash 面板",
        description: "切换左侧 Commit 工具窗查看工作区变更与暂存列表（IDEA 默认）",
        keys: &["Alt+0"],
    },
    ShortcutEntry {
        category: ShortcutCategory::Code,
        title: "切换底部 Git 提交日志",
        description: "展开或收起底部 Git Log 历史与单次提交 Diff 面板（IDEA 默认）",
        keys: &["Alt+9"],
    },
    ShortcutEntry {
        category: ShortcutCategory::Code,
        title: "引用代码到 Agent 对话",
        description: "将当前选中代码（无选区时取光标所在行）附加为引用标签并打开右侧对话分屏",
        keys: &["Ctrl+L"],
    },
    ShortcutEntry {
        category: ShortcutCategory::Code,
        title: "切换右侧 AI Agent 对话分屏",
        description: "展开或收起工作区右侧的 AI Agent 并排对话分屏",
        keys: &["Alt+7"],
    },
    ShortcutEntry {
        category: ShortcutCategory::Code,
        title: "打开右侧 Maven / 构建工具窗",
        description: "查看多模块 Maven Lifecycle / Profiles、Node 脚本及构建配置",
        keys: &["Alt+8"],
    },
    ShortcutEntry {
        category: ShortcutCategory::Code,
        title: "跳转到接口 / 父类声明",
        description: "从实现类或 @Override 方法向上跳转到对应接口/父类声明（IDEA 默认）",
        keys: &["Ctrl+U"],
    },
    // 终端
    ShortcutEntry {
        category: ShortcutCategory::Terminal,
        title: "新建本地终端",
        description: "在终端工作区打开一个新的本地 Shell 标签",
        keys: &["Ctrl+Shift+T"],
    },
    ShortcutEntry {
        category: ShortcutCategory::Terminal,
        title: "左右分屏 / 上下分屏",
        description: "在当前终端标签内横向或纵向拆分新面板",
        keys: &["Ctrl+Shift+D", "Ctrl+Shift+E"],
    },
    ShortcutEntry {
        category: ShortcutCategory::Terminal,
        title: "切换分屏面板",
        description: "在当前标签的多个分屏终端之间移动焦点",
        keys: &["Alt+方向键"],
    },
    ShortcutEntry {
        category: ShortcutCategory::Terminal,
        title: "切换终端标签",
        description: "在已打开的终端标签页之间循环切换",
        keys: &["Ctrl+Tab"],
    },
    ShortcutEntry {
        category: ShortcutCategory::Terminal,
        title: "复制 / 粘贴",
        description: "复制终端选中文本或将剪贴板内容粘贴到终端",
        keys: &["Ctrl+Shift+C", "Ctrl+Shift+V"],
    },
    ShortcutEntry {
        category: ShortcutCategory::Terminal,
        title: "引用终端输出到 AI 对话",
        description: "将选中的终端输出（或最近输出）引用到 AI 对话分屏，不占用终端 Ctrl+L 清屏",
        keys: &["Ctrl+Shift+L"],
    },
    ShortcutEntry {
        category: ShortcutCategory::Terminal,
        title: "搜索终端输出",
        description: "在当前终端滚动缓冲区内检索关键字",
        keys: &["Ctrl+Shift+F"],
    },
    ShortcutEntry {
        category: ShortcutCategory::Terminal,
        title: "缩放终端字体",
        description: "按住 Ctrl 并滚动鼠标滚轮实时调整字号",
        keys: &["Ctrl+滚轮"],
    },
    ShortcutEntry {
        category: ShortcutCategory::Terminal,
        title: "关闭当前终端",
        description: "关闭当前聚焦的终端面板或标签页",
        keys: &["Ctrl+Shift+W"],
    },
    // 数据库
    ShortcutEntry {
        category: ShortcutCategory::Sql,
        title: "执行 SQL",
        description: "选中时执行选中语句，未选中时执行全部并按结果集分标签展示",
        keys: &["Ctrl+Enter"],
    },
    ShortcutEntry {
        category: ShortcutCategory::Sql,
        title: "新建 SQL 控制台",
        description: "为当前数据源打开新的 SQL 查询标签页",
        keys: &["Ctrl+N"],
    },
    ShortcutEntry {
        category: ShortcutCategory::Sql,
        title: "关闭当前标签",
        description: "关闭当前聚焦的 SQL 控制台或表数据标签",
        keys: &["Ctrl+F4"],
    },
];

pub fn filter_shortcuts(
    category: ShortcutCategory,
    query: &str,
) -> Vec<(ShortcutCategory, Vec<&'static ShortcutEntry>)> {
    let needle = query.trim().to_ascii_lowercase();
    let sections: &[ShortcutCategory] = if category == ShortcutCategory::All {
        &ShortcutCategory::SECTIONS
    } else {
        std::slice::from_ref(&category)
    };

    let mut grouped = Vec::new();
    for &sec in sections {
        let items: Vec<&'static ShortcutEntry> = SHORTCUT_CATALOG
            .iter()
            .filter(|entry| entry.category == sec)
            .filter(|entry| {
                if needle.is_empty() {
                    return true;
                }
                entry.title.to_ascii_lowercase().contains(&needle)
                    || entry.description.to_ascii_lowercase().contains(&needle)
                    || entry.category.label().to_ascii_lowercase().contains(&needle)
                    || entry
                        .keys
                        .iter()
                        .any(|k| k.to_ascii_lowercase().contains(&needle))
            })
            .collect();
        if !items.is_empty() {
            grouped.push((sec, items));
        }
    }
    grouped
}

impl AioApp {
    fn render_shortcuts_category_pills(
        &self,
        id_prefix: &'static str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let active_cat = self.shortcuts_category;
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_1p5()
            .children(ShortcutCategory::ALL.into_iter().map(|cat| {
                let active = cat == active_cat;
                div()
                    .id(SharedString::from(format!("{id_prefix}-{cat:?}")))
                    .px_3()
                    .py(px(4.0))
                    .rounded_full()
                    .cursor_pointer()
                    .bg(if active { c(ACCENT_BLUE) } else { c(BG_CARD) })
                    .border_1()
                    .border_color(if active {
                        c(ACCENT_BLUE)
                    } else {
                        c(BORDER_SUBTLE)
                    })
                    .when(!active, |d| d.hover(|s| s.bg(c(BG_HOVER))))
                    .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                    .font_weight(if active {
                        FontWeight::MEDIUM
                    } else {
                        FontWeight::NORMAL
                    })
                    .text_color(c(if active {
                        TEXT_PRIMARY
                    } else {
                        TEXT_SECONDARY
                    }))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.shortcuts_category = cat;
                        cx.notify();
                    }))
                    .child(cat.label())
            }))
            .into_any_element()
    }

    fn render_shortcuts_groups(&self, card_bg: u32, cx: &Context<Self>) -> AnyElement {
        let query = self.shortcuts_search_input.read(cx).value().to_string();
        let groups = filter_shortcuts(self.shortcuts_category, &query);
        div()
            .flex()
            .flex_col()
            .gap_4()
            .when(groups.is_empty(), |d| {
                d.child(
                    div()
                        .py_10()
                        .text_center()
                        .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                        .text_color(c(TEXT_MUTED))
                        .child("未找到匹配的快捷键"),
                )
            })
            .children(groups.into_iter().map(|(sec, items)| {
                let mut card_rows = div().flex().flex_col();
                for (idx, item) in items.into_iter().enumerate() {
                    card_rows = card_rows.child(
                        div()
                            .when(idx > 0, |d| {
                                d.border_t_1().border_color(c(BORDER_SUBTLE))
                            })
                            .px_4()
                            .py_2p5()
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
                                    .gap_0p5()
                                    .child(
                                        div()
                                            .text_size(crate::theme::text_ui())
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(c(TEXT_PRIMARY))
                                            .child(item.title),
                                    )
                                    .child(
                                        div()
                                            .text_size(crate::theme::text_caption())
                                            .text_color(c(TEXT_MUTED))
                                            .child(item.description),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .children(item.keys.iter().map(|key_label| {
                                        let display = if cfg!(target_os = "macos") {
                                            key_label
                                                .replace("Ctrl+", "⌘")
                                                .replace("Alt+", "⌥")
                                        } else {
                                            (*key_label).to_owned()
                                        };
                                        div()
                                            .px_2()
                                            .py(px(2.5))
                                            .rounded_md()
                                            .bg(c(BG_CARD))
                                            .border_1()
                                            .border_color(c(BORDER_SUBTLE))
                                            .text_size(crate::theme::text_caption())
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(c(TEXT_PRIMARY))
                                            .child(display)
                                    })),
                            ),
                    );
                }

                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .px_0p5()
                            .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(TEXT_SECONDARY))
                            .child(sec.label()),
                    )
                    .child(
                        div()
                            .w_full()
                            .rounded_xl()
                            .bg(c(card_bg))
                            .border_1()
                            .border_color(c(BORDER_SUBTLE))
                            .overflow_hidden()
                            .child(card_rows),
                    )
            }))
            .into_any_element()
    }

    pub fn render_shortcuts_settings_page(&self, cx: &mut Context<Self>) -> AnyElement {
        div()
            .w_full()
            .max_w(px(780.))
            .mx_auto()
            .px_6()
            .py_6()
            .flex()
            .flex_col()
            .gap_5()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_size(crate::theme::text_title()).line_height(crate::theme::lh_title())
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(TEXT_PRIMARY))
                            .child("快捷键"),
                    )
                    .child(
                        div()
                            .text_size(crate::theme::text_caption())
                            .text_color(c(TEXT_SECONDARY))
                            .child("集中查看所有工作台的键盘快捷键，任意页面也可按 Ctrl+/ 快速打开弹窗预览。"),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(form_input(&self.shortcuts_search_input, false))
                    .child(self.render_shortcuts_category_pills("settings-shortcuts-cat", cx)),
            )
            .child(self.render_shortcuts_groups(BG_PANEL, cx))
            .into_any_element()
    }

    pub fn render_shortcuts_modal(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .w(px(ModalSize::Lg.width_px()))
            .max_w_full()
            .max_h(px(620.0))
            .rounded_xl()
            .bg(c(BG_PANEL))
            .border_1()
            .border_color(c(BORDER_STRONG))
            .shadow(modal_shadow())
            .overflow_hidden()
            .flex()
            .flex_col()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            // Header
            .child(
                div()
                    .px_5()
                    .pt_4()
                    .pb_3()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(icon(IconName::Keyboard, 17.0).text_color(c(ACCENT_BLUE)))
                            .child(
                                div()
                                    .text_size(crate::theme::text_subtitle()).line_height(crate::theme::lh_subtitle())
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(c(TEXT_PRIMARY))
                                    .child("键盘快捷键"),
                            ),
                    )
                    .child(
                        Button::new("shortcuts-close-btn")
                            .xsmall()
                            .ghost()
                            .icon(IconName::X)
                            .accessibility_label("关闭快捷键预览")
                            .on_click(cx.listener(|this, _, _, cx| this.close_modal(cx))),
                    ),
            )
            // Search input
            .child(
                div()
                    .px_5()
                    .pb_3()
                    .child(form_input(&self.shortcuts_search_input, false)),
            )
            // Category filter pills
            .child(
                div()
                    .px_5()
                    .pb_3()
                    .border_b_1()
                    .border_color(c(BORDER_SUBTLE))
                    .child(self.render_shortcuts_category_pills("modal-shortcuts-cat", cx)),
            )
            // Scrollable grouped shortcut cards
            .child(
                div()
                    .id("shortcuts-list-scroll")
                    .flex_1()
                    .min_h(px(260.0))
                    .overflow_y_scroll()
                    .px_5()
                    .py_4()
                    .child(self.render_shortcuts_groups(BG_CANVAS, cx)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_shortcuts_by_category_title_and_key_combo() {
        let all = filter_shortcuts(ShortcutCategory::All, "");
        assert_eq!(all.len(), ShortcutCategory::SECTIONS.len());

        let code_only = filter_shortcuts(ShortcutCategory::Code, "");
        assert_eq!(code_only.len(), 1);
        assert_eq!(code_only[0].0, ShortcutCategory::Code);

        let by_key = filter_shortcuts(ShortcutCategory::All, "ctrl+\\");
        assert_eq!(by_key.len(), 1);
        assert_eq!(by_key[0].1[0].title, "搜索 HTTP 接口");

        let by_title = filter_shortcuts(ShortcutCategory::All, "分屏");
        let cats: Vec<ShortcutCategory> = by_title.iter().map(|(c, _)| *c).collect();
        assert!(cats.contains(&ShortcutCategory::Code));
        assert!(cats.contains(&ShortcutCategory::Terminal));
    }
}
