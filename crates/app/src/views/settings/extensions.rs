//! Settings → MCP 与 Skills management page.
//!
//! Reads and writes each agent's native MCP and `skills/<slug>/SKILL.md` configurations
//! (Agy `mcp_config.json`, Codex `config.toml`, Claude Code `~/.claude.json` / `.mcp.json`,
//! Kimi Code `mcp.json`) across Local & WSL environments and Global / Project scopes, with
//! one-click multi-Agent synchronization.

use std::collections::HashMap;

use aio_agent::AgentKind;
use aio_platform::ExecutionEnv;
use aio_workbench::{
    ExtensionScope, ExtensionsSnapshot, McpHttpProbeStatus, McpServerDraft, McpServerEntry,
    McpTransport, SkillDraft, SkillEntry, delete_mcp_server, delete_skill, format_args_text,
    format_env_lines, format_header_lines, load_extensions_snapshot, parse_args_text,
    parse_env_lines, parse_header_lines, parse_mcp_json_snippet, save_mcp_server, save_skill,
};
use gpui::{
    AnyElement, AppContext as _, Context, Entity, FontWeight, InteractiveElement, IntoElement,
    MouseButton, ParentElement, SharedString, StatefulInteractiveElement, Styled, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::{
    ActiveTheme as _, Disableable as _, Sizable,
    button::{Button, ButtonVariants as _},
    input::{InputState, Textarea, TextareaState},
    menu::{DropdownMenu as _, PopupMenuItem},
    switch::Switch,
};

use super::{row_divider, setting_row};
use crate::app_view::{ActiveModal, AioApp};
use crate::theme::{
    ACCENT_AMBER, ACCENT_AMBER_BG, ACCENT_AMBER_BORDER, ACCENT_BLUE, ACCENT_BLUE_BG,
    ACCENT_BLUE_BORDER, ACCENT_RED, ACCENT_RED_BG, ACCENT_RED_BORDER, ACCENT_RED_TEXT, BG_INPUT,
    BG_PANEL, BORDER_STRONG, BORDER_SUBTLE, IconName, ModalSize, RADIUS_MD, TEXT_MUTED,
    TEXT_PRIMARY, TEXT_PROSE, TEXT_SECONDARY, TypographyExt as _, agent_icon, c, compact_button,
    compact_danger_button, compact_primary_button, icon, primary_button, text_caption, text_micro,
    text_title, text_ui, tip,
};
use crate::ui::{
    BadgeTone, agent_badge_tone, badge, control_inset_shadow, icon_action_trigger, segmented_item,
    segmented_track,
    subtle_chip, surface_card,
};
use crate::views::markdown::{MarkdownTextViewCache, render_markdown_with_mermaid};
use crate::views::modals::{form_input, modal_footer, modal_shell};

const EXTENSION_MODAL_HEIGHT: f32 = 620.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ExtensionsSubTab {
    #[default]
    Mcp,
    Skills,
    Roles,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum McpTransportKind {
    #[default]
    Stdio,
    Http,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ActiveExtensionEditor {
    McpForm {
        original_name: Option<String>,
        transport: McpTransportKind,
        enabled: bool,
        targets: Vec<AgentKind>,
    },
    McpJsonImport {
        targets: Vec<AgentKind>,
    },
    SkillForm {
        original_slug: Option<String>,
        targets: Vec<AgentKind>,
        preview_mode: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum PendingDelete {
    Mcp(String),
    Skill(String),
    Role {
        role_id: String,
        scope: aio_workbench::RoleScope,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum McpProbeUiState {
    Probing,
    UntrustedProject,
    Ready {
        tool_count: Option<usize>,
        uses_oauth: bool,
    },
    AuthRequired {
        has_saved_oauth: bool,
    },
    Error(String),
}

struct InFlightOAuth {
    id: u64,
    env: ExecutionEnv,
    scope: ExtensionScope,
    name: String,
    abort_handle: tokio::task::AbortHandle,
}

pub struct ExtensionsEditorState {
    pub(super) env: ExecutionEnv,
    pub(super) scope: ExtensionScope,
    pub(super) tab: ExtensionsSubTab,
    snapshot: ExtensionsSnapshot,
    loading: bool,
    load_seq: u64,
    saving: bool,
    save_seq: u64,
    pub(super) error: Option<String>,
    pub(super) editor: Option<ActiveExtensionEditor>,
    pub(super) pending_delete: Option<PendingDelete>,
    mcp_probes: HashMap<String, McpProbeUiState>,
    mcp_probe_seq: u64,
    mcp_entry_seq_counter: u64,
    mcp_entry_probe_seq: HashMap<String, u64>,
    oauth_flow_seq: u64,
    oauth_in_flight: Option<InFlightOAuth>,

    // MCP form inputs
    mcp_name_input: Entity<InputState>,
    mcp_command_input: Entity<InputState>,
    mcp_args_input: Entity<InputState>,
    mcp_env_input: Entity<TextareaState>,
    mcp_url_input: Entity<InputState>,
    mcp_headers_input: Entity<TextareaState>,
    mcp_json_input: Entity<TextareaState>,

    // Skill form inputs
    skill_slug_input: Entity<InputState>,
    skill_name_input: Entity<InputState>,
    skill_desc_input: Entity<InputState>,
    skill_body_input: Entity<TextareaState>,
    skill_preview_cache: MarkdownTextViewCache,

    // Role studio (full-page in-place editor under Settings → 角色)
    pub(super) role_studio: Option<super::roles::RoleFormState>,
    pub(super) role_inputs: super::roles::RoleEditorInputs,
}

impl ExtensionsEditorState {
    pub fn new(
        highlighter_factory: gpui_base::input::InputHighlighterFactory,
        window: &mut Window,
        cx: &mut Context<AioApp>,
    ) -> Self {
        Self {
            env: ExecutionEnv::Local,
            scope: ExtensionScope::Global,
            tab: ExtensionsSubTab::Mcp,
            snapshot: ExtensionsSnapshot::default(),
            loading: false,
            load_seq: 0,
            saving: false,
            save_seq: 0,
            error: None,
            editor: None,
            pending_delete: None,
            mcp_probes: HashMap::new(),
            mcp_probe_seq: 0,
            mcp_entry_seq_counter: 0,
            mcp_entry_probe_seq: HashMap::new(),
            oauth_flow_seq: 0,
            oauth_in_flight: None,
            mcp_name_input: cx.new(|cx| InputState::new(window, cx).placeholder("例如 github")),
            mcp_command_input: cx.new(|cx| InputState::new(window, cx).placeholder("例如 npx / uvx")),
            mcp_args_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("例如 -y @modelcontextprotocol/server-github")
            }),
            mcp_env_input: cx.new(|cx| {
                TextareaState::new(window, cx)
                    .rows(3)
                    .placeholder("每行一条 KEY=VALUE（可选）")
            }),
            mcp_url_input: cx.new(|cx| {
                InputState::new(window, cx).placeholder("https://example.com/mcp")
            }),
            mcp_headers_input: cx.new(|cx| {
                TextareaState::new(window, cx)
                    .rows(3)
                    .placeholder("每行一条 Key: Value（可选）")
            }),
            mcp_json_input: cx.new(|cx| {
                TextareaState::new(window, cx)
                    .rows(14)
                    .placeholder(
                        "{\n  \"mcpServers\": {\n    \"fs\": { \"command\": \"npx\", \"args\": [\"-y\", \"@modelcontextprotocol/server-filesystem\", \"/work\"] }\n  }\n}",
                    )
            }),
            skill_slug_input: cx
                .new(|cx| InputState::new(window, cx).placeholder("例如 release-check")),
            skill_name_input: cx
                .new(|cx| InputState::new(window, cx).placeholder("例如 release-check")),
            skill_desc_input: cx.new(|cx| {
                InputState::new(window, cx).placeholder("描述何时触发该技能，供智能体按需加载")
            }),
            skill_body_input: cx.new(|cx| {
                TextareaState::new(window, cx)
                    .rows(10)
                    .placeholder("# 技能说明\n\n写明执行步骤、约束与验收方式…")
            }),
            skill_preview_cache: MarkdownTextViewCache::default(),
            role_studio: None,
            role_inputs: super::roles::RoleEditorInputs::new(highlighter_factory, window, cx),
        }
    }

    pub fn is_role_studio_open(&self) -> bool {
        self.tab == ExtensionsSubTab::Roles && self.role_studio.is_some()
    }

    pub fn close_editor(&mut self) {
        self.editor = None;
        self.error = None;
    }

    pub fn is_skill_preview_active(&self) -> bool {
        matches!(
            self.editor,
            Some(ActiveExtensionEditor::SkillForm {
                preview_mode: true,
                ..
            })
        )
    }
}

fn default_agent_targets(app: &AioApp) -> Vec<AgentKind> {
    let enabled: Vec<AgentKind> = app.service.agent_settings().enabled().collect();
    if enabled.is_empty() {
        AgentKind::ALL.to_vec()
    } else {
        enabled
    }
}

fn toggle_target(targets: &mut Vec<AgentKind>, kind: AgentKind) {
    if let Some(pos) = targets.iter().position(|k| *k == kind) {
        if targets.len() > 1 {
            targets.remove(pos);
        }
    } else {
        targets.push(kind);
    }
}

impl AioApp {
    pub(super) fn open_extensions_settings(&mut self, cx: &mut Context<Self>) {
        let env = self.current_project_env();
        let env_changed = self.extensions.env != env;
        self.extensions.env = env.clone();
        let mut scope_changed = false;
        if let ExtensionScope::Project { project_id, .. } = &self.extensions.scope {
            let still_matches = self
                .service
                .get_project(project_id)
                .is_some_and(|p| p.env == env);
            if !still_matches {
                self.extensions.scope = ExtensionScope::Global;
                scope_changed = true;
            }
        }
        if env_changed || scope_changed {
            self.extensions.snapshot = ExtensionsSnapshot::default();
            self.extensions.mcp_probes.clear();
            self.extensions.mcp_entry_probe_seq.clear();
            self.extensions.mcp_probe_seq = self.extensions.mcp_probe_seq.wrapping_add(1);
        }
        self.extensions.error = None;
        self.extensions.pending_delete = None;
        self.extensions.role_studio = None;
        self.service.invalidate_roles_cache();
        self.refresh_extensions_snapshot(true, cx);
    }

    fn select_extensions_env(&mut self, env: ExecutionEnv, cx: &mut Context<Self>) {
        if self.extensions.env == env {
            return;
        }
        self.extensions.env = env;
        self.extensions.scope = ExtensionScope::Global;
        self.extensions.snapshot = ExtensionsSnapshot::default();
        self.extensions.mcp_probes.clear();
        self.extensions.mcp_entry_probe_seq.clear();
        self.extensions.mcp_probe_seq = self.extensions.mcp_probe_seq.wrapping_add(1);
        self.extensions.editor = None;
        self.extensions.role_studio = None;
        self.extensions.pending_delete = None;
        self.extensions.error = None;
        self.refresh_extensions_snapshot(true, cx);
    }

    fn select_extensions_scope(&mut self, scope: ExtensionScope, cx: &mut Context<Self>) {
        if self.extensions.scope == scope {
            return;
        }
        self.extensions.scope = scope;
        self.extensions.snapshot = ExtensionsSnapshot::default();
        self.extensions.mcp_probes.clear();
        self.extensions.mcp_entry_probe_seq.clear();
        self.extensions.mcp_probe_seq = self.extensions.mcp_probe_seq.wrapping_add(1);
        self.extensions.editor = None;
        self.extensions.role_studio = None;
        self.extensions.pending_delete = None;
        self.extensions.error = None;
        self.refresh_extensions_snapshot(true, cx);
    }

    fn refresh_extensions_snapshot(&mut self, reprobe_http_mcps: bool, cx: &mut Context<Self>) {
        self.extensions.load_seq = self.extensions.load_seq.wrapping_add(1);
        let seq = self.extensions.load_seq;
        self.extensions.loading = true;
        let env = self.extensions.env.clone();
        let scope = self.extensions.scope.clone();
        let runtime = self.service.runtime().clone();
        cx.spawn(async move |this, cx| {
            let result = runtime
                .spawn(async move { load_extensions_snapshot(&env, &scope).await })
                .await
                .map_err(anyhow::Error::from)
                .and_then(|r| r);
            let _ = this.update(cx, |app, cx| {
                if app.extensions.load_seq != seq {
                    return;
                }
                app.extensions.loading = false;
                match result {
                    Ok(snap) => {
                        app.extensions.snapshot = snap;
                        if reprobe_http_mcps {
                            app.probe_visible_http_mcps(cx);
                        }
                    }
                    Err(err) => {
                        app.extensions.error = Some(format!("读取配置失败：{err}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn probe_visible_http_mcps(&mut self, cx: &mut Context<Self>) {
        self.extensions.mcp_probe_seq = self.extensions.mcp_probe_seq.wrapping_add(1);
        let scope_seq = self.extensions.mcp_probe_seq;
        self.extensions.mcp_probes.clear();
        self.extensions.mcp_entry_probe_seq.clear();

        // Never fire zero-click outbound probes against repositories the user has not yet trusted.
        let is_untrusted_project = match &self.extensions.scope {
            ExtensionScope::Project { project_id, .. } => {
                !self.service.is_project_mcp_trusted(project_id)
            }
            ExtensionScope::Global => false,
        };

        struct ProbeTarget {
            name: String,
            url: String,
            headers: Vec<(String, String)>,
        }
        let targets: Vec<ProbeTarget> = self
            .extensions
            .snapshot
            .mcp_servers
            .iter()
            .filter(|e| e.enabled)
            .filter_map(|e| match &e.transport {
                McpTransport::Http { url, headers } => Some(ProbeTarget {
                    name: e.name.clone(),
                    url: url.clone(),
                    headers: headers.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
                }),
                McpTransport::Stdio { .. } => None,
            })
            .collect();

        if is_untrusted_project {
            for target in targets {
                self.extensions
                    .mcp_probes
                    .insert(target.name, McpProbeUiState::UntrustedProject);
            }
            return;
        }

        for target in targets {
            let entry_seq = self.next_mcp_entry_probe_seq(&target.name);
            self.extensions
                .mcp_probes
                .insert(target.name.clone(), McpProbeUiState::Probing);
            self.spawn_single_http_mcp_probe(
                scope_seq,
                entry_seq,
                target.name,
                target.url,
                target.headers,
                cx,
            );
        }
    }

    fn next_mcp_entry_probe_seq(&mut self, name: &str) -> u64 {
        self.extensions.mcp_entry_seq_counter =
            self.extensions.mcp_entry_seq_counter.wrapping_add(1);
        let entry_seq = self.extensions.mcp_entry_seq_counter;
        self.extensions
            .mcp_entry_probe_seq
            .insert(name.to_owned(), entry_seq);
        entry_seq
    }

    fn probe_single_http_mcp(&mut self, entry: McpServerEntry, cx: &mut Context<Self>) {
        let McpTransport::Http { url, headers } = entry.transport else {
            return;
        };
        let scope_seq = self.extensions.mcp_probe_seq;
        let entry_seq = self.next_mcp_entry_probe_seq(&entry.name);
        let headers_vec: Vec<(String, String)> = headers.into_iter().collect();
        self.extensions
            .mcp_probes
            .insert(entry.name.clone(), McpProbeUiState::Probing);
        self.spawn_single_http_mcp_probe(scope_seq, entry_seq, entry.name, url, headers_vec, cx);
        cx.notify();
    }

    fn spawn_single_http_mcp_probe(
        &self,
        scope_seq: u64,
        entry_seq: u64,
        name: String,
        url: String,
        headers: Vec<(String, String)>,
        cx: &mut Context<Self>,
    ) {
        let env = self.extensions.env.clone();
        let service = self.service.clone();
        let runtime = self.service.runtime().clone();
        cx.spawn(async move |this, cx| {
            let res = runtime
                .spawn(async move { service.probe_http_mcp(&env, &url, &headers).await })
                .await;
            let ui_state = match res {
                Ok(probe) => match probe.status {
                    McpHttpProbeStatus::Connected {
                        tool_count,
                        uses_oauth,
                    } => McpProbeUiState::Ready {
                        tool_count,
                        uses_oauth,
                    },
                    McpHttpProbeStatus::AuthRequired {
                        has_saved_oauth, ..
                    } => McpProbeUiState::AuthRequired { has_saved_oauth },
                    McpHttpProbeStatus::Error(msg) => McpProbeUiState::Error(msg),
                },
                Err(err) => McpProbeUiState::Error(format!("检测异常：{err}")),
            };
            let _ = this.update(cx, |app, cx| {
                if app.extensions.mcp_probe_seq != scope_seq
                    || app.extensions.mcp_entry_probe_seq.get(&name).copied() != Some(entry_seq)
                {
                    return;
                }
                app.extensions.mcp_probes.insert(name, ui_state);
                cx.notify();
            });
        })
        .detach();
    }

    fn cancel_mcp_oauth_login(&mut self, cx: &mut Context<Self>) {
        if let Some(flow) = self.extensions.oauth_in_flight.take() {
            flow.abort_handle.abort();
            self.show_toast(format!("已取消 MCP「{}」的 OAuth 授权", flow.name), cx);
            cx.notify();
        }
    }

    fn start_mcp_oauth_login(&mut self, entry: McpServerEntry, cx: &mut Context<Self>) {
        let McpTransport::Http { url, headers } = &entry.transport else {
            return;
        };
        if mcp_has_static_auth_header(&entry.transport) {
            self.show_toast(
                "已配置静态 Authorization 请求头，优先于 OAuth 生效；如需改用 OAuth 请先移除该请求头",
                cx,
            );
            return;
        }
        if self.extensions.oauth_in_flight.is_some() {
            return;
        }
        let name = entry.name.clone();
        let url = url.clone();
        let headers_vec: Vec<(String, String)> =
            headers.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        let env = self.extensions.env.clone();
        let scope = self.extensions.scope.clone();
        let service = self.service.clone();
        let runtime = self.service.runtime().clone();
        self.extensions.error = None;
        self.extensions.oauth_flow_seq = self.extensions.oauth_flow_seq.wrapping_add(1);
        let flow_id = self.extensions.oauth_flow_seq;

        let (auth_url_tx, auth_url_rx) = tokio::sync::oneshot::channel::<String>();
        let login_task = runtime.spawn({
            let service = service.clone();
            let env = env.clone();
            let url = url.clone();
            async move {
                service
                    .start_mcp_oauth_login(&env, &url, &headers_vec, auth_url_tx)
                    .await
            }
        });
        self.extensions.oauth_in_flight = Some(InFlightOAuth {
            id: flow_id,
            env: env.clone(),
            scope: scope.clone(),
            name: name.clone(),
            abort_handle: login_task.abort_handle(),
        });

        // Open the browser as soon as the authorization URL is generated, verifying scheme safety.
        cx.spawn(async move |this, cx| {
            if let Ok(auth_url) = auth_url_rx.await {
                let _ = this.update(cx, |app, cx| {
                    if auth_url.starts_with("https://") || auth_url.starts_with("http://") {
                        cx.open_url(&auth_url);
                        app.show_toast("已在浏览器打开 OAuth 授权页，完成后将自动生效", cx);
                    } else {
                        app.show_toast("已拦截非 HTTP(S) 的 OAuth 授权地址", cx);
                    }
                });
            }
        })
        .detach();

        cx.spawn(async move |this, cx| {
            let join_res = login_task.await;
            let _ = this.update(cx, |app, cx| {
                if app
                    .extensions
                    .oauth_in_flight
                    .as_ref()
                    .is_some_and(|f| f.id == flow_id)
                {
                    app.extensions.oauth_in_flight = None;
                }
                let outcome = match join_res {
                    Ok(res) => res,
                    Err(join_err) if join_err.is_cancelled() => {
                        cx.notify();
                        return;
                    }
                    Err(join_err) => Err(anyhow::Error::from(join_err)),
                };
                let same_context = app.extensions.env == env && app.extensions.scope == scope;
                match outcome {
                    Ok(_) => {
                        // OAuth tokens apply globally across scopes/environments, without
                        // silently granting project-MCP trust to an untrusted repository.
                        let (_, active_running) = app.service.disconnect_all_idle_sessions();
                        app.refresh_agent_health_for_scope(&env, &scope);
                        app.show_toast(
                            format_extension_change_toast(
                                format!("MCP「{name}」OAuth 登录成功（所有已配置智能体共用）"),
                                active_running,
                            ),
                            cx,
                        );
                        if same_context {
                            app.probe_single_http_mcp(entry, cx);
                        }
                    }
                    Err(err) => {
                        let msg = format!("MCP「{name}」OAuth 登录失败：{err}");
                        if same_context {
                            app.extensions.error = Some(msg);
                        } else {
                            app.show_toast(msg, cx);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn logout_mcp_oauth(&mut self, entry: McpServerEntry, cx: &mut Context<Self>) {
        let McpTransport::Http { url, .. } = &entry.transport else {
            return;
        };
        let url = url.clone();
        let env = self.extensions.env.clone();
        let scope = self.extensions.scope.clone();
        let service = self.service.clone();
        let runtime = self.service.runtime().clone();
        cx.spawn(async move |this, cx| {
            let res = runtime
                .spawn(async move { service.logout_mcp_oauth(&url).await })
                .await
                .map_err(anyhow::Error::from)
                .and_then(|r| r);
            let _ = this.update(cx, |app, cx| {
                let same_context = app.extensions.env == env && app.extensions.scope == scope;
                match res {
                    Ok((_, active_running)) => {
                        app.show_toast(
                            format_extension_change_toast(
                                format!("已清除 MCP「{}」的 OAuth 凭据", entry.name),
                                active_running,
                            ),
                            cx,
                        );
                        if same_context && entry.enabled {
                            app.probe_single_http_mcp(entry, cx);
                        }
                    }
                    Err(err) => {
                        let msg = format!("清除 OAuth 凭据失败：{err}");
                        if same_context {
                            app.extensions.error = Some(msg);
                        } else {
                            app.show_toast(msg, cx);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn open_new_mcp_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.extensions.tab = ExtensionsSubTab::Mcp;
        self.extensions.error = None;
        self.extensions.pending_delete = None;
        let targets = default_agent_targets(self);
        self.extensions.editor = Some(ActiveExtensionEditor::McpForm {
            original_name: None,
            transport: McpTransportKind::Stdio,
            enabled: true,
            targets,
        });
        for input in [
            &self.extensions.mcp_name_input,
            &self.extensions.mcp_command_input,
            &self.extensions.mcp_args_input,
            &self.extensions.mcp_url_input,
        ] {
            input.update(cx, |st, cx| st.set_value("", window, cx));
        }
        for textarea in [
            &self.extensions.mcp_env_input,
            &self.extensions.mcp_headers_input,
            &self.extensions.mcp_json_input,
        ] {
            textarea.update(cx, |st, cx| st.set_value("", window, cx));
        }
        self.extensions
            .mcp_name_input
            .update(cx, |st, cx| st.focus(window, cx));
        self.active_modal = Some(ActiveModal::ExtensionEditor);
        cx.notify();
    }

    fn open_edit_mcp_form(
        &mut self,
        entry: &McpServerEntry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.extensions.tab = ExtensionsSubTab::Mcp;
        self.extensions.error = None;
        self.extensions.pending_delete = None;
        let transport_kind = match &entry.transport {
            McpTransport::Stdio { command, args, env } => {
                let cmd = command.clone();
                let args_str = format_args_text(args);
                let env_str = format_env_lines(env);
                self.extensions
                    .mcp_command_input
                    .update(cx, |st, cx| st.set_value(cmd, window, cx));
                self.extensions
                    .mcp_args_input
                    .update(cx, |st, cx| st.set_value(args_str, window, cx));
                self.extensions
                    .mcp_env_input
                    .update(cx, |st, cx| st.set_value(env_str, window, cx));
                self.extensions
                    .mcp_url_input
                    .update(cx, |st, cx| st.set_value("", window, cx));
                self.extensions
                    .mcp_headers_input
                    .update(cx, |st, cx| st.set_value("", window, cx));
                McpTransportKind::Stdio
            }
            McpTransport::Http { url, headers } => {
                let url_str = url.clone();
                let hdr_str = format_header_lines(headers);
                self.extensions
                    .mcp_url_input
                    .update(cx, |st, cx| st.set_value(url_str, window, cx));
                self.extensions
                    .mcp_headers_input
                    .update(cx, |st, cx| st.set_value(hdr_str, window, cx));
                self.extensions
                    .mcp_command_input
                    .update(cx, |st, cx| st.set_value("", window, cx));
                self.extensions
                    .mcp_args_input
                    .update(cx, |st, cx| st.set_value("", window, cx));
                self.extensions
                    .mcp_env_input
                    .update(cx, |st, cx| st.set_value("", window, cx));
                McpTransportKind::Http
            }
        };
        let name = entry.name.clone();
        self.extensions
            .mcp_name_input
            .update(cx, |st, cx| st.set_value(name, window, cx));
        self.extensions.editor = Some(ActiveExtensionEditor::McpForm {
            original_name: Some(entry.name.clone()),
            transport: transport_kind,
            enabled: entry.enabled,
            targets: if entry.agents.is_empty() {
                default_agent_targets(self)
            } else {
                entry.agents.clone()
            },
        });
        self.active_modal = Some(ActiveModal::ExtensionEditor);
        cx.notify();
    }

    fn switch_new_mcp_mode(&mut self, to_json: bool, window: &mut Window, cx: &mut Context<Self>) {
        let targets = match self.extensions.editor.as_ref() {
            Some(ActiveExtensionEditor::McpForm {
                original_name: None,
                targets,
                ..
            })
            | Some(ActiveExtensionEditor::McpJsonImport { targets }) => targets.clone(),
            _ => return,
        };
        self.extensions.error = None;
        if to_json {
            self.extensions.editor = Some(ActiveExtensionEditor::McpJsonImport { targets });
            self.extensions
                .mcp_json_input
                .update(cx, |st, cx| st.focus(window, cx));
        } else {
            self.extensions.editor = Some(ActiveExtensionEditor::McpForm {
                original_name: None,
                transport: McpTransportKind::Stdio,
                enabled: true,
                targets,
            });
            self.extensions
                .mcp_name_input
                .update(cx, |st, cx| st.focus(window, cx));
        }
        cx.notify();
    }

    fn submit_mcp_form(&mut self, cx: &mut Context<Self>) {
        let Some(ActiveExtensionEditor::McpForm {
            original_name,
            transport,
            enabled,
            targets,
        }) = self.extensions.editor.clone()
        else {
            return;
        };
        if self.extensions.saving {
            return;
        }
        let name = self
            .extensions
            .mcp_name_input
            .read(cx)
            .value()
            .trim()
            .to_owned();
        let transport_val = match transport {
            McpTransportKind::Stdio => {
                let command = self
                    .extensions
                    .mcp_command_input
                    .read(cx)
                    .value()
                    .trim()
                    .to_owned();
                let args = parse_args_text(&self.extensions.mcp_args_input.read(cx).value());
                let env = match parse_env_lines(&self.extensions.mcp_env_input.read(cx).value()) {
                    Ok(map) => map,
                    Err(err) => {
                        self.extensions.error = Some(err.to_string());
                        cx.notify();
                        return;
                    }
                };
                McpTransport::Stdio { command, args, env }
            }
            McpTransportKind::Http => {
                let url = self
                    .extensions
                    .mcp_url_input
                    .read(cx)
                    .value()
                    .trim()
                    .to_owned();
                let headers =
                    match parse_header_lines(&self.extensions.mcp_headers_input.read(cx).value()) {
                        Ok(map) => map,
                        Err(err) => {
                            self.extensions.error = Some(err.to_string());
                            cx.notify();
                            return;
                        }
                    };
                McpTransport::Http { url, headers }
            }
        };

        let draft = McpServerDraft {
            original_name,
            name: name.clone(),
            transport: transport_val,
            enabled,
            targets,
        };
        self.extensions.saving = true;
        self.extensions.save_seq = self.extensions.save_seq.wrapping_add(1);
        let save_seq = self.extensions.save_seq;
        self.extensions.error = None;
        let env = self.extensions.env.clone();
        let scope = self.extensions.scope.clone();
        let env_for_post = env.clone();
        let scope_for_post = scope.clone();
        let runtime = self.service.runtime().clone();
        cx.spawn(async move |this, cx| {
            let res = runtime
                .spawn(async move { save_mcp_server(&env, &scope, draft).await })
                .await
                .map_err(anyhow::Error::from)
                .and_then(|r| r);
            let _ = this.update(cx, |app, cx| {
                if app.extensions.save_seq == save_seq {
                    app.extensions.saving = false;
                }
                let same_context =
                    app.extensions.env == env_for_post && app.extensions.scope == scope_for_post;
                match res {
                    Ok(()) => {
                        if matches!(app.active_modal, Some(ActiveModal::ExtensionEditor))
                            && app.extensions.save_seq == save_seq
                        {
                            app.close_modal(cx);
                        }
                        if same_context {
                            app.refresh_extensions_snapshot(true, cx);
                        }
                        let active_running = app.refresh_agent_health_after_extension_change(
                            &env_for_post,
                            &scope_for_post,
                            true,
                        );
                        app.show_toast(
                            format_extension_change_toast(
                                format!("已保存 MCP：{name}"),
                                active_running,
                            ),
                            cx,
                        );
                    }
                    Err(err) => {
                        if same_context && app.extensions.save_seq == save_seq {
                            app.extensions.error = Some(err.to_string());
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn submit_mcp_json_import(&mut self, cx: &mut Context<Self>) {
        let Some(ActiveExtensionEditor::McpJsonImport { targets }) = self.extensions.editor.clone()
        else {
            return;
        };
        if self.extensions.saving {
            return;
        }
        let raw = self.extensions.mcp_json_input.read(cx).value().to_string();
        let drafts = match parse_mcp_json_snippet(&raw, targets) {
            Ok(d) => d,
            Err(err) => {
                self.extensions.error = Some(err.to_string());
                cx.notify();
                return;
            }
        };
        let count = drafts.len();
        self.extensions.saving = true;
        self.extensions.save_seq = self.extensions.save_seq.wrapping_add(1);
        let save_seq = self.extensions.save_seq;
        self.extensions.error = None;
        let env = self.extensions.env.clone();
        let scope = self.extensions.scope.clone();
        let env_for_post = env.clone();
        let scope_for_post = scope.clone();
        let runtime = self.service.runtime().clone();
        cx.spawn(async move |this, cx| {
            let res = runtime
                .spawn(async move {
                    let mut saved = 0usize;
                    for draft in drafts {
                        if let Err(err) = save_mcp_server(&env, &scope, draft).await {
                            return (saved, Err(err));
                        }
                        saved += 1;
                    }
                    (saved, Ok::<(), anyhow::Error>(()))
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                if app.extensions.save_seq == save_seq {
                    app.extensions.saving = false;
                }
                let same_context =
                    app.extensions.env == env_for_post && app.extensions.scope == scope_for_post;
                match res {
                    Ok((_saved, Ok(()))) => {
                        if matches!(app.active_modal, Some(ActiveModal::ExtensionEditor))
                            && app.extensions.save_seq == save_seq
                        {
                            app.close_modal(cx);
                        }
                        if same_context {
                            app.refresh_extensions_snapshot(true, cx);
                        }
                        let active_running = app.refresh_agent_health_after_extension_change(
                            &env_for_post,
                            &scope_for_post,
                            true,
                        );
                        app.show_toast(
                            format_extension_change_toast(
                                format!("已导入 {count} 个 MCP 服务"),
                                active_running,
                            ),
                            cx,
                        );
                    }
                    Ok((saved, Err(err))) => {
                        if saved > 0 {
                            if same_context {
                                app.refresh_extensions_snapshot(true, cx);
                            }
                            let _ = app.refresh_agent_health_after_extension_change(
                                &env_for_post,
                                &scope_for_post,
                                true,
                            );
                        }
                        if same_context && app.extensions.save_seq == save_seq {
                            app.extensions.error = Some(err.to_string());
                        }
                    }
                    Err(err) => {
                        if same_context && app.extensions.save_seq == save_seq {
                            app.extensions.error = Some(err.to_string());
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn toggle_mcp_entry(&mut self, entry: McpServerEntry, enabled: bool, cx: &mut Context<Self>) {
        if self.extensions.saving || self.extensions.loading {
            return;
        }
        let draft = McpServerDraft {
            original_name: Some(entry.name.clone()),
            name: entry.name.clone(),
            transport: entry.transport,
            enabled,
            targets: if entry.agents.is_empty() {
                default_agent_targets(self)
            } else {
                entry.agents
            },
        };
        self.extensions.saving = true;
        self.extensions.save_seq = self.extensions.save_seq.wrapping_add(1);
        let save_seq = self.extensions.save_seq;
        let env = self.extensions.env.clone();
        let scope = self.extensions.scope.clone();
        let env_for_post = env.clone();
        let scope_for_post = scope.clone();
        let runtime = self.service.runtime().clone();
        let label = entry.name;
        cx.spawn(async move |this, cx| {
            let res = runtime
                .spawn(async move { save_mcp_server(&env, &scope, draft).await })
                .await
                .map_err(anyhow::Error::from)
                .and_then(|r| r);
            let _ = this.update(cx, |app, cx| {
                if app.extensions.save_seq == save_seq {
                    app.extensions.saving = false;
                }
                let same_context =
                    app.extensions.env == env_for_post && app.extensions.scope == scope_for_post;
                match res {
                    Ok(()) => {
                        if same_context {
                            app.refresh_extensions_snapshot(true, cx);
                        }
                        // Only enabling an MCP in a project grants project-MCP trust; disabling
                        // an MCP in an untrusted repository must never elevate trust.
                        let active_running = app.refresh_agent_health_after_extension_change(
                            &env_for_post,
                            &scope_for_post,
                            enabled,
                        );
                        app.show_toast(
                            format_extension_change_toast(
                                format!(
                                    "{} MCP：{label}",
                                    if enabled { "已启用" } else { "已停用" }
                                ),
                                active_running,
                            ),
                            cx,
                        );
                    }
                    Err(err) => {
                        if same_context {
                            app.extensions.error = Some(err.to_string());
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn confirm_delete_mcp(&mut self, name: String, cx: &mut Context<Self>) {
        if self.extensions.saving || self.extensions.loading {
            return;
        }
        if self.extensions.oauth_in_flight.as_ref().is_some_and(|f| {
            f.env == self.extensions.env
                && f.scope == self.extensions.scope
                && f.name == name
        }) && let Some(flow) = self.extensions.oauth_in_flight.take()
        {
            flow.abort_handle.abort();
        }
        self.extensions.pending_delete = None;
        self.extensions.saving = true;
        self.extensions.save_seq = self.extensions.save_seq.wrapping_add(1);
        let save_seq = self.extensions.save_seq;
        let env = self.extensions.env.clone();
        let scope = self.extensions.scope.clone();
        let env_for_post = env.clone();
        let scope_for_post = scope.clone();
        let runtime = self.service.runtime().clone();
        let label = name.clone();
        cx.spawn(async move |this, cx| {
            let res = runtime
                .spawn(async move { delete_mcp_server(&env, &scope, name).await })
                .await
                .map_err(anyhow::Error::from)
                .and_then(|r| r);
            let _ = this.update(cx, |app, cx| {
                if app.extensions.save_seq == save_seq {
                    app.extensions.saving = false;
                }
                let same_context =
                    app.extensions.env == env_for_post && app.extensions.scope == scope_for_post;
                match res {
                    Ok(()) => {
                        if same_context {
                            app.extensions.mcp_probes.remove(&label);
                            app.extensions.mcp_entry_probe_seq.remove(&label);
                            app.refresh_extensions_snapshot(true, cx);
                        }
                        // Deleting an MCP must never implicitly trust an untrusted repository.
                        let active_running = app.refresh_agent_health_after_extension_change(
                            &env_for_post,
                            &scope_for_post,
                            false,
                        );
                        app.show_toast(
                            format_extension_change_toast(
                                format!("已删除 MCP：{label}"),
                                active_running,
                            ),
                            cx,
                        );
                    }
                    Err(err) => {
                        if same_context {
                            app.extensions.error = Some(err.to_string());
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn open_new_skill_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.extensions.tab = ExtensionsSubTab::Skills;
        self.extensions.error = None;
        self.extensions.pending_delete = None;
        self.extensions.editor = Some(ActiveExtensionEditor::SkillForm {
            original_slug: None,
            targets: default_agent_targets(self),
            preview_mode: false,
        });
        for input in [
            &self.extensions.skill_slug_input,
            &self.extensions.skill_name_input,
            &self.extensions.skill_desc_input,
        ] {
            input.update(cx, |st, cx| st.set_value("", window, cx));
        }
        self.extensions
            .skill_body_input
            .update(cx, |st, cx| st.set_value("", window, cx));
        self.extensions
            .skill_slug_input
            .update(cx, |st, cx| st.focus(window, cx));
        self.active_modal = Some(ActiveModal::ExtensionEditor);
        cx.notify();
    }

    fn open_edit_skill_form(
        &mut self,
        entry: &SkillEntry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.extensions.tab = ExtensionsSubTab::Skills;
        self.extensions.error = None;
        self.extensions.pending_delete = None;
        let slug = entry.slug.clone();
        let name = entry.name.clone();
        let desc = entry.description.clone();
        let body = entry.body.clone();
        self.extensions
            .skill_slug_input
            .update(cx, |st, cx| st.set_value(slug, window, cx));
        self.extensions
            .skill_name_input
            .update(cx, |st, cx| st.set_value(name, window, cx));
        self.extensions
            .skill_desc_input
            .update(cx, |st, cx| st.set_value(desc, window, cx));
        self.extensions
            .skill_body_input
            .update(cx, |st, cx| st.set_value(body, window, cx));
        self.extensions.editor = Some(ActiveExtensionEditor::SkillForm {
            original_slug: Some(entry.slug.clone()),
            targets: if entry.agents.is_empty() {
                default_agent_targets(self)
            } else {
                entry.agents.clone()
            },
            preview_mode: false,
        });
        self.active_modal = Some(ActiveModal::ExtensionEditor);
        cx.notify();
    }

    fn submit_skill_form(&mut self, cx: &mut Context<Self>) {
        let Some(ActiveExtensionEditor::SkillForm {
            original_slug,
            targets,
            ..
        }) = self.extensions.editor.clone()
        else {
            return;
        };
        if self.extensions.saving {
            return;
        }
        let slug = self
            .extensions
            .skill_slug_input
            .read(cx)
            .value()
            .trim()
            .to_owned();
        let name_raw = self
            .extensions
            .skill_name_input
            .read(cx)
            .value()
            .trim()
            .to_owned();
        let name = if name_raw.is_empty() {
            slug.clone()
        } else {
            name_raw
        };
        let description = self
            .extensions
            .skill_desc_input
            .read(cx)
            .value()
            .trim()
            .to_owned();
        let body = self.extensions.skill_body_input.read(cx).value().to_string();

        let draft = SkillDraft {
            original_slug,
            slug: slug.clone(),
            name,
            description,
            body,
            targets,
        };
        self.extensions.saving = true;
        self.extensions.save_seq = self.extensions.save_seq.wrapping_add(1);
        let save_seq = self.extensions.save_seq;
        self.extensions.error = None;
        let env = self.extensions.env.clone();
        let scope = self.extensions.scope.clone();
        let env_for_post = env.clone();
        let scope_for_post = scope.clone();
        let runtime = self.service.runtime().clone();
        cx.spawn(async move |this, cx| {
            let res = runtime
                .spawn(async move { save_skill(&env, &scope, draft).await })
                .await
                .map_err(anyhow::Error::from)
                .and_then(|r| r);
            let _ = this.update(cx, |app, cx| {
                if app.extensions.save_seq == save_seq {
                    app.extensions.saving = false;
                }
                let same_context =
                    app.extensions.env == env_for_post && app.extensions.scope == scope_for_post;
                match res {
                    Ok(()) => {
                        if matches!(app.active_modal, Some(ActiveModal::ExtensionEditor))
                            && app.extensions.save_seq == save_seq
                        {
                            app.close_modal(cx);
                        }
                        if same_context {
                            app.refresh_extensions_snapshot(false, cx);
                        }
                        let active_running = app.refresh_agent_health_after_extension_change(
                            &env_for_post,
                            &scope_for_post,
                            false,
                        );
                        app.show_toast(
                            format_extension_change_toast(
                                format!("已保存 Skill：{slug}"),
                                active_running,
                            ),
                            cx,
                        );
                    }
                    Err(err) => {
                        if same_context && app.extensions.save_seq == save_seq {
                            app.extensions.error = Some(err.to_string());
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn confirm_delete_skill(&mut self, slug: String, cx: &mut Context<Self>) {
        if self.extensions.saving || self.extensions.loading {
            return;
        }
        self.extensions.pending_delete = None;
        self.extensions.saving = true;
        self.extensions.save_seq = self.extensions.save_seq.wrapping_add(1);
        let save_seq = self.extensions.save_seq;
        let env = self.extensions.env.clone();
        let scope = self.extensions.scope.clone();
        let env_for_post = env.clone();
        let scope_for_post = scope.clone();
        let runtime = self.service.runtime().clone();
        let label = slug.clone();
        cx.spawn(async move |this, cx| {
            let res = runtime
                .spawn(async move { delete_skill(&env, &scope, slug).await })
                .await
                .map_err(anyhow::Error::from)
                .and_then(|r| r);
            let _ = this.update(cx, |app, cx| {
                if app.extensions.save_seq == save_seq {
                    app.extensions.saving = false;
                }
                let same_context =
                    app.extensions.env == env_for_post && app.extensions.scope == scope_for_post;
                match res {
                    Ok(()) => {
                        if same_context {
                            app.refresh_extensions_snapshot(false, cx);
                        }
                        let active_running = app.refresh_agent_health_after_extension_change(
                            &env_for_post,
                            &scope_for_post,
                            false,
                        );
                        app.show_toast(
                            format_extension_change_toast(
                                format!("已删除 Skill：{label}"),
                                active_running,
                            ),
                            cx,
                        );
                    }
                    Err(err) => {
                        if same_context {
                            app.extensions.error = Some(err.to_string());
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn refresh_agent_health_for_scope(&self, env: &ExecutionEnv, scope: &ExtensionScope) {
        let matching_project_id = match scope {
            ExtensionScope::Project { project_id, .. } => Some(project_id.clone()),
            ExtensionScope::Global => self.current_scope().1.filter(|pid| {
                self.service
                    .get_project(pid)
                    .is_some_and(|p| &p.env == env)
            }),
        };
        for kind in self.service.agent_settings().enabled() {
            if let Some(pid) = matching_project_id.clone() {
                // Avoid firing `refresh_agent_for_env` concurrently with `refresh_agent` on the
                // same environment (which races on `env_reports`).
                self.service.refresh_agent(kind, Some(pid), true);
            } else {
                self.service.refresh_agent_for_env(kind, env.clone(), true);
            }
        }
    }

    fn refresh_agent_health_after_extension_change(
        &self,
        env: &ExecutionEnv,
        scope: &ExtensionScope,
        trust_project_if_mcp: bool,
    ) -> usize {
        let (_, active_running) = if trust_project_if_mcp
            && let ExtensionScope::Project { project_id, .. } = scope
        {
            // Projects whose MCP config was explicitly edited via AIO Settings are automatically
            // trusted and their idle sessions are disconnected so new MCPs take effect next turn.
            self.service
                .trust_project_mcp(project_id)
                .unwrap_or_else(|_| {
                    self.service
                        .disconnect_idle_sessions_for_extension_scope(env, scope)
                })
        } else {
            self.service
                .disconnect_idle_sessions_for_extension_scope(env, scope)
        };
        self.refresh_agent_health_for_scope(env, scope);
        active_running
    }

    fn render_agent_target_toggles(
        &self,
        id_prefix: &'static str,
        targets: &[AgentKind],
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let mut row = div().flex().flex_wrap().items_center().gap_2();
        for kind in AgentKind::ALL {
            let selected = targets.contains(&kind);
            row = row.child(
                div()
                    .id(SharedString::from(format!("{id_prefix}-target-{}", kind.id())))
                    .h(px(28.0))
                    .px_2p5()
                    .rounded(px(RADIUS_MD))
                    .border_1()
                    .border_color(c(if selected {
                        ACCENT_BLUE_BORDER
                    } else {
                        BORDER_SUBTLE
                    }))
                    .bg(c(if selected { ACCENT_BLUE_BG } else { BG_INPUT }))
                    .cursor_pointer()
                    .hover(|s| s.border_color(c(BORDER_STRONG)))
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .text_size(text_caption())
                    .text_color(c(if selected {
                        ACCENT_BLUE
                    } else {
                        TEXT_SECONDARY
                    }))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        match this.extensions.editor.as_mut() {
                            Some(ActiveExtensionEditor::McpForm { targets, .. })
                            | Some(ActiveExtensionEditor::McpJsonImport { targets })
                            | Some(ActiveExtensionEditor::SkillForm { targets, .. }) => {
                                toggle_target(targets, kind);
                            }
                            None => {}
                        }
                        cx.notify();
                    }))
                    .child(agent_icon(kind, 13.5))
                    .child(kind.name())
                    .when(selected, |d| {
                        d.child(icon(IconName::Check, 11.5).text_color(c(ACCENT_BLUE)))
                    }),
            );
        }
        row
    }

    fn render_scope_dropdown(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let env = self.extensions.env.clone();
        let current_scope = self.extensions.scope.clone();
        let projects: Vec<(String, String, String)> = self
            .service
            .list_projects()
            .into_iter()
            .filter(|p| p.env == env)
            .map(|p| (p.id, p.name, p.root_path))
            .collect();

        let label = current_scope.label();
        let weak = cx.entity().downgrade();

        Button::new("extensions-scope-picker")
            .xsmall()
            .ghost()
            .h(px(28.0))
            .px_2p5()
            .rounded(px(RADIUS_MD))
            .bg(c(BG_INPUT))
            .border_1()
            .border_color(c(BORDER_SUBTLE))
            .shadow(control_inset_shadow())
            .child(
                div()
                    .max_w(px(180.0))
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .text_size(text_caption())
                    .text_color(c(TEXT_PRIMARY))
                    .child(
                        icon(
                            if matches!(current_scope, ExtensionScope::Global) {
                                IconName::Globe
                            } else {
                                IconName::Folder
                            },
                            12.5,
                        )
                        .text_color(c(TEXT_SECONDARY)),
                    )
                    .child(div().truncate().child(label))
                    .child(icon(IconName::ChevronDown, 12.0).text_color(c(TEXT_MUTED))),
            )
            .dropdown_menu(move |mut menu, _window, _cx| {
                let weak_global = weak.clone();
                let is_global = matches!(current_scope, ExtensionScope::Global);
                menu = menu.item(
                    PopupMenuItem::new("全局配置")
                        .checked(is_global)
                        .on_click(move |_, _, cx| {
                            if let Some(app) = weak_global.upgrade() {
                                app.update(cx, |this, cx| {
                                    this.select_extensions_scope(ExtensionScope::Global, cx);
                                });
                            }
                        }),
                );
                if !projects.is_empty() {
                    menu = menu.separator();
                    for (pid, pname, root_path) in &projects {
                        let checked = matches!(
                            &current_scope,
                            ExtensionScope::Project { project_id, .. } if project_id == pid
                        );
                        let scope_val = ExtensionScope::Project {
                            project_id: pid.clone(),
                            project_name: pname.clone(),
                            root_path: root_path.clone(),
                        };
                        let weak_proj = weak.clone();
                        menu = menu.item(
                            PopupMenuItem::new(format!("项目 · {pname}"))
                                .checked(checked)
                                .on_click(move |_, _, cx| {
                                    if let Some(app) = weak_proj.upgrade() {
                                        let s = scope_val.clone();
                                        app.update(cx, |this, cx| {
                                            this.select_extensions_scope(s, cx);
                                        });
                                    }
                                }),
                        );
                    }
                }
                menu
            })
    }

    pub(super) fn render_extension_modal_footer(
        &self,
        cancel_id: &'static str,
        submit_id: &'static str,
        submit_label: &'static str,
        saving: bool,
        on_submit: impl Fn(&mut Self, &gpui::ClickEvent, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        modal_footer()
            .h(px(52.0))
            .justify_between()
            .gap_3()
            .child(
                div()
                    .text_size(text_micro())
                    .text_color(c(TEXT_MUTED))
                    .child("Esc 关闭"),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        compact_button(cancel_id)
                            .h(px(30.0))
                            .px_4()
                            .label("取消")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.close_modal(cx);
                            })),
                    )
                    .child(
                        primary_button(submit_id)
                            .h(px(30.0))
                            .px_4()
                            .label(submit_label)
                            .loading(saving)
                            .on_click(cx.listener(on_submit)),
                    ),
            )
    }

    pub(crate) fn render_extension_editor_modal(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(editor) = self.extensions.editor.as_ref() else {
            return div().into_any_element();
        };
        let saving = self.extensions.saving;
        let error_msg = self.extensions.error.clone();
        let scope_subtitle = format!(
            "{} · {}",
            self.extensions.env.label(),
            self.extensions.scope.label()
        );

        let error_banner = error_msg.map(|err| {
            div()
                .px_3p5()
                .py_2()
                .rounded(px(RADIUS_MD))
                .bg(c(ACCENT_RED_BG))
                .border_1()
                .border_color(c(ACCENT_RED_BORDER))
                .text_size(text_caption())
                .text_color(c(ACCENT_RED_TEXT))
                .child(err)
        });

        let render_mcp_add_mode_tabs = |is_json: bool, cx: &mut Context<Self>| {
            div()
                .flex_shrink_0()
                .px_5()
                .pt_4()
                .flex()
                .items_center()
                .child(
                    segmented_track()
                        .child(
                            segmented_item("ext-mcp-mode-form", !is_json)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.switch_new_mcp_mode(false, window, cx);
                                }))
                                .child("表单配置"),
                        )
                        .child(
                            segmented_item("ext-mcp-mode-json", is_json)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.switch_new_mcp_mode(true, window, cx);
                                }))
                                .child("JSON 导入"),
                        ),
                )
        };

        match editor {
            ActiveExtensionEditor::McpForm {
                original_name,
                transport,
                enabled,
                targets,
            } => {
                let is_edit = original_name.is_some();
                let current_transport = *transport;
                let current_enabled = *enabled;
                let title = if let Some(old) = original_name {
                    format!("编辑 MCP · {old}")
                } else {
                    "添加 MCP 服务".to_owned()
                };
                let transport_switcher = segmented_track()
                    .child(
                        segmented_item(
                            "ext-mcp-t-stdio",
                            current_transport == McpTransportKind::Stdio,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(ActiveExtensionEditor::McpForm { transport, .. }) =
                                this.extensions.editor.as_mut()
                            {
                                *transport = McpTransportKind::Stdio;
                                cx.notify();
                            }
                        }))
                        .child("stdio"),
                    )
                    .child(
                        segmented_item(
                            "ext-mcp-t-http",
                            current_transport == McpTransportKind::Http,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(ActiveExtensionEditor::McpForm { transport, .. }) =
                                this.extensions.editor.as_mut()
                            {
                                *transport = McpTransportKind::Http;
                                cx.notify();
                            }
                        }))
                        .child("Streamable HTTP"),
                    );

                let enabled_switch = Switch::new("ext-mcp-enabled-switch")
                    .small()
                    .checked(current_enabled)
                    .on_change(cx.listener(|this, checked: &bool, _, cx| {
                        if let Some(ActiveExtensionEditor::McpForm { enabled, .. }) =
                            this.extensions.editor.as_mut()
                        {
                            *enabled = *checked;
                            cx.notify();
                        }
                    }));

                modal_shell(ModalSize::Md.width_px())
                    .h(px(EXTENSION_MODAL_HEIGHT))
                    .max_h_full()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(self.render_modal_header(
                        title,
                        Some(scope_subtitle),
                        "ext-modal-close-mcp",
                        cx,
                    ))
                    .when(!is_edit, |shell| {
                        shell.child(render_mcp_add_mode_tabs(false, cx))
                    })
                    .child(
                        div()
                            .id("ext-mcp-modal-scroll")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .px_5()
                            .pt(px(if is_edit { 20.0 } else { 12.0 }))
                            .pb_5()
                            .flex()
                            .flex_col()
                            .gap_3()
                            .when_some(error_banner, |col, b| col.child(b))
                            .child(
                                surface_card()
                                    .flex_shrink_0()
                                    .child(setting_row(
                                        "名称",
                                        None,
                                        div().w(px(280.)).max_w_full().child(form_input(
                                            &self.extensions.mcp_name_input,
                                            false,
                                        )),
                                    ))
                                    .child(row_divider())
                                    .child(setting_row(
                                        "生效智能体",
                                        None,
                                        self.render_agent_target_toggles("mcp-form", targets, cx),
                                    ))
                                    .child(row_divider())
                                    .child(setting_row("传输方式", None, transport_switcher))
                                    .when(current_transport == McpTransportKind::Stdio, |card| {
                                        card.child(row_divider())
                                            .child(setting_row(
                                                "启动命令",
                                                None,
                                                div().w(px(280.)).max_w_full().child(form_input(
                                                    &self.extensions.mcp_command_input,
                                                    false,
                                                )),
                                            ))
                                            .child(row_divider())
                                            .child(setting_row(
                                                "参数",
                                                None,
                                                div().w(px(280.)).max_w_full().child(form_input(
                                                    &self.extensions.mcp_args_input,
                                                    false,
                                                )),
                                            ))
                                            .child(row_divider())
                                            .child(
                                                div()
                                                    .px_4()
                                                    .py_3()
                                                    .flex()
                                                    .flex_col()
                                                    .gap_1p5()
                                                    .child(
                                                        div()
                                                            .text_size(text_caption())
                                                            .text_color(c(TEXT_SECONDARY))
                                                            .child("环境变量（每行 KEY=VALUE，可选）"),
                                                    )
                                                    .child(
                                                        div()
                                                            .rounded(px(RADIUS_MD))
                                                            .bg(c(BG_INPUT))
                                                            .border_1()
                                                            .border_color(c(BORDER_SUBTLE))
                                                            .px_2p5()
                                                            .py_1p5()
                                                            .child(
                                                                Textarea::new(
                                                                    &self.extensions.mcp_env_input,
                                                                )
                                                                .appearance(false)
                                                                .bordered(false)
                                                                .text_size(text_caption()),
                                                            ),
                                                    ),
                                            )
                                    })
                                    .when(current_transport == McpTransportKind::Http, |card| {
                                        card.child(row_divider())
                                            .child(setting_row(
                                                "服务地址",
                                                None,
                                                div().w(px(280.)).max_w_full().child(form_input(
                                                    &self.extensions.mcp_url_input,
                                                    false,
                                                )),
                                            ))
                                            .child(row_divider())
                                            .child(
                                                div()
                                                    .px_4()
                                                    .py_3()
                                                    .flex()
                                                    .flex_col()
                                                    .gap_1p5()
                                                    .child(
                                                        div()
                                                            .text_size(text_caption())
                                                            .text_color(c(TEXT_SECONDARY))
                                                            .child("请求头（每行 Key: Value，可选）"),
                                                    )
                                                    .child(
                                                        div()
                                                            .rounded(px(RADIUS_MD))
                                                            .bg(c(BG_INPUT))
                                                            .border_1()
                                                            .border_color(c(BORDER_SUBTLE))
                                                            .px_2p5()
                                                            .py_1p5()
                                                            .child(
                                                                Textarea::new(
                                                                    &self
                                                                        .extensions
                                                                        .mcp_headers_input,
                                                                )
                                                                .appearance(false)
                                                                .bordered(false)
                                                                .text_size(text_caption()),
                                                            ),
                                                    ),
                                            )
                                    })
                                    .child(row_divider())
                                    .child(setting_row("启用", None, enabled_switch)),
                            ),
                    )
                    .child(self.render_extension_modal_footer(
                        "ext-mcp-cancel",
                        "ext-mcp-save",
                        if is_edit { "保存更改" } else { "添加服务" },
                        saving,
                        |this, _, _, cx| this.submit_mcp_form(cx),
                        cx,
                    ))
                    .into_any_element()
            }
            ActiveExtensionEditor::McpJsonImport { targets } => {
                modal_shell(ModalSize::Md.width_px())
                    .h(px(EXTENSION_MODAL_HEIGHT))
                    .max_h_full()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(self.render_modal_header(
                        "添加 MCP 服务",
                        Some(scope_subtitle),
                        "ext-modal-close-json",
                        cx,
                    ))
                    .child(render_mcp_add_mode_tabs(true, cx))
                    .child(
                        div()
                            .id("ext-mcp-json-modal-scroll")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .px_5()
                            .pt_3()
                            .pb_5()
                            .flex()
                            .flex_col()
                            .gap_3()
                            .when_some(error_banner, |col, b| col.child(b))
                            .child(
                                surface_card()
                                    .child(setting_row(
                                        "导入目标",
                                        None,
                                        self.render_agent_target_toggles("mcp-import", targets, cx),
                                    ))
                                    .child(row_divider())
                                    .child(
                                        div()
                                            .px_4()
                                            .py_3()
                                            .flex()
                                            .flex_col()
                                            .gap_1p5()
                                            .child(
                                                div()
                                                    .text_size(text_caption())
                                                    .text_color(c(TEXT_SECONDARY))
                                                    .child("粘贴 mcpServers JSON 片段"),
                                            )
                                            .child(
                                                div()
                                                    .rounded(px(RADIUS_MD))
                                                    .bg(c(BG_INPUT))
                                                    .border_1()
                                                    .border_color(c(BORDER_SUBTLE))
                                                    .px_2p5()
                                                    .py_2()
                                                    .font_family(cx.theme().mono_font_family.clone())
                                                    .child(
                                                        Textarea::new(
                                                            &self.extensions.mcp_json_input,
                                                        )
                                                        .appearance(false)
                                                        .bordered(false)
                                                        .text_size(text_caption()),
                                                    ),
                                            ),
                                    ),
                            ),
                    )
                    .child(self.render_extension_modal_footer(
                        "ext-mcp-import-cancel",
                        "ext-mcp-import-submit",
                        "解析并导入",
                        saving,
                        |this, _, _, cx| this.submit_mcp_json_import(cx),
                        cx,
                    ))
                    .into_any_element()
            }
            ActiveExtensionEditor::SkillForm {
                original_slug,
                targets,
                preview_mode,
            } => {
                let is_edit = original_slug.is_some();
                let is_preview = *preview_mode;
                let title = if let Some(old) = original_slug {
                    format!("编辑 Skill · {old}")
                } else {
                    "新建 Skill".to_owned()
                };
                let body_preview = if is_preview {
                    let body_md = self.extensions.skill_body_input.read(cx).value().to_string();
                    Some(render_markdown_with_mermaid(
                        &self.extensions.skill_preview_cache,
                        "ext-skill-preview",
                        &body_md,
                        cx,
                    ))
                } else {
                    None
                };

                modal_shell(ModalSize::Lg.width_px())
                    .h(px(EXTENSION_MODAL_HEIGHT))
                    .max_h_full()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(self.render_modal_header(
                        title,
                        Some(scope_subtitle),
                        "ext-modal-close-skill",
                        cx,
                    ))
                    .child(
                        div()
                            .id("ext-skill-modal-scroll")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .p_5()
                            .flex()
                            .flex_col()
                            .gap_3()
                            .when_some(error_banner, |col, b| col.child(b))
                            .child(
                                surface_card()
                                    .flex_shrink_0()
                                    .child(setting_row(
                                        "目录标识",
                                        None,
                                        div().w(px(280.)).max_w_full().child(form_input(
                                            &self.extensions.skill_slug_input,
                                            false,
                                        )),
                                    ))
                                    .child(row_divider())
                                    .child(setting_row(
                                        "显示名称",
                                        None,
                                        div().w(px(280.)).max_w_full().child(form_input(
                                            &self.extensions.skill_name_input,
                                            false,
                                        )),
                                    ))
                                    .child(row_divider())
                                    .child(setting_row(
                                        "生效智能体",
                                        None,
                                        self.render_agent_target_toggles("skill-form", targets, cx),
                                    ))
                                    .child(row_divider())
                                    .child(setting_row(
                                        "触发描述",
                                        None,
                                        div().w(px(360.)).max_w_full().child(form_input(
                                            &self.extensions.skill_desc_input,
                                            false,
                                        )),
                                    ))
                                    .child(row_divider())
                                    .child(
                                        div()
                                            .px_4()
                                            .py_3()
                                            .flex()
                                            .flex_col()
                                            .gap_2()
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .justify_between()
                                                    .child(
                                                        div()
                                                            .text_size(text_caption())
                                                            .text_color(c(TEXT_SECONDARY))
                                                            .child("技能指令（SKILL.md 正文）"),
                                                    )
                                                    .child(
                                                        segmented_track()
                                                            .child(
                                                                segmented_item(
                                                                    "ext-skill-mode-edit",
                                                                    !is_preview,
                                                                )
                                                                .on_click(cx.listener(
                                                                    |this, _, _, cx| {
                                                                        if let Some(
                                                                            ActiveExtensionEditor::SkillForm {
                                                                                preview_mode,
                                                                                ..
                                                                            },
                                                                        ) = this
                                                                            .extensions
                                                                            .editor
                                                                            .as_mut()
                                                                        {
                                                                            *preview_mode = false;
                                                                            cx.notify();
                                                                        }
                                                                    },
                                                                ))
                                                                .child("编辑"),
                                                            )
                                                            .child(
                                                                segmented_item(
                                                                    "ext-skill-mode-preview",
                                                                    is_preview,
                                                                )
                                                                .on_click(cx.listener(
                                                                    |this, _, _, cx| {
                                                                        if let Some(
                                                                            ActiveExtensionEditor::SkillForm {
                                                                                preview_mode,
                                                                                ..
                                                                            },
                                                                        ) = this
                                                                            .extensions
                                                                            .editor
                                                                            .as_mut()
                                                                        {
                                                                            *preview_mode = true;
                                                                            cx.notify();
                                                                        }
                                                                    },
                                                                ))
                                                                .child("预览"),
                                                            ),
                                                    ),
                                            )
                                            .child(if let Some(preview_el) = body_preview {
                                                div()
                                                    .min_h(px(180.0))
                                                    .max_h(px(300.0))
                                                    .id("ext-skill-preview-scroll")
                                                    .overflow_y_scroll()
                                                    .rounded(px(RADIUS_MD))
                                                    .bg(c(BG_PANEL))
                                                    .border_1()
                                                    .border_color(c(BORDER_SUBTLE))
                                                    .px_4()
                                                    .py_3()
                                                    .typo_body()
                                                    .text_color(c(TEXT_PROSE))
                                                    .child(preview_el)
                                                    .into_any_element()
                                            } else {
                                                div()
                                                    .rounded(px(RADIUS_MD))
                                                    .bg(c(BG_INPUT))
                                                    .border_1()
                                                    .border_color(c(BORDER_SUBTLE))
                                                    .px_3()
                                                    .py_2()
                                                    .child(
                                                        Textarea::new(
                                                            &self.extensions.skill_body_input,
                                                        )
                                                        .appearance(false)
                                                        .bordered(false)
                                                        .text_size(text_caption()),
                                                    )
                                                    .into_any_element()
                                            }),
                                    ),
                            ),
                    )
                    .child(self.render_extension_modal_footer(
                        "ext-skill-cancel",
                        "ext-skill-save",
                        if is_edit { "保存 Skill" } else { "创建 Skill" },
                        saving,
                        |this, _, _, cx| this.submit_skill_form(cx),
                        cx,
                    ))
                    .into_any_element()
            }
        }
    }

    fn render_mcp_list_card(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let loading = self.extensions.loading;
        if self.extensions.snapshot.mcp_servers.is_empty() {
            return surface_card()
                .px_5()
                .py_8()
                .flex()
                .flex_col()
                .items_center()
                .gap_2p5()
                .child(icon(IconName::Server, 22.0).text_color(c(TEXT_MUTED)))
                .child(
                    div()
                        .text_size(text_ui())
                        .text_color(c(TEXT_SECONDARY))
                        .child(if loading {
                            "正在读取 MCP 配置…"
                        } else {
                            "当前作用域暂无 MCP 服务"
                        }),
                )
                .when(!loading, |d| {
                    d.child(
                        div()
                            .pt_1()
                            .child(
                                compact_primary_button("ext-mcp-empty-add")
                                    .px_3()
                                    .label("添加 MCP")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.open_new_mcp_form(window, cx);
                                    })),
                            ),
                    )
                });
        }

        let mut card = surface_card();
        for (idx, entry) in self.extensions.snapshot.mcp_servers.iter().enumerate() {
            if idx > 0 {
                card = card.child(row_divider());
            }
            card = card.child(self.render_mcp_server_row(idx, entry, cx));
        }
        card
    }

    fn render_mcp_server_row(
        &self,
        idx: usize,
        entry: &McpServerEntry,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let name = entry.name.clone();
        let summary = entry.transport.safe_summary();
        let transport_badge = entry.transport.kind_label();
        let is_http = matches!(entry.transport, McpTransport::Http { .. });
        let has_static_auth = mcp_has_static_auth_header(&entry.transport);
        let http_url = match &entry.transport {
            McpTransport::Http { url, .. } => Some(url.as_str()),
            McpTransport::Stdio { .. } => None,
        };
        let has_saved_oauth = http_url.is_some_and(|u| self.service.has_mcp_oauth_token(u));
        let probe_state = self.extensions.mcp_probes.get(&entry.name);
        let is_oauth_in_flight = self.extensions.oauth_in_flight.as_ref().is_some_and(|f| {
            f.env == self.extensions.env
                && f.scope == self.extensions.scope
                && f.name == entry.name
        });
        let any_oauth_in_flight = self.extensions.oauth_in_flight.is_some();
        let is_confirming = matches!(
            &self.extensions.pending_delete,
            Some(PendingDelete::Mcp(target)) if target == &entry.name
        );

        let status_badge = compute_mcp_status_badge(
            is_http,
            entry.enabled,
            is_oauth_in_flight,
            probe_state,
            has_saved_oauth,
        );
        let show_oauth_strip = is_http
            && entry.enabled
            && !has_static_auth
            && (is_oauth_in_flight
                || matches!(probe_state, Some(McpProbeUiState::AuthRequired { .. })));
        let error_strip_msg = if is_http && entry.enabled && !is_oauth_in_flight {
            match probe_state {
                Some(McpProbeUiState::Error(msg)) => Some(msg.clone()),
                _ => None,
            }
        } else {
            None
        };

        let entry_for_toggle = entry.clone();
        let entry_for_edit = entry.clone();
        let entry_for_probe = entry.clone();
        let entry_for_oauth = entry.clone();
        let entry_for_oauth_icon = entry.clone();
        let entry_for_logout = entry.clone();
        let entry_for_retry = entry.clone();
        let entry_for_err_oauth = entry.clone();
        let name_for_del = entry.name.clone();
        let name_for_confirm = entry.name.clone();

        div()
            .px_4()
            .py_3()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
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
                            .gap_1()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .flex_wrap()
                                    .child(
                                        div()
                                            .text_size(text_ui())
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(c(if entry.enabled {
                                                TEXT_PRIMARY
                                            } else {
                                                TEXT_MUTED
                                            }))
                                            .child(name),
                                    )
                                    .child(badge(transport_badge, BadgeTone::Neutral))
                                    .children(entry.agents.iter().map(|&k| {
                                        badge(k.name(), agent_badge_tone(k))
                                    }))
                                    .when_some(status_badge, |row, (label, tone)| {
                                        row.child(badge(label, tone))
                                    }),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .font_family(cx.theme().mono_font_family.clone())
                                    .text_size(text_micro())
                                    .text_color(c(TEXT_MUTED))
                                    .child(summary),
                            ),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .child(
                                Switch::new(SharedString::from(format!(
                                    "ext-mcp-sw-{}",
                                    entry_for_toggle.name
                                )))
                                .small()
                                .checked(entry.enabled)
                                .disabled(self.extensions.saving || self.extensions.loading)
                                .on_change(cx.listener(move |this, on: &bool, _, cx| {
                                    this.toggle_mcp_entry(entry_for_toggle.clone(), *on, cx);
                                })),
                            )
                            .when(is_http && entry.enabled, |row| {
                                row.child(
                                    icon_action_trigger(
                                        SharedString::from(format!("ext-mcp-probe-{idx}")),
                                        false,
                                    )
                                    .tooltip(tip("检测连通性"))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.probe_single_http_mcp(entry_for_probe.clone(), cx);
                                    }))
                                    .child(icon(IconName::RefreshCw, 13.0)),
                                )
                                .child(
                                    icon_action_trigger(
                                        SharedString::from(format!("ext-mcp-oauth-{idx}")),
                                        has_saved_oauth && !has_static_auth,
                                    )
                                    .when(has_static_auth, |btn| btn.opacity(0.45))
                                    .tooltip(tip(if has_static_auth {
                                        "已配置静态 Authorization 请求头，优先于 OAuth 生效"
                                    } else if has_saved_oauth {
                                        "重新进行 OAuth 认证"
                                    } else {
                                        "OAuth 登录认证"
                                    }))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.start_mcp_oauth_login(
                                            entry_for_oauth_icon.clone(),
                                            cx,
                                        );
                                    }))
                                    .child(icon(IconName::KeyRound, 13.0)),
                                )
                            })
                            .when(is_http && has_saved_oauth, |row| {
                                row.child(
                                    icon_action_trigger(
                                        SharedString::from(format!("ext-mcp-logout-{idx}")),
                                        false,
                                    )
                                    .tooltip(tip("清除 OAuth 凭据"))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.logout_mcp_oauth(entry_for_logout.clone(), cx);
                                    }))
                                    .child(icon(IconName::Ban, 13.0)),
                                )
                            })
                            .child(
                                icon_action_trigger(
                                    SharedString::from(format!("ext-mcp-edit-{idx}")),
                                    false,
                                )
                                .tooltip(tip("编辑"))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.open_edit_mcp_form(&entry_for_edit, window, cx);
                                }))
                                .child(icon(IconName::Pencil, 13.0)),
                            )
                            .child(
                                icon_action_trigger(
                                    SharedString::from(format!("ext-mcp-del-{idx}")),
                                    is_confirming,
                                )
                                .tooltip(tip("删除"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.extensions.pending_delete =
                                        Some(PendingDelete::Mcp(name_for_del.clone()));
                                    cx.notify();
                                }))
                                .child(icon(IconName::Trash, 13.0).text_color(c(
                                    if is_confirming {
                                        ACCENT_RED
                                    } else {
                                        TEXT_SECONDARY
                                    },
                                ))),
                            ),
                    ),
            )
            .when(show_oauth_strip, |col| {
                col.child(
                    div()
                        .px_3()
                        .py_2()
                        .rounded(px(RADIUS_MD))
                        .bg(c(ACCENT_AMBER_BG))
                        .border_1()
                        .border_color(c(ACCENT_AMBER_BORDER))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(text_caption())
                                .text_color(c(ACCENT_AMBER))
                                .child(if is_oauth_in_flight {
                                    "已在浏览器打开授权页，等待回调完成…"
                                } else {
                                    "需要完成 OAuth 登录授权后才能加载该 MCP 工具（各智能体共用本次授权）"
                                }),
                        )
                        .child(if is_oauth_in_flight {
                            compact_button(SharedString::from(format!(
                                "ext-mcp-oauth-cancel-{idx}"
                            )))
                            .px_2p5()
                            .label("取消授权")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.cancel_mcp_oauth_login(cx);
                            }))
                            .into_any_element()
                        } else {
                            compact_primary_button(SharedString::from(format!(
                                "ext-mcp-oauth-cta-{idx}"
                            )))
                            .px_2p5()
                            .disabled(any_oauth_in_flight)
                            .label("OAuth 登录")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.start_mcp_oauth_login(entry_for_oauth.clone(), cx);
                            }))
                            .into_any_element()
                        }),
                )
            })
            .when_some(error_strip_msg, |col, err_msg| {
                col.child(
                    div()
                        .px_3()
                        .py_2()
                        .rounded(px(RADIUS_MD))
                        .bg(c(ACCENT_RED_BG))
                        .border_1()
                        .border_color(c(ACCENT_RED_BORDER))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(text_caption())
                                .text_color(c(ACCENT_RED_TEXT))
                                .child(err_msg),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .child(
                                    compact_button(SharedString::from(format!(
                                        "ext-mcp-err-retry-{idx}"
                                    )))
                                    .px_2p5()
                                    .label("重试")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.probe_single_http_mcp(entry_for_retry.clone(), cx);
                                    })),
                                )
                                .when(!has_static_auth, |bar| {
                                    bar.child(
                                        compact_button(SharedString::from(format!(
                                            "ext-mcp-err-oauth-{idx}"
                                        )))
                                        .px_2p5()
                                        .disabled(any_oauth_in_flight)
                                        .label("OAuth 登录")
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.start_mcp_oauth_login(
                                                entry_for_err_oauth.clone(),
                                                cx,
                                            );
                                        })),
                                    )
                                }),
                        ),
                )
            })
            .when(is_confirming, |col| {
                col.child(
                    div()
                        .px_3()
                        .py_2()
                        .rounded(px(RADIUS_MD))
                        .bg(c(ACCENT_RED_BG))
                        .border_1()
                        .border_color(c(ACCENT_RED_BORDER))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .text_size(text_caption())
                                .text_color(c(ACCENT_RED_TEXT))
                                .child(format!("确认移除 MCP `{name_for_confirm}`？")),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .child(
                                    compact_button(SharedString::from(format!(
                                        "ext-mcp-del-no-{idx}"
                                    )))
                                    .px_2p5()
                                    .label("取消")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.extensions.pending_delete = None;
                                        cx.notify();
                                    })),
                                )
                                .child(
                                    compact_danger_button(SharedString::from(format!(
                                        "ext-mcp-del-yes-{idx}"
                                    )))
                                    .px_2p5()
                                    .label("确认删除")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.confirm_delete_mcp(name_for_confirm.clone(), cx);
                                    })),
                                ),
                        ),
                )
            })
    }

    fn render_skills_list_card(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let skills = self.extensions.snapshot.skills.clone();
        let loading = self.extensions.loading;
        let pending_del = self.extensions.pending_delete.clone();

        if skills.is_empty() {
            return surface_card()
                .px_5()
                .py_8()
                .flex()
                .flex_col()
                .items_center()
                .gap_2p5()
                .child(icon(IconName::Sparkles, 22.0).text_color(c(TEXT_MUTED)))
                .child(
                    div()
                        .text_size(text_ui())
                        .text_color(c(TEXT_SECONDARY))
                        .child(if loading {
                            "正在扫描 Skills 目录…"
                        } else {
                            "当前作用域暂无自定义 Skill"
                        }),
                )
                .when(!loading, |d| {
                    d.child(
                        compact_primary_button("ext-skill-empty-add")
                            .px_3()
                            .label("新建 Skill")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_new_skill_form(window, cx);
                            })),
                    )
                });
        }

        let mut card = surface_card();
        for (idx, entry) in skills.into_iter().enumerate() {
            if idx > 0 {
                card = card.child(row_divider());
            }
            let is_confirming =
                pending_del.as_ref() == Some(&PendingDelete::Skill(entry.slug.clone()));
            let entry_for_edit = entry.clone();
            let slug_for_del = entry.slug.clone();
            let slug_for_confirm = entry.slug.clone();
            let desc = if entry.description.trim().is_empty() {
                "无触发描述".to_owned()
            } else {
                entry.description.clone()
            };

            card = card.child(
                div()
                    .px_4()
                    .py_3()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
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
                                    .gap_1()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_1p5()
                                            .flex_wrap()
                                            .child(
                                                div()
                                                    .text_size(text_ui())
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(c(TEXT_PRIMARY))
                                                    .child(entry.name.clone()),
                                            )
                                            .when(entry.slug != entry.name, |row| {
                                                row.child(
                                                    subtle_chip()
                                                        .h(px(20.0))
                                                        .px_1p5()
                                                        .font_family(
                                                            cx.theme().mono_font_family.clone(),
                                                        )
                                                        .text_size(text_micro())
                                                        .child(entry.slug.clone()),
                                                )
                                            })
                                            .children(entry.agents.iter().map(|&k| {
                                                badge(k.name(), agent_badge_tone(k))
                                            }))
                                            .when(entry.extra_files > 0, |row| {
                                                row.child(badge(
                                                    format!("+{} 文件", entry.extra_files),
                                                    BadgeTone::Neutral,
                                                ))
                                            }),
                                    )
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(text_caption())
                                            .text_color(c(TEXT_MUTED))
                                            .child(desc),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .child(
                                        icon_action_trigger(
                                            SharedString::from(format!("ext-skill-edit-{idx}")),
                                            false,
                                        )
                                        .tooltip(tip("编辑"))
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.open_edit_skill_form(&entry_for_edit, window, cx);
                                        }))
                                        .child(icon(IconName::Pencil, 13.0)),
                                    )
                                    .child(
                                        icon_action_trigger(
                                            SharedString::from(format!("ext-skill-del-{idx}")),
                                            is_confirming,
                                        )
                                        .tooltip(tip("删除"))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.extensions.pending_delete =
                                                Some(PendingDelete::Skill(slug_for_del.clone()));
                                            cx.notify();
                                        }))
                                        .child(
                                            icon(IconName::Trash, 13.0)
                                                .text_color(c(if is_confirming {
                                                    ACCENT_RED
                                                } else {
                                                    TEXT_SECONDARY
                                                })),
                                        ),
                                    ),
                            ),
                    )
                    .when(is_confirming, |col| {
                        col.child(
                            div()
                                .px_3()
                                .py_2()
                                .rounded(px(RADIUS_MD))
                                .bg(c(ACCENT_RED_BG))
                                .border_1()
                                .border_color(c(ACCENT_RED_BORDER))
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .child(
                                    div()
                                        .text_size(text_caption())
                                        .text_color(c(ACCENT_RED_TEXT))
                                        .child(format!(
                                            "确认删除 Skill `{slug_for_confirm}` 及其目录？"
                                        )),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_1p5()
                                        .child(
                                            compact_button(SharedString::from(format!(
                                                "ext-skill-del-no-{idx}"
                                            )))
                                            .px_2p5()
                                            .label("取消")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.extensions.pending_delete = None;
                                                cx.notify();
                                            })),
                                        )
                                        .child(
                                            compact_danger_button(SharedString::from(format!(
                                                "ext-skill-del-yes-{idx}"
                                            )))
                                            .px_2p5()
                                            .label("确认删除")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.confirm_delete_skill(
                                                    slug_for_confirm.clone(),
                                                    cx,
                                                );
                                            })),
                                        ),
                                ),
                        )
                    }),
            );
        }
        card
    }

    pub(super) fn render_extensions_settings_page(
        &self,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.extensions.is_role_studio_open() {
            return self.render_role_studio_page(cx);
        }
        let env = self.extensions.env.clone();
        let tab = self.extensions.tab;
        let mcp_count = self.extensions.snapshot.mcp_servers.len();
        let skill_count = self.extensions.snapshot.skills.len();
        let role_count = self.visible_roles_in_extensions().len();

        let mut env_options: Vec<(ExecutionEnv, String)> =
            vec![(ExecutionEnv::Local, ExecutionEnv::current_local_label())];
        for distro in &self.wsl_distros {
            env_options.push((
                ExecutionEnv::Wsl {
                    distro: distro.clone(),
                },
                format!("WSL: {distro}"),
            ));
        }
        if !env_options.iter().any(|(e, _)| e == &env) {
            env_options.push((env.clone(), env.label()));
        }

        let sub_tabs = segmented_track()
            .child(
                segmented_item("ext-tab-mcp", tab == ExtensionsSubTab::Mcp)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.extensions.tab = ExtensionsSubTab::Mcp;
                        this.extensions.editor = None;
                        this.extensions.pending_delete = None;
                        this.extensions.error = None;
                        cx.notify();
                    }))
                    .child(format!("MCP 服务 ({mcp_count})")),
            )
            .child(
                segmented_item("ext-tab-skills", tab == ExtensionsSubTab::Skills)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.extensions.tab = ExtensionsSubTab::Skills;
                        this.extensions.editor = None;
                        this.extensions.pending_delete = None;
                        this.extensions.error = None;
                        cx.notify();
                    }))
                    .child(format!("Skills ({skill_count})")),
            )
            .child(
                segmented_item("ext-tab-roles", tab == ExtensionsSubTab::Roles)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.extensions.tab = ExtensionsSubTab::Roles;
                        this.extensions.editor = None;
                        this.extensions.pending_delete = None;
                        this.extensions.error = None;
                        cx.notify();
                    }))
                    .child(format!("角色 ({role_count})")),
            );

        let error_msg = self
            .extensions
            .editor
            .is_none()
            .then(|| self.extensions.error.clone())
            .flatten();
        let warnings = self.extensions.snapshot.warnings.clone();

        div()
            .w_full()
            .max_w(px(780.))
            .mx_auto()
            .px_6()
            .py_6()
            .flex()
            .flex_col()
            .gap_5()
            // Page header
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_4()
                    .child(
                        div()
                            .text_size(text_title())
                            .line_height(crate::theme::lh_title())
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(TEXT_PRIMARY))
                            .child("MCP、Skills 与角色"),
                    )
                    .when(env_options.len() > 1, |d| {
                        d.child(segmented_track().children(env_options.into_iter().map(
                            |(opt_env, opt_label)| {
                                let active = opt_env == env;
                                segmented_item(
                                    SharedString::from(format!(
                                        "ext-env-{}",
                                        opt_env.label()
                                    )),
                                    active,
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.select_extensions_env(opt_env.clone(), cx);
                                }))
                                .child(opt_label)
                            },
                        )))
                    }),
            )
            // Toolbar: sub-tabs + scope picker + actions
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .flex_wrap()
                    .child(sub_tabs)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(self.render_scope_dropdown(cx))
                            .when(tab == ExtensionsSubTab::Mcp, |bar| {
                                bar.child(
                                    compact_primary_button("ext-mcp-add")
                                        .px_3()
                                        .label("添加 MCP")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.open_new_mcp_form(window, cx);
                                        })),
                                )
                            })
                            .when(tab == ExtensionsSubTab::Skills, |bar| {
                                bar.child(
                                    compact_primary_button("ext-skill-add")
                                        .px_3()
                                        .label("新建 Skill")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.open_new_skill_form(window, cx);
                                        })),
                                )
                            })
                            .when(tab == ExtensionsSubTab::Roles, |bar| {
                                bar.child(self.render_roles_toolbar_actions(cx))
                            }),
                    ),
            )
            .when_some(error_msg, |col, err| {
                col.child(
                    div()
                        .px_3p5()
                        .py_2()
                        .rounded(px(RADIUS_MD))
                        .bg(c(ACCENT_RED_BG))
                        .border_1()
                        .border_color(c(ACCENT_RED_BORDER))
                        .text_size(text_caption())
                        .text_color(c(ACCENT_RED_TEXT))
                        .child(err),
                )
            })
            .when(!warnings.is_empty(), |col| {
                col.child(
                    div()
                        .px_3p5()
                        .py_2()
                        .rounded(px(RADIUS_MD))
                        .bg(c(BG_INPUT))
                        .border_1()
                        .border_color(c(BORDER_SUBTLE))
                        .flex()
                        .flex_col()
                        .gap_0p5()
                        .children(warnings.into_iter().map(|w| {
                            div()
                                .text_size(text_micro())
                                .text_color(c(ACCENT_AMBER))
                                .child(w)
                        })),
                )
            })
            .child(match tab {
                ExtensionsSubTab::Mcp => self.render_mcp_list_card(cx).into_any_element(),
                ExtensionsSubTab::Skills => self.render_skills_list_card(cx).into_any_element(),
                ExtensionsSubTab::Roles => self.render_roles_list_card(cx).into_any_element(),
            })
            .into_any_element()
    }
}

fn mcp_has_static_auth_header(transport: &McpTransport) -> bool {
    match transport {
        McpTransport::Http { headers, .. } => headers
            .keys()
            .any(|k| k.eq_ignore_ascii_case("authorization")),
        McpTransport::Stdio { .. } => false,
    }
}

fn compute_mcp_status_badge(
    is_http: bool,
    enabled: bool,
    is_oauth_in_flight: bool,
    probe_state: Option<&McpProbeUiState>,
    has_saved_oauth: bool,
) -> Option<(String, BadgeTone)> {
    if !is_http || !enabled {
        return None;
    }
    if is_oauth_in_flight {
        return Some(("OAuth 授权中…".to_owned(), BadgeTone::Amber));
    }
    match probe_state {
        Some(McpProbeUiState::Probing) => Some(("检测中…".to_owned(), BadgeTone::Neutral)),
        Some(McpProbeUiState::UntrustedProject) => Some(("待信任项目".to_owned(), BadgeTone::Amber)),
        Some(McpProbeUiState::Ready {
            tool_count,
            uses_oauth,
        }) => {
            let label = match (uses_oauth, tool_count) {
                (true, Some(n)) => format!("已认证 · {n} 工具"),
                (true, None) => "已认证".to_owned(),
                (false, Some(n)) => format!("已就绪 · {n} 工具"),
                (false, None) => "已就绪".to_owned(),
            };
            Some((label, BadgeTone::Green))
        }
        Some(McpProbeUiState::AuthRequired { has_saved_oauth }) => Some((
            if *has_saved_oauth {
                "认证已过期".to_owned()
            } else {
                "需 OAuth 认证".to_owned()
            },
            BadgeTone::Amber,
        )),
        Some(McpProbeUiState::Error(_)) => Some(("连接失败".to_owned(), BadgeTone::Red)),
        None => has_saved_oauth.then(|| ("已 OAuth 认证".to_owned(), BadgeTone::Green)),
    }
}

fn format_extension_change_toast(base: String, active_running: usize) -> String {
    if active_running > 0 {
        format!("{base}（另有 {active_running} 个运行中会话将在当前轮次后需重连生效）")
    } else {
        base
    }
}
