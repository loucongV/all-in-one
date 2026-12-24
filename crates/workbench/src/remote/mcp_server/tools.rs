use std::sync::Arc;

use aio_agent::AgentKind;
use aio_db::{DbKernel, DbPreset, RedisDeployMode, SqlWorkbenchStoreState};
use aio_platform::ssh::Host;
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};

use super::policy::{is_production_label, resolve_non_prod_secret};
use crate::models::{SessionStatus, SessionViewSnapshot};
use crate::remote::orchestrator::{
    InspectDetailLevel, build_l0_workspace_index, extract_session_content_for_bot,
};
use crate::service::{SwitchAgentOutcome, WorkbenchService};
use crate::vault::{VaultEntryKind, VaultEnv};
use crate::wiki::{
    create_raw_capture, ensure_wiki_layout, list_wiki_documents, read_wiki_document, search_wiki,
};

pub(crate) fn tool_definitions() -> Value {
    json!([
        {
            "name": "aio_list_workspaces",
            "description": "查看 AIO 中所有开发项目、活跃会话、运行状态与待审批列表（L0 全局总览）。",
            "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false }
        },
        {
            "name": "aio_inspect_session",
            "description": "读取指定开发会话的对话摘要（summary）、近期原文与工具报错（raw_recent）或最新完整回复（full_last_reply）。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session_id": { "type": "string", "description": "目标会话完整 ID" },
                    "detail_level": {
                        "type": "string",
                        "enum": ["summary", "raw_recent", "full_last_reply"],
                        "default": "summary"
                    }
                },
                "required": ["session_id"]
            }
        },
        {
            "name": "aio_dispatch_task",
            "description": "向已有开发项目会话派发或追问任务，并自动监听其回报与审批。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session_id": { "type": "string", "description": "目标会话完整 ID" },
                    "prompt": { "type": "string", "description": "发送给该会话执行的清晰指令" }
                },
                "required": ["session_id", "prompt"]
            }
        },
        {
            "name": "aio_create_session",
            "description": "在指定开发项目中新建一个 AI 会话，可选指定 CLI（agy/codex）、标题及首条任务指令。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "project_id": { "type": "string", "description": "目标项目完整 ID" },
                    "agent": { "type": "string", "enum": ["agy", "codex"], "description": "可选，指定使用的 CLI" },
                    "title": { "type": "string", "description": "可选，会话标题" },
                    "prompt": { "type": "string", "description": "可选，创建后立即派发的首条任务" }
                },
                "required": ["project_id"]
            }
        },
        {
            "name": "aio_check_diff",
            "description": "查看指定项目或会话 Worktree 的未提交 Git 变更文件列表。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "project_id": { "type": "string", "description": "可选，项目 ID" },
                    "session_id": { "type": "string", "description": "可选，会话 ID（优先使用其 Worktree 路径）" }
                }
            }
        },
        {
            "name": "aio_resolve_permission",
            "description": "放行或拒绝指定开发会话正在等待审批的工具权限请求。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session_id": { "type": "string", "description": "等待审批的会话 ID" },
                    "decision": { "type": "string", "description": "allow / deny 或 1 基选项序号" }
                },
                "required": ["session_id", "decision"]
            }
        },
        {
            "name": "aio_stop_session",
            "description": "中断指定开发会话当前正在执行的轮次。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session_id": { "type": "string", "description": "目标会话 ID" }
                },
                "required": ["session_id"]
            }
        },
        {
            "name": "aio_switch_agent",
            "description": "原地切换指定开发会话的底层 CLI（agy / codex），自动保留历史与工作区上下文。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session_id": { "type": "string", "description": "目标会话 ID" },
                    "agent": { "type": "string", "enum": ["agy", "codex"] }
                },
                "required": ["session_id", "agent"]
            }
        },
        {
            "name": "aio_wiki_list",
            "description": "列出 AIO 知识库（LLM Wiki）中的所有文档（wiki/、raw/、index.md），含标题、标签与摘要。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "section": { "type": "string", "enum": ["all", "wiki", "raw", "meta"], "default": "all" }
                }
            }
        },
        {
            "name": "aio_wiki_search",
            "description": "使用 AIO 知识库内置全文索引（FTS5/BM25 + 中文回退）检索相关文档片段。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "搜索关键词" },
                    "limit": { "type": "integer", "default": 10 }
                },
                "required": ["query"]
            }
        },
        {
            "name": "aio_wiki_read",
            "description": "读取指定知识库文档的完整 Markdown 原文与双向链接。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "rel_path": { "type": "string", "description": "文档相对路径，例如 wiki/architecture/auth.md 或 index.md" }
                },
                "required": ["rel_path"]
            }
        },
        {
            "name": "aio_wiki_save_raw",
            "description": "向知识库收件箱 raw/ 投递一篇新的原始 Markdown 素材（自动过明文密钥检测，不直接改 wiki/ 编译层）。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "title": { "type": "string", "description": "素材标题" },
                    "body": { "type": "string", "description": "Markdown 正文（严禁包含明文密码或密钥）" }
                },
                "required": ["title", "body"]
            }
        },
        {
            "name": "aio_vault_search",
            "description": "搜索 AIO 常用片段与凭据库：常用命令、笔记、链接返回完整内容；加密凭据默认仅返回脱敏元数据（不含密码）。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "可选，按标题/标签/内容过滤" },
                    "kind": { "type": "string", "enum": ["all", "secret", "command", "note", "link"], "default": "all" }
                }
            }
        },
        {
            "name": "aio_list_hosts_and_databases",
            "description": "列出已配置的 SSH 主机与数据库（SQL/Redis）连接元数据（名称、分组/标签、地址、端口、用户名、库名，不含明文密码）。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "可选，按名称/地址/标签过滤" }
                }
            }
        },
        {
            "name": "aio_get_secret",
            "description": "按需读取单个非生产环境的加密凭据、SSH 主机密码或数据库密码。生产环境（prod/生产/线上）会被安全策略硬拦截；严禁将返回的明文回发微信或写入磁盘文件。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "kind": { "type": "string", "enum": ["vault", "host", "database"] },
                    "id": { "type": "string", "description": "条目 ID（可先通过 aio_vault_search 或 aio_list_hosts_and_databases 获取）" }
                },
                "required": ["kind", "id"]
            }
        }
    ])
}

pub(super) async fn execute_mcp_tool(
    service: &Arc<WorkbenchService>,
    tool_name: &str,
    args: &Value,
) -> Result<String> {
    if let Some(res) = try_execute_workspace_tool(service, tool_name, args).await {
        return res;
    }
    if let Some(res) = try_execute_wiki_tool(service, tool_name, args) {
        return res;
    }
    if let Some(res) = try_execute_infra_tool(service, tool_name, args) {
        return res;
    }
    bail!("未知的 MCP 工具：{tool_name}")
}

async fn try_execute_workspace_tool(
    service: &Arc<WorkbenchService>,
    tool_name: &str,
    args: &Value,
) -> Option<Result<String>> {
    let res = match tool_name {
        "aio_list_workspaces" => {
            let projects = service.list_projects();
            let sessions: Vec<SessionViewSnapshot> = service
                .sessions
                .read()
                .expect("sessions lock")
                .values()
                .cloned()
                .collect();
            Ok(build_l0_workspace_index(&projects, &sessions, None, None))
        }
        "aio_inspect_session" => (|| {
            let sid = required_str(args, "session_id")?;
            let level = match args["detail_level"].as_str().unwrap_or("summary") {
                "raw_recent" => InspectDetailLevel::RawRecent,
                "full_last_reply" => InspectDetailLevel::FullLastReply,
                _ => InspectDetailLevel::Summary,
            };
            let snap = service
                .session_snapshot(sid)
                .with_context(|| format!("找不到会话：{sid}"))?;
            let proj_name = service
                .get_project(&snap.record.project_id)
                .map(|p| p.name)
                .unwrap_or_else(|| "项目".to_owned());
            let cached = service
                .repo
                .load_session_ref_summaries()
                .ok()
                .and_then(|map| map.get(sid).cloned());
            Ok(extract_session_content_for_bot(
                &snap,
                &proj_name,
                level,
                cached.as_ref(),
            ))
        })(),
        "aio_dispatch_task" => (|| {
            let sid = required_str(args, "session_id")?;
            let prompt = required_str(args, "prompt")?;
            let snap = service
                .session_snapshot(sid)
                .with_context(|| format!("找不到会话：{sid}"))?;
            let proj_name = service
                .get_project(&snap.record.project_id)
                .map(|p| p.name)
                .unwrap_or_else(|| "项目".to_owned());
            let outcome = service.dispatch_from_bot_to_session(sid.to_owned(), prompt.to_owned());
            Ok(format!(
                "已派发到「{proj_name} / {}」（状态：{outcome:?}）。执行完成或需要审批时将自动回报。",
                snap.record.title
            ))
        })(),
        "aio_create_session" => {
            async {
                let project_id = required_str(args, "project_id")?;
                let project = service
                    .get_project(project_id)
                    .with_context(|| format!("找不到项目：{project_id}"))?;
                let kind = args["agent"]
                    .as_str()
                    .and_then(AgentKind::from_id)
                    .unwrap_or_else(|| service.agent_settings().default);
                let title = args["title"]
                    .as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned);
                let rec = service
                    .create_session(project_id, kind, title, false, None, Vec::new())
                    .await?;
                if let Some(prompt) = args["prompt"]
                    .as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    let outcome =
                        service.dispatch_from_bot_to_session(rec.id.clone(), prompt.to_owned());
                    Ok(format!(
                        "已在「{}」新建 {} 会话「{}」(id={}) 并派发首条任务（状态：{outcome:?}）。",
                        project.name,
                        kind.name(),
                        rec.title,
                        rec.id
                    ))
                } else {
                    Ok(format!(
                        "已在「{}」新建 {} 会话「{}」(id={})。",
                        project.name,
                        kind.name(),
                        rec.title,
                        rec.id
                    ))
                }
            }
            .await
        }
        "aio_check_diff" => {
            async {
                let sid = args["session_id"].as_str().filter(|s| !s.trim().is_empty());
                let pid = args["project_id"].as_str().filter(|s| !s.trim().is_empty());
                let (env, cwd, label) = if let Some(sid) = sid {
                    let snap = service
                        .session_snapshot(sid)
                        .with_context(|| format!("找不到会话：{sid}"))?;
                    let proj = service
                        .get_project(&snap.record.project_id)
                        .context("找不到所属项目")?;
                    (
                        proj.env,
                        snap.record.cwd,
                        format!("{} / {}", proj.name, snap.record.title),
                    )
                } else if let Some(pid) = pid {
                    let proj = service
                        .get_project(pid)
                        .with_context(|| format!("找不到项目：{pid}"))?;
                    (proj.env, proj.root_path, proj.name)
                } else {
                    bail!("请提供 project_id 或 session_id");
                };
                let files = aio_platform::worktree::changed_files(&env, &cwd).await?;
                if files.is_empty() {
                    Ok(format!("「{label}」工作区干净，暂无未提交改动。"))
                } else {
                    let mut lines =
                        vec![format!("「{label}」未提交改动（共 {} 个文件）：", files.len())];
                    for f in files.iter().take(40) {
                        lines.push(format!("- [{}] {}", f.status, f.path));
                    }
                    if files.len() > 40 {
                        lines.push(format!("… 另有 {} 个文件省略", files.len() - 40));
                    }
                    Ok(lines.join("\n"))
                }
            }
            .await
        }
        "aio_resolve_permission" => (|| {
            let sid = required_str(args, "session_id")?;
            let decision = required_str(args, "decision")?;
            let snap = service
                .session_snapshot(sid)
                .with_context(|| format!("找不到会话：{sid}"))?;
            let perm = snap
                .pending_permissions
                .first()
                .context("该会话当前没有待审批请求")?;
            let parsed = aio_agent::PermissionDecision::parse(decision)
                .with_context(|| format!("无效的审批决策：{decision}"))?;
            let opt_id = parsed
                .resolve_option_id(perm)
                .context("找不到对应的审批选项")?;
            service.respond_permission(sid, perm.request_id.clone(), &opt_id)?;
            Ok(format!(
                "已处理会话「{}」的审批请求（决策：{decision}）。",
                snap.record.title
            ))
        })(),
        "aio_stop_session" => (|| {
            let sid = required_str(args, "session_id")?;
            let snap = service
                .session_snapshot(sid)
                .with_context(|| format!("找不到会话：{sid}"))?;
            if matches!(
                snap.record.status,
                SessionStatus::Running | SessionStatus::WaitingPermission
            ) {
                service.cancel_turn(sid)?;
                Ok(format!("已发送中断指令，正在停止会话「{}」。", snap.record.title))
            } else {
                Ok(format!("会话「{}」当前未在执行。", snap.record.title))
            }
        })(),
        "aio_switch_agent" => (|| {
            let sid = required_str(args, "session_id")?;
            let agent_str = required_str(args, "agent")?;
            let target = AgentKind::from_id(agent_str)
                .with_context(|| format!("不支持的 CLI：{agent_str}（仅支持 agy / codex）"))?;
            match service.request_switch_session_agent(sid, target)? {
                SwitchAgentOutcome::Switched { inherited_turns } => Ok(format!(
                    "已原地切换至 {}（下条消息自动继承最近 {inherited_turns} 轮上下文）。",
                    target.name()
                )),
                SwitchAgentOutcome::SummarizingBeforeSwitch { from, to, .. } => Ok(format!(
                    "正在由 {} 生成交接摘要，完成后自动切换至 {}。",
                    from.name(),
                    to.name()
                )),
            }
        })(),
        _ => return None,
    };
    Some(res)
}

fn try_execute_wiki_tool(
    service: &Arc<WorkbenchService>,
    tool_name: &str,
    args: &Value,
) -> Option<Result<String>> {
    let res = match tool_name {
        "aio_wiki_list" => (|| {
            let root = service.wiki_root();
            ensure_wiki_layout(&root)?;
            let section_filter = args["section"].as_str().unwrap_or("all");
            let docs = list_wiki_documents(&root)?;
            let filtered: Vec<_> = docs
                .into_iter()
                .filter(|d| match section_filter {
                    "wiki" => d.section == crate::wiki::WikiSection::Wiki,
                    "raw" => d.section == crate::wiki::WikiSection::Raw,
                    "meta" => d.section == crate::wiki::WikiSection::Meta,
                    _ => true,
                })
                .collect();
            if filtered.is_empty() {
                return Ok("知识库中暂无匹配文档。".to_owned());
            }
            let mut out = vec![format!("知识库文档（共 {} 篇）：", filtered.len())];
            for d in filtered.iter().take(60) {
                let tags = if d.tags.is_empty() {
                    String::new()
                } else {
                    format!(" [{}]", d.tags.join(", "))
                };
                out.push(format!(
                    "- `{}` | {}{} — {}",
                    d.rel_path, d.title, tags, d.summary
                ));
            }
            Ok(out.join("\n"))
        })(),
        "aio_wiki_search" => (|| {
            let query = required_str(args, "query")?;
            let limit = args["limit"].as_u64().unwrap_or(10).clamp(1, 30) as usize;
            let root = service.wiki_root();
            ensure_wiki_layout(&root)?;
            let hits = search_wiki(&root, query, limit)?;
            if hits.is_empty() {
                return Ok(format!("知识库中未检索到与「{query}」相关的内容。"));
            }
            let mut out = vec![format!("知识库检索「{query}」（命中 {} 条）：", hits.len())];
            for h in hits {
                out.push(format!("- `{}` ({}): {}", h.rel_path, h.title, h.snippet));
            }
            Ok(out.join("\n"))
        })(),
        "aio_wiki_read" => (|| {
            let rel_path = required_str(args, "rel_path")?;
            let root = service.wiki_root();
            ensure_wiki_layout(&root)?;
            let docs = list_wiki_documents(&root)?;
            let doc = read_wiki_document(&root, rel_path, &docs)?;
            let mut out = format!(
                "# {} (`{}`)\n\n{}",
                doc.summary.title, doc.summary.rel_path, doc.content
            );
            if !doc.backlinks.is_empty() {
                let links: Vec<String> = doc
                    .backlinks
                    .iter()
                    .map(|l| format!("`{}` ({})", l.rel_path, l.title))
                    .collect();
                out.push_str(&format!("\n\n---\n反向引用：{}", links.join("、")));
            }
            Ok(out)
        })(),
        "aio_wiki_save_raw" => (|| {
            let title = required_str(args, "title")?;
            let body = required_str(args, "body")?;
            let root = service.wiki_root();
            ensure_wiki_layout(&root)?;
            let rel_path = create_raw_capture(&root, title, body)?;
            let _ = service
                .events_tx
                .send(crate::models::WorkbenchEvent::VaultChanged);
            Ok(format!("已将原始素材保存到知识库收件箱：`{rel_path}`。"))
        })(),
        _ => return None,
    };
    Some(res)
}

fn try_execute_infra_tool(
    service: &Arc<WorkbenchService>,
    tool_name: &str,
    args: &Value,
) -> Option<Result<String>> {
    let res = match tool_name {
        "aio_vault_search" => Ok(execute_vault_search(service, args)),
        "aio_list_hosts_and_databases" => Ok(execute_list_hosts_and_databases(service, args)),
        "aio_get_secret" => (|| {
            let kind = required_str(args, "kind")?;
            let id = required_str(args, "id")?;
            resolve_non_prod_secret(service, kind, id)
        })(),
        _ => return None,
    };
    Some(res)
}

fn execute_vault_search(service: &Arc<WorkbenchService>, args: &Value) -> String {
    let query = args["query"]
        .as_str()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    let kind_filter = args["kind"].as_str().unwrap_or("all");
    let entries = service.list_vault_entries();
    let matched: Vec<_> = entries
        .into_iter()
        .filter(|e| {
            let kind_ok = match kind_filter {
                "secret" => e.kind == VaultEntryKind::Secret,
                "command" => e.kind == VaultEntryKind::Command,
                "note" => e.kind == VaultEntryKind::Note,
                "link" => e.kind == VaultEntryKind::Link,
                _ => true,
            };
            if !kind_ok {
                return false;
            }
            if query.is_empty() {
                return true;
            }
            e.title.to_ascii_lowercase().contains(&query)
                || e.content.to_ascii_lowercase().contains(&query)
                || e.notes.to_ascii_lowercase().contains(&query)
                || e.target.to_ascii_lowercase().contains(&query)
                || e.tags.iter().any(|t| t.to_ascii_lowercase().contains(&query))
        })
        .collect();
    if matched.is_empty() {
        return "片段与凭据库中未找到匹配条目。".to_owned();
    }
    let mut out = vec![format!("片段与凭据库（共 {} 条）：", matched.len())];
    for e in matched.iter().take(40) {
        let env_tag = e.env.map(VaultEnv::badge_text).unwrap_or("UNSET");
        let tags = if e.tags.is_empty() {
            String::new()
        } else {
            format!(" tags=[{}]", e.tags.join(","))
        };
        if e.kind == VaultEntryKind::Secret {
            let user_part = if e.username.trim().is_empty() {
                String::new()
            } else {
                format!(" user={}", e.username)
            };
            let host_part = if e.target.trim().is_empty() {
                String::new()
            } else {
                format!(" target={}", e.target)
            };
            let prod_note = if e.env == Some(VaultEnv::Prod) {
                " [PROD·禁MCP取密]"
            } else {
                ""
            };
            out.push(format!(
                "- id=`{}` | [加密凭据/{env_tag}{prod_note}] {}{}{}{}",
                e.id, e.title, user_part, host_part, tags
            ));
        } else {
            let body = if e.content.trim().is_empty() {
                e.target.trim()
            } else {
                e.content.trim()
            };
            out.push(format!(
                "- id=`{}` | [{}/{env_tag}] {}{}\n  内容：{}",
                e.id,
                e.kind.label_zh(),
                e.title,
                tags,
                body
            ));
        }
    }
    out.join("\n")
}

fn execute_list_hosts_and_databases(service: &Arc<WorkbenchService>, args: &Value) -> String {
    let query = args["query"]
        .as_str()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    let mut sections = Vec::new();

    // SSH Hosts (masked metadata only)
    let hosts = service.load_hosts().unwrap_or_default();
    let matched_hosts: Vec<&Host> = hosts
        .iter()
        .filter(|h| {
            query.is_empty()
                || h.name.to_ascii_lowercase().contains(&query)
                || h.address.to_ascii_lowercase().contains(&query)
                || h.group.to_ascii_lowercase().contains(&query)
                || h.tags.iter().any(|t| t.to_ascii_lowercase().contains(&query))
        })
        .collect();
    if !matched_hosts.is_empty() {
        let mut lines = vec![format!(
            "## SSH 主机（{} 台，脱敏元数据）",
            matched_hosts.len()
        )];
        for h in matched_hosts.iter().take(40) {
            let prod = if is_production_label(&h.name, &h.group, &h.tags) {
                " [PROD·禁MCP取密]"
            } else {
                ""
            };
            lines.push(format!(
                "- id=`{}` | {} ({}@{}:{}, auth={}, group={}, tags=[{}]){prod}",
                h.id,
                h.name,
                h.user,
                h.address,
                h.port,
                h.auth.label(),
                h.group,
                h.tags.join(",")
            ));
        }
        sections.push(lines.join("\n"));
    }

    // SQL & Redis Databases (masked metadata only)
    let db_store = SqlWorkbenchStoreState::load(service.database());
    let kernel = DbKernel::new(DbKernel::default_data_dir());
    let sql_sources = kernel.manager().sources().unwrap_or_default();
    let mut db_lines = Vec::new();
    for s in &sql_sources {
        let tags = db_store
            .tags_by_source
            .get(&s.id)
            .cloned()
            .unwrap_or_default();
        let matches_q = query.is_empty()
            || s.name.to_ascii_lowercase().contains(&query)
            || s.host.to_ascii_lowercase().contains(&query)
            || s.database.to_ascii_lowercase().contains(&query)
            || tags.iter().any(|t| t.to_ascii_lowercase().contains(&query));
        if !matches_q {
            continue;
        }
        let engine = DbPreset::from_source(s)
            .map(DbPreset::label)
            .unwrap_or_else(|| s.driver.display_name());
        let prod = if is_production_label(&s.name, "", &tags) {
            " [PROD·禁MCP取密]"
        } else {
            ""
        };
        let port = s
            .port
            .or_else(|| DbPreset::from_source(s).and_then(DbPreset::default_port))
            .map(|p| format!(":{p}"))
            .unwrap_or_default();
        db_lines.push(format!(
            "- id=`{}` | [{}] {} ({}{}/{}, user={}, read_only={}, tags=[{}]){prod}",
            s.id,
            engine,
            s.name,
            s.host,
            port,
            s.database,
            s.user,
            s.read_only,
            tags.join(",")
        ));
    }
    for r in &db_store.redis_sources {
        let matches_q = query.is_empty()
            || r.name.to_ascii_lowercase().contains(&query)
            || r.host.to_ascii_lowercase().contains(&query)
            || r.tags.iter().any(|t| t.to_ascii_lowercase().contains(&query));
        if !matches_q {
            continue;
        }
        let engine = if r.mode == RedisDeployMode::Cluster {
            "Redis Cluster"
        } else {
            "Redis"
        };
        let prod = if is_production_label(&r.name, "", &r.tags) {
            " [PROD·禁MCP取密]"
        } else {
            ""
        };
        db_lines.push(format!(
            "- id=`{}` | [{}] {} ({}:{}/db{}, user={}, read_only={}, tags=[{}]){prod}",
            r.id,
            engine,
            r.name,
            r.host,
            r.port,
            r.db,
            r.username,
            r.read_only,
            r.tags.join(",")
        ));
    }
    if !db_lines.is_empty() {
        sections.push(format!(
            "## 数据库连接（{} 个，脱敏元数据）\n{}",
            db_lines.len(),
            db_lines.join("\n")
        ));
    }

    if sections.is_empty() {
        "暂无匹配的 SSH 主机或数据库连接。".to_owned()
    } else {
        sections.join("\n\n")
    }
}

fn required_str<'a>(args: &'a Value, key: &str) -> Result<&'a str> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .with_context(|| format!("缺少必填参数：{key}"))
}
