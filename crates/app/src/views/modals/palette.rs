use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use aio_agent::AgentKind;
use aio_platform::ssh::Host;
use aio_workbench::{BOT_PROJECT_ID, SessionStatus, WIKI_PROJECT_ID};
use gpui::{
    Context, FontWeight, InteractiveElement, IntoElement, MouseButton, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::Sizable as _;
use gpui_component::input::Input;

use super::{ListSelection, modal_shell};
use crate::app_view::{AioApp, DomainTab};
use crate::theme::{
    ACCENT_AMBER, ACCENT_BLUE, ACCENT_GREEN, ACCENT_RED, BG_ACTIVE, BG_CARD, BG_HOVER, BG_PANEL,
    BORDER_STRONG, BORDER_SUBTLE, IconName, RADIUS_LG, RADIUS_MD, TEXT_MUTED, TEXT_PRIMARY,
    TEXT_SECONDARY, agent_icon, c, icon, is_light_theme, text_caption, text_micro, text_ui, tip,
};
use crate::ui::{control_inset_shadow, kbd_hint, subtle_chip, tactile_shadow};

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum PaletteScope {
    #[default]
    All,
    Actions,
    Sessions,
    Hosts,
    Databases,
    Wiki,
}

impl PaletteScope {
    const ALL: [Self; 6] = [
        Self::All,
        Self::Actions,
        Self::Sessions,
        Self::Hosts,
        Self::Databases,
        Self::Wiki,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::All => "全部",
            Self::Actions => "操作",
            Self::Sessions => "会话",
            Self::Hosts => "主机",
            Self::Databases => "数据",
            Self::Wiki => "知识库",
        }
    }

    fn cycle(self, delta: isize) -> Self {
        let len = Self::ALL.len() as isize;
        let idx = Self::ALL.iter().position(|&s| s == self).unwrap_or(0) as isize;
        let next = (idx + delta).rem_euclid(len) as usize;
        Self::ALL[next]
    }
}

#[derive(Clone, PartialEq, Eq)]
struct PaletteCacheKey {
    raw_query: String,
    scope: PaletteScope,
    domain: DomainTab,
    bot_dock_open: bool,
    sidebar_open: bool,
    light_theme: bool,
}

#[derive(Default)]
pub struct PaletteState {
    scope: PaletteScope,
    selection: ListSelection,
    cache: RefCell<Option<(PaletteCacheKey, Rc<Vec<PaletteItem>>)>>,
}

impl PaletteState {
    pub fn reset(&mut self) {
        self.scope = PaletteScope::All;
        self.selection.reset();
        self.invalidate();
    }

    pub fn on_query_changed(&mut self) {
        self.selection.reset();
        self.invalidate();
    }

    pub fn invalidate(&self) {
        *self.cache.borrow_mut() = None;
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum PaletteGroup {
    Actions,
    Domains,
    Sessions,
    Projects,
    Hosts,
    Databases,
    Wiki,
}

impl PaletteGroup {
    fn title(self) -> &'static str {
        match self {
            Self::Actions => "快捷操作",
            Self::Domains => "切换工作台",
            Self::Sessions => "切换会话",
            Self::Projects => "切换项目",
            Self::Hosts => "连接主机",
            Self::Databases => "打开数据源",
            Self::Wiki => "知识库文档",
        }
    }
}

#[derive(Clone)]
enum PaletteIcon {
    Standard(IconName),
    Agent(AgentKind),
}

#[derive(Clone)]
enum PaletteAction {
    SwitchDomain(DomainTab),
    NewSession,
    AddProject,
    ToggleBotDock,
    OpenVaultPicker,
    ToggleTheme,
    ToggleSidebar,
    ToggleMachineLoad,
    OpenUsage,
    OpenMcp,
    OpenShortcuts,
    OpenSettings,
    SelectSession { session_id: String, project_id: String },
    SelectProject { project_id: String },
    ConnectHost(Host),
    OpenSqlSource { source_id: String, is_redis: bool },
    OpenWikiDoc { rel_path: String },
}

#[derive(Clone)]
struct PaletteItem {
    id: String,
    group: PaletteGroup,
    icon: PaletteIcon,
    title: String,
    subtitle: Option<String>,
    badge: Option<String>,
    shortcut: Option<&'static str>,
    status_dot: Option<u32>,
    action: PaletteAction,
    score: u32,
}

/// Parses optional power-user scope prefixes (`>`, `@`, `#`, `/`) from the search box.
fn parse_palette_query(raw: &str, active_scope: PaletteScope) -> (PaletteScope, String) {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix('>') {
        (PaletteScope::Actions, rest.trim().to_owned())
    } else if let Some(rest) = trimmed.strip_prefix('@') {
        (PaletteScope::Hosts, rest.trim().to_owned())
    } else if let Some(rest) = trimmed.strip_prefix('#') {
        (PaletteScope::Databases, rest.trim().to_owned())
    } else if let Some(rest) = trimmed.strip_prefix('/') {
        (PaletteScope::Wiki, rest.trim().to_owned())
    } else {
        (active_scope, trimmed.to_owned())
    }
}

/// Scores multi-term case-insensitive matches across title, subtitle, badge, and keywords.
/// Returns `None` if any search term fails to match.
fn score_palette_match(
    query: &str,
    title: &str,
    subtitle: Option<&str>,
    badge: Option<&str>,
    keywords: &str,
) -> Option<u32> {
    if query.is_empty() {
        return Some(1);
    }
    let q_lower = query.to_lowercase();
    let title_lower = title.to_lowercase();
    let sub_lower = subtitle.unwrap_or_default().to_lowercase();
    let badge_lower = badge.unwrap_or_default().to_lowercase();
    let kw_lower = keywords.to_lowercase();

    let mut total_score = 0u32;
    for term in q_lower.split_whitespace() {
        let term_score = if title_lower == term {
            100
        } else if title_lower.starts_with(term) {
            70
        } else if title_lower.contains(term) {
            45
        } else if badge_lower.contains(term) {
            30
        } else if sub_lower.contains(term) {
            25
        } else if kw_lower.contains(term) {
            15
        } else {
            return None;
        };
        total_score += term_score;
    }
    if title_lower.starts_with(&q_lower) {
        total_score += 30;
    }
    Some(total_score)
}

/// Strips any leading scope prefix (`>`, `@`, `#`, `/`) so clicking a scope chip or pressing
/// `Tab` switches scope cleanly instead of being silently overridden by the prefix.
fn strip_palette_prefix(raw: &str) -> Option<String> {
    let trimmed = raw.trim_start();
    trimmed
        .strip_prefix('>')
        .or_else(|| trimmed.strip_prefix('@'))
        .or_else(|| trimmed.strip_prefix('#'))
        .or_else(|| trimmed.strip_prefix('/'))
        .map(|rest| rest.trim_start().to_owned())
}

fn finalize_palette_group(items: &mut Vec<PaletteItem>, searching: bool, limit: usize) {
    if searching {
        items.sort_by_key(|a| std::cmp::Reverse(a.score));
    }
    items.truncate(limit);
}

fn collect_palette_projects(
    query: &str,
    projects: &[aio_workbench::ProjectRecord],
) -> Vec<PaletteItem> {
    let mut matched = Vec::new();
    for p in projects {
        if p.id == BOT_PROJECT_ID || p.id == WIKI_PROJECT_ID {
            continue;
        }
        let kw = format!("project workspace 项目 {}", p.root_path);
        if let Some(score) = score_palette_match(query, &p.name, Some(&p.root_path), None, &kw) {
            matched.push(PaletteItem {
                id: format!("proj-{}", p.id),
                group: PaletteGroup::Projects,
                icon: PaletteIcon::Standard(IconName::Folder),
                title: p.name.clone(),
                subtitle: Some(p.root_path.clone()),
                badge: Some("项目".to_owned()),
                shortcut: None,
                status_dot: None,
                action: PaletteAction::SelectProject {
                    project_id: p.id.clone(),
                },
                score,
            });
        }
    }
    matched.sort_by_key(|a| std::cmp::Reverse(a.score));
    matched.truncate(6);
    matched
}

/// Computes the child slot index of `selected_item_idx` inside the flat scroll container
/// that interleaves group headers and item rows.
fn flat_scroll_child_index(items: &[PaletteItem], selected_item_idx: usize) -> usize {
    let mut child_idx = 0usize;
    let mut prev_group: Option<PaletteGroup> = None;
    for (idx, item) in items.iter().enumerate() {
        if prev_group != Some(item.group) {
            child_idx += 1; // group header child
            prev_group = Some(item.group);
        }
        if idx == selected_item_idx {
            return child_idx;
        }
        child_idx += 1;
    }
    0
}

impl AioApp {
    fn cached_palette_items(&self, cx: &Context<Self>) -> Rc<Vec<PaletteItem>> {
        let key = PaletteCacheKey {
            raw_query: self.search_input.read(cx).value().to_string(),
            scope: self.palette.scope,
            domain: self.domain,
            bot_dock_open: self.bot_dock_open,
            sidebar_open: self.sidebars.is_open(self.domain),
            light_theme: is_light_theme(),
        };
        if let Some((cached_key, items)) = self.palette.cache.borrow().as_ref()
            && *cached_key == key
        {
            return Rc::clone(items);
        }
        let built = Rc::new(self.build_palette_items(&key.raw_query, cx));
        *self.palette.cache.borrow_mut() = Some((key, Rc::clone(&built)));
        built
    }

    pub(crate) fn move_palette_selection(&mut self, delta: isize, cx: &mut Context<Self>) {
        let items = self.cached_palette_items(cx);
        let len = items.len();
        if len == 0 {
            return;
        }
        let cur = self.palette.selection.clamped(len) as isize;
        let next = (cur + delta).rem_euclid(len as isize) as usize;
        self.palette.selection.set_without_scroll(next);
        let scroll_slot = flat_scroll_child_index(&items, next);
        self.palette.selection.scroll_handle().scroll_to_item(scroll_slot);
        cx.notify();
    }

    fn set_palette_scope(
        &mut self,
        scope: PaletteScope,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let raw = self.search_input.read(cx).value().to_string();
        if let Some(stripped) = strip_palette_prefix(&raw) {
            self.search_input.update(cx, |st, cx| {
                st.set_value(stripped, window, cx);
                st.focus(window, cx);
            });
        } else {
            self.search_input.update(cx, |st, cx| st.focus(window, cx));
        }
        self.palette.scope = scope;
        self.palette.selection.reset();
        self.palette.invalidate();
        cx.notify();
    }

    pub(crate) fn cycle_palette_scope(
        &mut self,
        delta: isize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let raw = self.search_input.read(cx).value().to_string();
        let (effective_scope, _) = parse_palette_query(&raw, self.palette.scope);
        let next_scope = effective_scope.cycle(delta);
        self.set_palette_scope(next_scope, window, cx);
    }

    pub(crate) fn confirm_palette_selection(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let items = self.cached_palette_items(cx);
        if items.is_empty() {
            return;
        }
        let idx = self.palette.selection.clamped(items.len());
        if let Some(item) = items.get(idx).cloned() {
            self.execute_palette_action(item.action, window, cx);
        }
    }

    fn execute_palette_action(
        &mut self,
        action: PaletteAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            PaletteAction::SwitchDomain(tab) => {
                self.close_modal(cx);
                self.select_domain(tab, window, cx);
            }
            PaletteAction::NewSession => {
                self.open_new_session_modal_for_current(window, cx);
            }
            PaletteAction::AddProject => {
                self.open_add_project_modal(window, cx);
            }
            PaletteAction::ToggleBotDock => {
                self.close_modal(cx);
                self.toggle_bot_dock(window, cx);
            }
            PaletteAction::OpenVaultPicker => {
                self.open_vault_picker(window, cx);
            }
            PaletteAction::ToggleTheme => {
                self.close_modal(cx);
                self.toggle_theme_mode(cx);
            }
            PaletteAction::ToggleSidebar => {
                self.close_modal(cx);
                if self.can_toggle_sidebar(cx) {
                    self.toggle_sidebar(cx);
                }
            }
            PaletteAction::ToggleMachineLoad => {
                self.close_modal(cx);
                self.toggle_machine_load_popover(cx);
            }
            PaletteAction::OpenUsage => {
                self.open_usage_modal(cx);
            }
            PaletteAction::OpenMcp => {
                self.open_mcp_modal(cx);
            }
            PaletteAction::OpenShortcuts => {
                self.open_shortcuts_modal(window, cx);
            }
            PaletteAction::OpenSettings => {
                self.open_settings(window, cx);
            }
            PaletteAction::SelectSession {
                session_id,
                project_id,
            } => {
                self.close_modal(cx);
                self.select_domain(DomainTab::Agent, window, cx);
                self.selected_project_id = Some(project_id.clone());
                self.expanded_projects.insert(project_id);
                self.select_session(session_id, cx);
            }
            PaletteAction::SelectProject { project_id } => {
                self.close_modal(cx);
                self.selected_project_id = Some(project_id.clone());
                self.expanded_projects.insert(project_id.clone());
                if self.domain == DomainTab::Code {
                    self.select_domain(DomainTab::Code, window, cx);
                } else {
                    self.select_domain(DomainTab::Agent, window, cx);
                    if let Some(latest) = self
                        .service
                        .list_sessions(Some(&project_id))
                        .into_iter()
                        .find(|s| !s.archived)
                    {
                        self.select_session(latest.id, cx);
                    }
                }
                cx.notify();
            }
            PaletteAction::ConnectHost(host) => {
                self.close_modal(cx);
                self.connect_host(
                    &crate::views::hosts::Connect {
                        host,
                        temporary: None,
                        latency: None,
                    },
                    window,
                    cx,
                );
            }
            PaletteAction::OpenSqlSource {
                source_id,
                is_redis,
            } => {
                self.close_modal(cx);
                self.select_domain(DomainTab::Sql, window, cx);
                self.sql.update(cx, |v, cx| {
                    if is_redis {
                        v.open_redis_tab(source_id, window, cx);
                    } else {
                        v.open_new_console(Some(source_id), None, String::new(), window, cx);
                    }
                });
            }
            PaletteAction::OpenWikiDoc { rel_path } => {
                self.close_modal(cx);
                self.select_domain(DomainTab::Vault, window, cx);
                self.vault
                    .update(cx, |v, cx| v.open_wiki_doc_by_path(rel_path, cx));
            }
        }
    }

    fn build_palette_items(&self, raw_query: &str, cx: &Context<Self>) -> Vec<PaletteItem> {
        let (scope, query) = parse_palette_query(raw_query, self.palette.scope);
        let searching = !query.is_empty();
        let mut items = Vec::new();

        if matches!(scope, PaletteScope::All | PaletteScope::Actions) {
            items.extend(self.collect_palette_actions(&query, scope, searching));
        }
        if matches!(scope, PaletteScope::Actions) || (scope == PaletteScope::All && searching) {
            items.extend(self.collect_palette_domains(&query));
        }

        let need_projects = matches!(scope, PaletteScope::All | PaletteScope::Sessions);
        if need_projects {
            let projects = self.service.list_projects();
            let project_names: HashMap<&str, &str> = projects
                .iter()
                .map(|p| (p.id.as_str(), p.name.as_str()))
                .collect();
            items.extend(self.collect_palette_sessions(&query, scope, searching, &project_names));
            if (scope == PaletteScope::All && searching) || scope == PaletteScope::Sessions {
                items.extend(collect_palette_projects(&query, &projects));
            }
        }

        if matches!(scope, PaletteScope::All | PaletteScope::Hosts) {
            items.extend(self.collect_palette_hosts(&query, scope, searching, cx));
        }
        if matches!(scope, PaletteScope::All | PaletteScope::Databases) {
            items.extend(self.collect_palette_databases(&query, scope, searching, cx));
        }
        if matches!(scope, PaletteScope::All | PaletteScope::Wiki) {
            items.extend(self.collect_palette_wiki(&query, scope, searching, cx));
        }

        items
    }

    fn collect_palette_actions(
        &self,
        query: &str,
        scope: PaletteScope,
        searching: bool,
    ) -> Vec<PaletteItem> {
        let is_macos = cfg!(target_os = "macos");
        let sidebar_label = if self.sidebars.is_open(self.domain) {
            "收起左侧边栏"
        } else {
            "展开左侧边栏"
        };
        let theme_label = if is_light_theme() {
            "切换为深色主题"
        } else {
            "切换为浅色主题"
        };
        let bot_label = if self.bot_dock_open {
            "收起 Bot 助手"
        } else {
            "打开 Bot 助手"
        };

        struct ActionDef {
            id: &'static str,
            icon: IconName,
            title: &'static str,
            subtitle: Option<&'static str>,
            shortcut: Option<&'static str>,
            keywords: &'static str,
            action: PaletteAction,
        }

        let mut action_defs = vec![
            ActionDef {
                id: "act-new-session",
                icon: IconName::MessageSquarePlus,
                title: "新建会话",
                subtitle: None,
                shortcut: Some(if is_macos { "⌘N" } else { "Ctrl+N" }),
                keywords: "new session chat 对话 新建",
                action: PaletteAction::NewSession,
            },
            ActionDef {
                id: "act-add-project",
                icon: IconName::FolderPlus,
                title: "添加项目",
                subtitle: None,
                shortcut: None,
                keywords: "add project repo workspace 项目 工作区",
                action: PaletteAction::AddProject,
            },
            ActionDef {
                id: "act-bot",
                icon: IconName::Bot,
                title: bot_label,
                subtitle: Some("全局跨项目 AI 助手"),
                shortcut: Some(if is_macos { "⌘⇧B" } else { "Ctrl+Shift+B" }),
                keywords: "bot assistant ai 助手",
                action: PaletteAction::ToggleBotDock,
            },
            ActionDef {
                id: "act-vault-picker",
                icon: IconName::KeyRound,
                title: "常用片段与凭据",
                subtitle: Some("搜索命令模板与加密密钥"),
                shortcut: Some(if is_macos { "⌘⇧K" } else { "Ctrl+Shift+K" }),
                keywords: "vault secret snippet password key 凭据 密钥 片段",
                action: PaletteAction::OpenVaultPicker,
            },
            ActionDef {
                id: "act-usage",
                icon: IconName::Activity,
                title: "查看用量与配额",
                subtitle: Some("当前 Agent 配额、7 天柱图与 51 周热力图"),
                shortcut: None,
                keywords: "usage quota token limit 用量 配额",
                action: PaletteAction::OpenUsage,
            },
            ActionDef {
                id: "act-machine",
                icon: IconName::Cpu,
                title: "查看本机负载",
                subtitle: Some("CPU、内存、网络与磁盘实时监控"),
                shortcut: None,
                keywords: "machine cpu memory disk network load monitor 本机 负载 监控",
                action: PaletteAction::ToggleMachineLoad,
            },
            ActionDef {
                id: "act-theme",
                icon: if is_light_theme() {
                    IconName::Moon
                } else {
                    IconName::Sun
                },
                title: theme_label,
                subtitle: None,
                shortcut: None,
                keywords: "theme dark light appearance 深色 浅色 主题 外观",
                action: PaletteAction::ToggleTheme,
            },
            ActionDef {
                id: "act-mcp",
                icon: IconName::Plug,
                title: "查看 MCP 服务器",
                subtitle: None,
                shortcut: None,
                keywords: "mcp server tools 服务器",
                action: PaletteAction::OpenMcp,
            },
            ActionDef {
                id: "act-shortcuts",
                icon: IconName::Keyboard,
                title: "键盘快捷键",
                subtitle: None,
                shortcut: Some(if is_macos { "⌘/" } else { "Ctrl+/" }),
                keywords: "shortcuts keymap hotkey 快捷键",
                action: PaletteAction::OpenShortcuts,
            },
            ActionDef {
                id: "act-settings",
                icon: IconName::Settings,
                title: "打开设置",
                subtitle: Some("Agent 接入、外观、字体与终端偏好"),
                shortcut: None,
                keywords: "settings preferences config agent 设置 配置",
                action: PaletteAction::OpenSettings,
            },
        ];
        if self.domain != DomainTab::Terminal {
            action_defs.insert(
                6,
                ActionDef {
                    id: "act-sidebar",
                    icon: IconName::PanelLeft,
                    title: sidebar_label,
                    subtitle: None,
                    shortcut: Some(if self.domain == DomainTab::Code {
                        "Alt+1"
                    } else if is_macos {
                        "⌘B"
                    } else {
                        "Ctrl+B"
                    }),
                    keywords: "sidebar panel toggle 侧栏 侧边栏 收起 展开",
                    action: PaletteAction::ToggleSidebar,
                },
            );
        }

        let mut matched = Vec::new();
        for def in action_defs {
            if let Some(score) =
                score_palette_match(query, def.title, def.subtitle, None, def.keywords)
            {
                matched.push(PaletteItem {
                    id: def.id.to_owned(),
                    group: PaletteGroup::Actions,
                    icon: PaletteIcon::Standard(def.icon),
                    title: def.title.to_owned(),
                    subtitle: def.subtitle.map(ToOwned::to_owned),
                    badge: None,
                    shortcut: def.shortcut,
                    status_dot: None,
                    action: def.action,
                    score,
                });
            }
        }
        let action_limit = if !searching && scope == PaletteScope::All {
            6
        } else {
            usize::MAX
        };
        finalize_palette_group(&mut matched, searching, action_limit);
        matched
    }

    fn collect_palette_domains(&self, query: &str) -> Vec<PaletteItem> {
        let domain_defs = [
            (
                DomainTab::Agent,
                IconName::Sparkles,
                "切换到 对话",
                "agent chat 对话 智能体",
            ),
            (
                DomainTab::Code,
                IconName::FileCode,
                "切换到 工作区",
                "code workspace git diff editor 代码 工作区",
            ),
            (
                DomainTab::Terminal,
                IconName::Terminal,
                "切换到 终端",
                "terminal shell pty bash powershell 终端",
            ),
            (
                DomainTab::Ssh,
                IconName::Server,
                "切换到 主机",
                "ssh host server sftp 主机 运维 服务器",
            ),
            (
                DomainTab::Sql,
                IconName::Database,
                "切换到 数据",
                "sql database mysql postgres redis sqlite 数据 数据库",
            ),
            (
                DomainTab::Vault,
                IconName::BookOpen,
                "切换到 知识库",
                "wiki vault notes docs 知识库 文档",
            ),
        ];
        let mut matched = Vec::new();
        for (tab, ic, title, kw) in domain_defs {
            let badge = (self.domain == tab).then(|| "当前".to_owned());
            if let Some(score) = score_palette_match(query, title, None, badge.as_deref(), kw) {
                matched.push(PaletteItem {
                    id: format!("dom-{tab:?}"),
                    group: PaletteGroup::Domains,
                    icon: PaletteIcon::Standard(ic),
                    title: title.to_owned(),
                    subtitle: None,
                    badge,
                    shortcut: None,
                    status_dot: None,
                    action: PaletteAction::SwitchDomain(tab),
                    score,
                });
            }
        }
        matched.sort_by_key(|a| std::cmp::Reverse(a.score));
        matched
    }

    fn collect_palette_sessions(
        &self,
        query: &str,
        scope: PaletteScope,
        searching: bool,
        project_names: &HashMap<&str, &str>,
    ) -> Vec<PaletteItem> {
        let mut matched = Vec::new();
        for s in self.service.list_sessions(None) {
            if s.archived || s.project_id == BOT_PROJECT_ID || s.project_id == WIKI_PROJECT_ID {
                continue;
            }
            let proj_name = project_names
                .get(s.project_id.as_str())
                .copied()
                .unwrap_or("独立会话");
            let status_text = s.status.display_zh();
            let kw = format!("{} {} session 会话", s.agent_kind.name(), status_text);
            if let Some(score) = score_palette_match(
                query,
                &s.title,
                Some(status_text),
                Some(proj_name),
                &kw,
            ) {
                let dot = match s.status {
                    SessionStatus::Running => Some(ACCENT_GREEN),
                    SessionStatus::Connecting => Some(ACCENT_BLUE),
                    SessionStatus::WaitingPermission => Some(ACCENT_AMBER),
                    SessionStatus::Error => Some(ACCENT_RED),
                    SessionStatus::Idle | SessionStatus::Interrupted => None,
                };
                matched.push(PaletteItem {
                    id: format!("sess-{}", s.id),
                    group: PaletteGroup::Sessions,
                    icon: PaletteIcon::Agent(s.agent_kind),
                    title: s.title,
                    subtitle: Some(status_text.to_owned()),
                    badge: Some(proj_name.to_owned()),
                    shortcut: None,
                    status_dot: dot,
                    action: PaletteAction::SelectSession {
                        session_id: s.id,
                        project_id: s.project_id,
                    },
                    score,
                });
            }
        }
        finalize_palette_group(
            &mut matched,
            searching,
            if scope == PaletteScope::Sessions {
                16
            } else if searching {
                8
            } else {
                4
            },
        );
        matched
    }

    fn collect_palette_hosts(
        &self,
        query: &str,
        scope: PaletteScope,
        searching: bool,
        cx: &Context<Self>,
    ) -> Vec<PaletteItem> {
        let hosts = self.hosts.read(cx).list_hosts().to_vec();
        let mut matched = Vec::new();
        for h in hosts {
            let endpoint = if h.user.trim().is_empty() {
                format!("{}:{}", h.address, h.port)
            } else {
                format!("{}@{}:{}", h.user, h.address, h.port)
            };
            let group_badge = (!h.group.trim().is_empty()).then(|| h.group.clone());
            let kw = format!("ssh host server 主机 {} {}", h.tags.join(" "), h.group);
            if let Some(score) = score_palette_match(
                query,
                &h.name,
                Some(&endpoint),
                group_badge.as_deref(),
                &kw,
            ) {
                matched.push(PaletteItem {
                    id: format!("host-{}", h.id),
                    group: PaletteGroup::Hosts,
                    icon: PaletteIcon::Standard(IconName::Server),
                    title: h.name.clone(),
                    subtitle: Some(endpoint),
                    badge: group_badge,
                    shortcut: None,
                    status_dot: None,
                    action: PaletteAction::ConnectHost(h),
                    score,
                });
            }
        }
        finalize_palette_group(
            &mut matched,
            searching,
            if scope == PaletteScope::Hosts {
                16
            } else if searching {
                6
            } else {
                3
            },
        );
        matched
    }

    fn collect_palette_databases(
        &self,
        query: &str,
        scope: PaletteScope,
        searching: bool,
        cx: &Context<Self>,
    ) -> Vec<PaletteItem> {
        let targets = self.sql.read(cx).list_mention_targets();
        let mut matched = Vec::new();
        for db in targets {
            let kw = format!("sql db database redis 数据库 {}", db.tags.join(" "));
            if let Some(score) = score_palette_match(
                query,
                &db.name,
                Some(&db.endpoint),
                Some(&db.engine_label),
                &kw,
            ) {
                matched.push(PaletteItem {
                    id: format!("db-{}", db.id),
                    group: PaletteGroup::Databases,
                    icon: PaletteIcon::Standard(IconName::Database),
                    title: db.name,
                    subtitle: Some(db.endpoint),
                    badge: Some(db.engine_label),
                    shortcut: None,
                    status_dot: None,
                    action: PaletteAction::OpenSqlSource {
                        source_id: db.id,
                        is_redis: db.is_redis,
                    },
                    score,
                });
            }
        }
        finalize_palette_group(
            &mut matched,
            searching,
            if scope == PaletteScope::Databases {
                16
            } else if searching {
                6
            } else {
                3
            },
        );
        matched
    }

    fn collect_palette_wiki(
        &self,
        query: &str,
        scope: PaletteScope,
        searching: bool,
        cx: &Context<Self>,
    ) -> Vec<PaletteItem> {
        let docs = self.vault.read(cx).wiki_docs().to_vec();
        let mut matched = Vec::new();
        for doc in docs {
            let kw = format!("wiki doc note 知识库 文档 {}", doc.tags.join(" "));
            if let Some(score) =
                score_palette_match(query, &doc.title, Some(&doc.rel_path), None, &kw)
            {
                matched.push(PaletteItem {
                    id: format!("wiki-{}", doc.rel_path),
                    group: PaletteGroup::Wiki,
                    icon: PaletteIcon::Standard(IconName::FileText),
                    title: doc.title,
                    subtitle: Some(doc.rel_path.clone()),
                    badge: None,
                    shortcut: None,
                    status_dot: None,
                    action: PaletteAction::OpenWikiDoc {
                        rel_path: doc.rel_path,
                    },
                    score,
                });
            }
        }
        finalize_palette_group(
            &mut matched,
            searching,
            if scope == PaletteScope::Wiki {
                16
            } else if searching {
                6
            } else {
                3
            },
        );
        matched
    }

    pub(super) fn render_command_palette_modal(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let raw_query = self.search_input.read(cx).value().to_string();
        let (effective_scope, parsed_query) = parse_palette_query(&raw_query, self.palette.scope);
        let has_query = !raw_query.is_empty();
        let items = self.cached_palette_items(cx);
        let total_items = items.len();
        let selected_idx = self.palette.selection.clamped(total_items);
        let scroll_handle = self.palette.selection.scroll_handle();
        let light = is_light_theme();

        // Build flat children (interleaving group headers + item rows) so `scroll_to_item`
        // aligns 1:1 with `flat_scroll_child_index`.
        let mut flat_rows: Vec<gpui::AnyElement> = Vec::with_capacity(items.len() + 8);
        let mut prev_group: Option<PaletteGroup> = None;
        for (idx, item) in items.iter().enumerate() {
            if prev_group != Some(item.group) {
                let first_header = prev_group.is_none();
                prev_group = Some(item.group);
                flat_rows.push(
                    div()
                        .px_2p5()
                        .pt(px(if first_header { 2.0 } else { 10.0 }))
                        .pb_1()
                        .text_size(text_micro())
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(c(TEXT_MUTED))
                        .child(item.group.title())
                        .into_any_element(),
                );
            }
            let is_selected = idx == selected_idx;
            let action = item.action.clone();
            let row_icon = match &item.icon {
                PaletteIcon::Standard(ic) => icon(*ic, 14.0)
                    .text_color(c(if is_selected {
                        TEXT_PRIMARY
                    } else {
                        TEXT_SECONDARY
                    }))
                    .into_any_element(),
                PaletteIcon::Agent(kind) => agent_icon(*kind, 14.0).into_any_element(),
            };

            flat_rows.push(
                div()
                    .id(SharedString::from(format!("pal-item-{}-{}", idx, item.id)))
                    .h(px(36.0))
                    .px_2p5()
                    .rounded(px(RADIUS_MD))
                    .border_1()
                    .border_color(if is_selected {
                        c(BORDER_STRONG)
                    } else {
                        gpui::transparent_black()
                    })
                    .when(is_selected, |d| {
                        d.bg(c(if light { BG_CARD } else { BG_ACTIVE }))
                            .shadow(if light {
                                tactile_shadow()
                            } else {
                                control_inset_shadow()
                            })
                    })
                    .when(!is_selected, |d| d.hover(|s| s.bg(c(BG_HOVER))))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .on_mouse_move(cx.listener(move |this, _, _, cx| {
                        if this.palette.selection.index() != idx {
                            this.palette.selection.set_without_scroll(idx);
                            cx.notify();
                        }
                    }))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.execute_palette_action(action.clone(), window, cx);
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap_2p5()
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(row_icon),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .max_w(px(260.0))
                                    .truncate()
                                    .text_size(text_caption())
                                    .font_weight(if is_selected {
                                        FontWeight::MEDIUM
                                    } else {
                                        FontWeight::NORMAL
                                    })
                                    .text_color(c(TEXT_PRIMARY))
                                    .child(item.title.clone()),
                            )
                            .when_some(item.subtitle.clone(), |row, sub| {
                                row.child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(text_micro())
                                        .text_color(c(TEXT_MUTED))
                                        .child(sub),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .when_some(item.status_dot, |right, col| {
                                right.child(div().size(px(6.0)).rounded_full().bg(c(col)))
                            })
                            .when_some(item.badge.clone(), |right, b| {
                                right.child(
                                    subtle_chip()
                                        .h(px(20.0))
                                        .px_1p5()
                                        .text_size(text_micro())
                                        .child(b),
                                )
                            })
                            .when_some(item.shortcut, |right, sc| right.child(kbd_hint(sc))),
                    )
                    .into_any_element(),
            );
        }

        modal_shell(620.0)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                // Top Search Header + Scope Filter Bar
                div()
                    .rounded_t(px(RADIUS_LG - 1.0))
                    .bg(c(BG_PANEL))
                    .border_b_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .px_4()
                            .h(px(48.0))
                            .flex()
                            .items_center()
                            .gap_2p5()
                            .child(
                                icon(IconName::Search, 15.0).text_color(c(if has_query {
                                    ACCENT_BLUE
                                } else {
                                    TEXT_MUTED
                                })),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(Input::new(&self.search_input).small().appearance(false)),
                            )
                            .when(has_query, |row| {
                                row.child(
                                    div()
                                        .id("pal-clear-query")
                                        .size(px(22.0))
                                        .rounded(px(RADIUS_MD))
                                        .cursor_pointer()
                                        .hover(|s| s.bg(c(BG_HOVER)))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .tooltip(tip("清空搜索"))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.search_input.update(cx, |st, cx| {
                                                st.set_value("", window, cx);
                                                st.focus(window, cx);
                                            });
                                            this.palette.on_query_changed();
                                            cx.notify();
                                        }))
                                        .child(icon(IconName::X, 12.0).text_color(c(TEXT_MUTED))),
                                )
                            })
                            .child(kbd_hint("Esc")),
                    )
                    .child(
                        // Scope filter chips row
                        div()
                            .px_4()
                            .pb_2p5()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .children(PaletteScope::ALL.into_iter().map(|sc| {
                                let active = effective_scope == sc;
                                div()
                                    .id(SharedString::from(format!("pal-scope-{sc:?}")))
                                    .h(px(22.0))
                                    .px_2()
                                    .rounded(px(RADIUS_MD))
                                    .border_1()
                                    .border_color(if active {
                                        c(BORDER_STRONG)
                                    } else {
                                        gpui::transparent_black()
                                    })
                                    .when(active, |d| {
                                        d.bg(c(if light { BG_CARD } else { BG_ACTIVE }))
                                            .shadow(if light {
                                                tactile_shadow()
                                            } else {
                                                control_inset_shadow()
                                            })
                                    })
                                    .when(!active, |d| {
                                        d.hover(|s| {
                                            s.bg(c(BG_HOVER)).text_color(c(TEXT_PRIMARY))
                                        })
                                    })
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .text_size(text_micro())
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
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.set_palette_scope(sc, window, cx);
                                    }))
                                    .child(sc.label())
                            })),
                    ),
            )
            .child(
                // Fixed-height scrollable result list so typing never bounces modal height
                div()
                    .id("modal-palette-scroll")
                    .track_scroll(scroll_handle)
                    .h(px(360.0))
                    .overflow_y_scroll()
                    .p_2p5()
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .when(flat_rows.is_empty(), |d| {
                        d.child(
                            div()
                                .h(px(320.0))
                                .flex()
                                .flex_col()
                                .items_center()
                                .justify_center()
                                .gap_2()
                                .child(icon(IconName::Search, 20.0).text_color(c(TEXT_MUTED)))
                                .child(
                                    div()
                                        .text_size(text_ui())
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(c(TEXT_SECONDARY))
                                        .child(if parsed_query.is_empty() {
                                            format!("「{}」暂无可用项目", effective_scope.label())
                                        } else {
                                            format!("没有匹配「{parsed_query}」的结果")
                                        }),
                                )
                                .child(
                                    div()
                                        .text_size(text_micro())
                                        .text_color(c(TEXT_MUTED))
                                        .child("试试按 Tab 切换分类，或输入关键词搜索"),
                                ),
                        )
                    })
                    .children(flat_rows),
            )
            .child(
                // Unified tactile keyboard hint footer
                div()
                    .h(px(36.0))
                    .px_4()
                    .rounded_b(px(RADIUS_LG - 1.0))
                    .bg(c(BG_PANEL))
                    .border_t_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_size(text_micro())
                    .text_color(c(TEXT_MUTED))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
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
                                    .child("执行"),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .child(kbd_hint("Tab"))
                                    .child("切换分类"),
                            ),
                    )
                    .child(format!("共 {total_items} 项")),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_power_user_scope_prefixes_and_cycles_scopes() {
        assert_eq!(
            parse_palette_query("> theme", PaletteScope::All),
            (PaletteScope::Actions, "theme".to_owned())
        );
        assert_eq!(
            parse_palette_query("@prod", PaletteScope::All),
            (PaletteScope::Hosts, "prod".to_owned())
        );
        assert_eq!(
            parse_palette_query("#redis", PaletteScope::All),
            (PaletteScope::Databases, "redis".to_owned())
        );
        assert_eq!(
            parse_palette_query("/arch", PaletteScope::All),
            (PaletteScope::Wiki, "arch".to_owned())
        );
        assert_eq!(
            parse_palette_query("usage", PaletteScope::Sessions),
            (PaletteScope::Sessions, "usage".to_owned())
        );

        assert_eq!(PaletteScope::All.cycle(1), PaletteScope::Actions);
        assert_eq!(PaletteScope::All.cycle(-1), PaletteScope::Wiki);
        assert_eq!(strip_palette_prefix("> theme").as_deref(), Some("theme"));
        assert_eq!(strip_palette_prefix(" @prod").as_deref(), Some("prod"));
        assert_eq!(strip_palette_prefix("plain"), None);
    }

    #[test]
    fn multi_term_scoring_ranks_title_prefix_over_keyword_matches() {
        let title_hit = score_palette_match("配额", "查看用量与配额", None, None, "usage").unwrap();
        let prefix_hit =
            score_palette_match("查看", "查看用量与配额", None, None, "usage").unwrap();
        let kw_hit = score_palette_match("usage", "查看用量与配额", None, None, "usage").unwrap();
        assert!(prefix_hit > title_hit);
        assert!(title_hit > kw_hit);
        assert!(
            score_palette_match("prod pg", "生产主库", Some("10.0.0.1"), Some("PostgreSQL"), "prod pg")
                .is_some()
        );
        assert!(
            score_palette_match("prod mysql", "生产主库", Some("10.0.0.1"), Some("PostgreSQL"), "prod")
                .is_none()
        );
    }
}
