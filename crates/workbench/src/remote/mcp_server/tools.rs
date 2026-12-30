use std::sync::Arc;

use aio_agent::AgentKind;
use aio_db::{DbPreset, RedisDeployMode, SqlWorkbenchStoreState};
use aio_platform::ssh::Host;
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};

use super::broker::{broker_tool_definitions, execute_broker_tool, is_broker_tool};
use super::policy::{
    is_host_prod, is_redis_source_prod, is_sql_source_prod, is_vault_entry_prod, optional_str_arg,
    required_str,
};
use super::{McpTokenRegistry, McpTokenScope, McpToolGroup};
use crate::models::SessionStatus;
use crate::remote::orchestrator::{InspectDetailLevel, extract_session_content_for_bot};
use crate::service::{SwitchAgentOutcome, WorkbenchService};
use crate::todo::{NewTodoInput, TodoPatch, TodoPriority, TodoStatus};
use crate::vault::{VaultEntryKind, VaultEnv};
use crate::wiki::{
    create_raw_capture, ensure_wiki_layout, list_wiki_documents, read_wiki_document, search_wiki,
};

fn todo_tool_definitions() -> Vec<Value> {
    vec![
        json!({
            "name": "aio_todo_add",
            "description": "将当前讨论中暂不立即实施的想法、缺陷或优化项记录到 AIO 需求池（To-Do），默认自动关联当前项目与会话。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "title": { "type": "string", "description": "简明的需求/待办标题" },
                    "detail": { "type": "string", "description": "可选，背景说明、方案要点或验收标准" },
                    "priority": {
                        "type": "string",
                        "enum": ["low", "medium", "high"],
                        "default": "medium",
                        "description": "优先级"
                    },
                    "tags": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "可选标签列表"
                    },
                    "related_files": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "可选相关文件路径"
                    },
                    "global": {
                        "type": "boolean",
                        "default": false,
                        "description": "为 true 时记录为不绑定项目的全局待办"
                    },
                    "project_id": {
                        "type": "string",
                        "description": "仅 Bot 总控可用：显式指定归属项目 ID"
                    }
                },
                "required": ["title"]
            }
        }),
        json!({
            "name": "aio_todo_list",
            "description": "查询 AIO 需求池（To-Do）中的待办事项，支持按当前项目或全局及状态筛选。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "scope": {
                        "type": "string",
                        "enum": ["current_project", "all"],
                        "description": "默认普通会话为 current_project，Bot 总控为 all"
                    },
                    "status": {
                        "type": "string",
                        "enum": ["open", "backlog", "in_progress", "done", "archived", "all"],
                        "default": "open",
                        "description": "open 包含 backlog 与 in_progress"
                    }
                }
            }
        }),
        json!({
            "name": "aio_todo_update",
            "description": "更新 AIO 需求池中某条待办的状态、标题、详情、优先级或标签。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "待办 ID（支持完整 ID 或唯一 6 位以上前缀）" },
                    "status": { "type": "string", "enum": ["backlog", "in_progress", "done", "archived"] },
                    "title": { "type": "string" },
                    "detail": { "type": "string" },
                    "priority": { "type": "string", "enum": ["low", "medium", "high"] },
                    "tags": { "type": "array", "items": { "type": "string" } }
                },
                "required": ["id"]
            }
        }),
    ]
}

fn wiki_capture_tool_definition() -> Value {
    json!({
        "name": "aio_wiki_save_raw",
        "description": "按「标题 + 正文」规范将重新组织语言、结构清晰且已脱敏的 Markdown 知识素材投递到 AIO 知识库收件箱 raw/（自动过明文密钥检测），默认自动触发后台知识库助手聚类归并到 wiki/。",
        "inputSchema": {
            "type": "object",
            "properties": {
                "title": { "type": "string", "description": "简洁凝练的中文知识主题标题（8~24 字，不带 # 或结尾冒号，严禁照抄对话开场白或“已录入/好的”等过程语）" },
                "body": { "type": "string", "description": "重新组织后的完整结构化 Markdown 正文（直接从导语或 ## 二级小节展开，无需重复写一级标题；严禁包含明文密码或密钥，凭据请写 secret://<名称>）" },
                "auto_cluster": {
                    "type": "boolean",
                    "default": true,
                    "description": "为 true 时自动触发知识库助手后台聚类整理到 wiki/（默认 true）"
                }
            },
            "required": ["title", "body"]
        }
    })
}

fn role_memory_tool_definitions() -> Vec<Value> {
    vec![
        json!({
            "name": "aio_role_memory_read",
            "description": "读取当前会话所绑定角色的长期记忆 MEMORY.md（或 memory/<topic>.md 主题详情）。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "topic": { "type": "string", "description": "可选，不传则读 MEMORY.md 索引；传入主题名则读 memory/<topic>.md" },
                    "scope": { "type": "string", "enum": ["auto", "project", "global"], "default": "auto" }
                }
            }
        }),
        json!({
            "name": "aio_role_memory_save",
            "description": "将当前角色沉淀的长期经验、架构约定或避坑点写入角色 MEMORY.md（自动带日期戳与去重，严禁写入明文密码/Token），可选同时写入 memory/<topic>.md 详情笔记。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "fact": { "type": "string", "description": "一行精炼的事实/经验摘要" },
                    "topic": { "type": "string", "description": "可选，小写字母/数字/短横线主题名（写入 memory/<topic>.md 并自动链接）" },
                    "topic_body": { "type": "string", "description": "可选，配套 topic 的完整 Markdown 详情" },
                    "scope": { "type": "string", "enum": ["project", "global"], "default": "project" }
                },
                "required": ["fact"]
            }
        }),
        json!({
            "name": "aio_role_memory_forget",
            "description": "从当前角色的 MEMORY.md 移除匹配关键词的过时条目，可选同步删除对应 memory/<topic>.md 主题文件。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "要删除条目的关键词（不区分大小写）" },
                    "topic": { "type": "string", "description": "可选，同步删除 memory/<topic>.md" },
                    "scope": { "type": "string", "enum": ["auto", "project", "global"], "default": "auto" }
                }
            }
        }),
    ]
}

fn iteration_tool_definitions() -> Vec<Value> {
    vec![
        json!({
            "name": "aio_iter_status",
            "description": "查询当前会话级迭代编排的完整状态（阶段流水线、角色、闸门模式、返工计数、常驻子会话 ID 与产物文件列表）。",
            "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false }
        }),
        json!({
            "name": "aio_iter_dispatch_stage",
            "description": "向指定阶段的常驻角色子会话派发任务（自动复用上下文并附带前置阶段产物与返工意见）。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "stage": { "type": "string", "description": "可选，阶段索引（0-based）、阶段 ID（如 analysis/implement/test/review）或角色 ID；不传则默认当前活跃阶段" },
                    "prompt": { "type": "string", "description": "派发给该角色子会话的具体任务说明" }
                },
                "required": ["prompt"]
            }
        }),
        json!({
            "name": "aio_iter_inspect_stage",
            "description": "查看指定阶段常驻角色子会话的运行状态与最新回复内容，用于协调者验收与汇总。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "stage": { "type": "string", "description": "可选，阶段索引、阶段 ID 或角色 ID；不传默认当前活跃阶段" },
                    "detail_level": { "type": "string", "enum": ["summary", "raw_recent", "full_last_reply"], "default": "full_last_reply" }
                }
            }
        }),
        json!({
            "name": "aio_iter_advance",
            "description": "提交阶段验收结论（pass 或 request_changes），由编排引擎执行自动推进、人工闸门挂起或有限返工路由。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "stage": { "type": "string", "description": "可选，阶段索引、阶段 ID 或角色 ID；不传默认当前活跃阶段" },
                    "verdict": { "type": "string", "enum": ["pass", "request_changes"], "description": "阶段结论" },
                    "summary": { "type": "string", "description": "阶段交付摘要" },
                    "artifacts": { "type": "array", "items": { "type": "string" }, "description": "本阶段产出的产物文件名列表（如 01-spec.md）" },
                    "feedback": { "type": "string", "description": "当 verdict=request_changes 时的具体修改/返工意见" }
                },
                "required": ["verdict"]
            }
        }),
        json!({
            "name": "aio_iter_read_artifact",
            "description": "读取当前迭代产物目录中的 Markdown 交付物文件内容。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": { "type": "string", "description": "产物文件名（如 01-spec.md）" }
                },
                "required": ["name"]
            }
        }),
        json!({
            "name": "aio_iter_write_artifact",
            "description": "向当前迭代的零侵入产物目录写入结构化 Markdown 交付物文件，并自动登记到当前阶段产物列表。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": { "type": "string", "description": "产物文件名（如 01-spec.md / 04-review.md）" },
                    "content": { "type": "string", "description": "完整 Markdown 正文" },
                    "stage": { "type": "string", "description": "可选，登记归属的阶段 ID/索引；不传默认当前活跃阶段" }
                },
                "required": ["name", "content"]
            }
        }),
    ]
}

pub(crate) fn tool_definitions(scope: &McpTokenScope, todo_mcp_enabled: bool) -> Value {
    let mut tools = Vec::new();
    if scope.allows(McpToolGroup::BotOrchestration, todo_mcp_enabled) {
        tools.extend(bot_tool_definitions());
    }
    if scope.allows(McpToolGroup::Todo, todo_mcp_enabled) {
        tools.extend(todo_tool_definitions());
    }
    if scope.allows(McpToolGroup::WikiCapture, todo_mcp_enabled) {
        tools.push(wiki_capture_tool_definition());
    }
    if scope.allows(McpToolGroup::CredentialBroker, todo_mcp_enabled) {
        tools.extend(broker_tool_definitions());
    }
    if scope.allows(McpToolGroup::RoleMemory, todo_mcp_enabled) {
        tools.extend(role_memory_tool_definitions());
    }
    if scope.allows(McpToolGroup::IterationOrchestration, todo_mcp_enabled) {
        tools.extend(iteration_tool_definitions());
    }
    Value::Array(tools)
}

fn bot_tool_definitions() -> Vec<Value> {
    let Value::Array(items) = json!([
        {
            "name": "aio_list_workspaces",
            "description": "查看 AIO 中所有开发项目、活跃会话、运行状态与待审批列表（L0 全局总览）。向代码项目派发任务或新建会话前，务必先调用本工具确认目标项目是否已有可复用的现存会话。",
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
            "description": "【默认首选】向目标项目已有的现存活跃会话派发或追问任务，并自动监听其回报与审批。只要目标项目下已有相关主题或活跃会话，应优先复用本工具而非新建会话，以保留既有上下文。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session_id": { "type": "string", "description": "目标现存会话完整 ID（先通过 aio_list_workspaces 获取）" },
                    "prompt": { "type": "string", "description": "发送给该会话执行的清晰指令" }
                },
                "required": ["session_id", "prompt"]
            }
        },
        {
            "name": "aio_create_session",
            "description": "在指定开发项目中新建一个独立 AI 会话（可选指定 CLI、标题及首条任务）。注意：默认应先用 aio_list_workspaces 检查并优先通过 aio_dispatch_task 复用现存会话；仅当目标项目尚无活跃会话、用户明确要求新建会话、或新任务与现有会话主题完全无关需要隔离上下文时才调用本工具。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "project_id": { "type": "string", "description": "目标项目完整 ID" },
                    "agent": { "type": "string", "enum": ["agy", "codex", "claude", "kimi"], "description": "可选，指定使用的 CLI" },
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
                    "agent": { "type": "string", "enum": ["agy", "codex", "claude", "kimi"] }
                },
                "required": ["session_id", "agent"]
            }
        },
        {
            "name": "aio_send_weixin_image",
            "description": "将本机图片文件（PNG/JPG/GIF/WebP/BMP，最大 20MB）加密上传并直接发送到已绑定的个人微信，可选附带一段简短文字说明。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "图片文件路径（支持绝对路径、file:// URL、WSL 路径或 Bot 工作区相对路径）" },
                    "caption": { "type": "string", "description": "可选，发图前先发送的一句简短文字说明" }
                },
                "required": ["path"]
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
            "description": "列出已配置的 SSH 主机与数据库（SQL/Redis）连接元数据（名称、分组/标签、地址、端口、用户名、库名，不含明文密码）。需要远端执行或查库时请配合 aio_ssh_exec / aio_db_query / aio_exec_with_secrets。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "可选，按名称/地址/标签过滤" }
                }
            }
        }
    ]) else {
        unreachable!()
    };
    items
}

pub(super) async fn execute_mcp_tool(
    service: &Arc<WorkbenchService>,
    registry: &Arc<McpTokenRegistry>,
    scope: &McpTokenScope,
    tool_name: &str,
    args: &Value,
) -> Result<String> {
    let todo_enabled = service.agent_settings().todo_mcp_enabled;
    if matches!(tool_name, "aio_todo_add" | "aio_todo_list" | "aio_todo_update") {
        if !scope.allows(McpToolGroup::Todo, todo_enabled) {
            bail!("当前已在设置中关闭需求池 MCP 工具（aio_todo_*）");
        }
        let svc = Arc::clone(service);
        let scope = scope.clone();
        let name = tool_name.to_owned();
        let args = args.clone();
        return tokio::task::spawn_blocking(move || {
            try_execute_todo_tool(&svc, &scope, &name, &args)
                .unwrap_or_else(|| Err(anyhow::anyhow!("未知的 MCP 工具：{name}")))
        })
        .await
        .context("执行需求池 MCP 工具任务失败")?;
    }
    if tool_name == "aio_wiki_save_raw" {
        let svc = Arc::clone(service);
        let scope = scope.clone();
        let args = args.clone();
        return tokio::task::spawn_blocking(move || execute_wiki_save_raw(&svc, &scope, &args))
            .await
            .context("执行知识库保存 MCP 工具任务失败")?;
    }
    if is_broker_tool(tool_name) {
        return execute_broker_tool(service, registry, scope, tool_name, args).await;
    }
    if tool_name.starts_with("aio_role_memory_") {
        let svc = Arc::clone(service);
        let scope = scope.clone();
        let name = tool_name.to_owned();
        let args = args.clone();
        return tokio::task::spawn_blocking(move || {
            execute_role_memory_tool(&svc, &scope, &name, &args)
        })
        .await
        .context("执行角色记忆 MCP 工具任务失败")?;
    }
    if tool_name.starts_with("aio_iter_") {
        let svc = Arc::clone(service);
        let scope = scope.clone();
        let name = tool_name.to_owned();
        let args = args.clone();
        return tokio::task::spawn_blocking(move || {
            execute_iteration_tool(&svc, &scope, &name, &args)
        })
        .await
        .context("执行迭代编排 MCP 工具任务失败")?;
    }
    if !scope.allows(McpToolGroup::BotOrchestration, todo_enabled) {
        bail!("当前会话 MCP 仅开放需求池、知识归档与凭据托管工具，无权调用：{tool_name}");
    }
    if let Some(res) = try_execute_workspace_tool(service, tool_name, args).await {
        return res;
    }
    if matches!(
        tool_name,
        "aio_wiki_list"
            | "aio_wiki_search"
            | "aio_wiki_read"
            | "aio_vault_search"
            | "aio_list_hosts_and_databases"
    ) {
        let svc = Arc::clone(service);
        let name = tool_name.to_owned();
        let args = args.clone();
        return tokio::task::spawn_blocking(move || {
            if let Some(res) = try_execute_wiki_tool(&svc, &name, &args) {
                return res;
            }
            if let Some(res) = try_execute_infra_tool(&svc, &name, &args) {
                return res;
            }
            bail!("未知的 MCP 工具：{name}")
        })
        .await
        .context("执行阻塞型 MCP 工具任务失败")?;
    }
    bail!("未知的 MCP 工具：{tool_name}")
}

fn execute_role_memory_tool(
    service: &Arc<WorkbenchService>,
    scope: &McpTokenScope,
    tool_name: &str,
    args: &Value,
) -> Result<String> {
    let session_id = match scope {
        McpTokenScope::Session { session_id, .. } => session_id.as_str(),
        McpTokenScope::BotOrchestrator => {
            bail!("全局 Bot 总助请直接读写 bot-workspace/MEMORY.md，无需调用角色记忆工具");
        }
    };
    let mem_scope = optional_str_arg(args, "scope")?;
    let topic = optional_str_arg(args, "topic")?;
    match tool_name {
        "aio_role_memory_read" => {
            let (role_id, content) =
                service.read_role_memory_for_session(session_id, mem_scope, topic)?;
            if content.trim().is_empty() {
                Ok(format!("角色 `{role_id}` 当前暂无已记录记忆。"))
            } else {
                Ok(content)
            }
        }
        "aio_role_memory_save" => {
            let fact = required_str(args, "fact")?;
            let topic_body = optional_str_arg(args, "topic_body")?;
            let (role_id, bullet) = service.save_role_memory_for_session(
                session_id, mem_scope, fact, topic, topic_body,
            )?;
            Ok(format!("已保存至角色 `{role_id}` 长期记忆：\n{bullet}"))
        }
        "aio_role_memory_forget" => {
            let query = optional_str_arg(args, "query")?.unwrap_or_default();
            let (role_id, removed_lines, removed_topic) =
                service.forget_role_memory_for_session(session_id, mem_scope, query, topic)?;
            Ok(format!(
                "已清理角色 `{role_id}` 记忆：移除索引行 {removed_lines} 条，删除主题文件：{}。",
                if removed_topic { "是" } else { "否" }
            ))
        }
        _ => bail!("未知的角色记忆 MCP 工具：{tool_name}"),
    }
}

fn execute_iteration_tool(
    service: &Arc<WorkbenchService>,
    scope: &McpTokenScope,
    tool_name: &str,
    args: &Value,
) -> Result<String> {
    let session_id = match scope {
        McpTokenScope::Session { session_id, .. } => session_id.as_str(),
        McpTokenScope::BotOrchestrator => {
            bail!("aio_iter_* 工具仅对开启了迭代编排的主会话可用");
        }
    };
    match tool_name {
        "aio_iter_status" => {
            let iter = service
                .get_iteration(session_id)
                .ok_or_else(|| anyhow::anyhow!("当前会话尚未开启迭代编排"))?;
            let disk_artifacts =
                crate::iteration::list_iteration_artifacts(std::path::Path::new(&iter.artifacts_dir));
            let stages: Vec<Value> = iter
                .stages
                .iter()
                .enumerate()
                .map(|(idx, s)| {
                    let sub_status = s
                        .sub_session_id
                        .as_deref()
                        .and_then(|id| service.session_status(id))
                        .map(|st| st.as_str());
                    json!({
                        "index": idx,
                        "id": s.id,
                        "title": s.title,
                        "role_id": s.role_id,
                        "status": s.status,
                        "gate_mode": s.gate_mode,
                        "rework_count": s.rework_count,
                        "max_reworks": s.max_reworks,
                        "sub_session_id": s.sub_session_id,
                        "sub_session_status": sub_status,
                        "default_artifact": s.default_artifact,
                        "artifacts": s.artifact_files,
                        "summary": s.summary,
                        "last_feedback": s.last_feedback,
                    })
                })
                .collect();
            Ok(serde_json::to_string_pretty(&json!({
                "session_id": iter.session_id,
                "template_id": iter.template_id,
                "goal": iter.goal,
                "status": iter.status,
                "active_stage_index": iter.active_stage_index,
                "artifacts_dir": iter.artifacts_dir,
                "disk_artifacts": disk_artifacts,
                "stages": stages,
            }))?)
        }
        "aio_iter_dispatch_stage" => {
            let stage_ref = optional_str_arg(args, "stage")?;
            let prompt = required_str(args, "prompt")?.to_owned();
            let (iter, sub) = service.dispatch_iteration_stage(session_id, stage_ref, prompt)?;
            Ok(serde_json::to_string_pretty(&json!({
                "dispatched": true,
                "active_stage_index": iter.active_stage_index,
                "sub_session_id": sub.id,
                "sub_session_title": sub.title,
                "role_id": sub.role_id,
                "agent": sub.agent_kind.id(),
            }))?)
        }
        "aio_iter_inspect_stage" => {
            let iter = service
                .get_iteration(session_id)
                .ok_or_else(|| anyhow::anyhow!("当前会话尚未开启迭代编排"))?;
            let stage_idx = iter.resolve_stage_index(optional_str_arg(args, "stage")?)?;
            let stage = &iter.stages[stage_idx];
            let Some(sub_id) = stage.sub_session_id.as_deref() else {
                return Ok(format!(
                    "阶段 [{}]「{}」尚未派发过角色子会话。",
                    stage_idx, stage.title
                ));
            };
            let snap = service
                .session_snapshot(sub_id)
                .ok_or_else(|| anyhow::anyhow!("子会话不存在: {sub_id}"))?;
            let level = match optional_str_arg(args, "detail_level")?.unwrap_or("full_last_reply") {
                "summary" => InspectDetailLevel::Summary,
                "raw_recent" => InspectDetailLevel::RawRecent,
                "full_last_reply" => InspectDetailLevel::FullLastReply,
                other => bail!("无效的 detail_level: {other}"),
            };
            let project_name = service
                .get_project(&snap.record.project_id)
                .map(|p| p.name)
                .unwrap_or_default();
            let content = extract_session_content_for_bot(&snap, &project_name, level, None);
            Ok(format!(
                "阶段 [{}]「{}」子会话 `{}`（状态：{}）：\n\n{content}",
                stage_idx,
                stage.title,
                sub_id,
                snap.record.status.as_str()
            ))
        }
        "aio_iter_advance" => {
            let stage_ref = optional_str_arg(args, "stage")?;
            let verdict = match required_str(args, "verdict")? {
                "pass" => crate::iteration::StageVerdict::Pass,
                "request_changes" => crate::iteration::StageVerdict::RequestChanges,
                other => bail!("无效的 verdict `{other}`，仅支持 pass / request_changes"),
            };
            let summary = optional_str_arg(args, "summary")?.map(ToOwned::to_owned);
            let feedback = optional_str_arg(args, "feedback")?.map(ToOwned::to_owned);
            let artifacts = string_array_arg(args, "artifacts");
            let (iter, outcome) = service.advance_iteration_stage(
                session_id,
                stage_ref,
                verdict,
                summary,
                artifacts,
                feedback,
            )?;
            let outcome_desc = match outcome {
                crate::iteration::StageAdvanceOutcome::AdvancedTo { next_stage_index } => {
                    format!(
                        "阶段通过并自动推进至第 {} 阶段「{}」",
                        next_stage_index + 1,
                        iter.stages
                            .get(next_stage_index)
                            .map(|s| s.title.as_str())
                            .unwrap_or("")
                    )
                }
                crate::iteration::StageAdvanceOutcome::WaitingManualGate { stage_index } => {
                    format!(
                        "阶段 [{}] 已完成并挂起在人工确认闸门，请向用户汇报交付物并等待右侧「迭代」面板点击通过或打回",
                        stage_index + 1
                    )
                }
                crate::iteration::StageAdvanceOutcome::ReworkRouted {
                    target_stage_index,
                    rework_count,
                    max_reworks,
                    ..
                } => {
                    format!(
                        "已路由返工至第 {} 阶段「{}」（返工 {rework_count}/{max_reworks}）",
                        target_stage_index + 1,
                        iter.stages
                            .get(target_stage_index)
                            .map(|s| s.title.as_str())
                            .unwrap_or("")
                    )
                }
                crate::iteration::StageAdvanceOutcome::ReworkLimitPaused {
                    rework_count,
                    max_reworks,
                    ..
                } => {
                    format!(
                        "返工次数（{rework_count}/{max_reworks}）已超上限，强制挂起在人工闸门等待用户裁决"
                    )
                }
                crate::iteration::StageAdvanceOutcome::IterationCompleted => {
                    "全部阶段已完成，迭代顺利收官！".to_owned()
                }
            };
            Ok(serde_json::to_string_pretty(&json!({
                "status": iter.status,
                "active_stage_index": iter.active_stage_index,
                "message": outcome_desc,
            }))?)
        }
        "aio_iter_read_artifact" => {
            let name = required_str(args, "name")?;
            service.read_iteration_artifact_for_session(session_id, name)
        }
        "aio_iter_write_artifact" => {
            let name = required_str(args, "name")?;
            let content = required_str(args, "content")?;
            let stage_ref = optional_str_arg(args, "stage")?;
            let path = service.write_iteration_artifact_for_session(
                session_id,
                name,
                content,
                stage_ref,
            )?;
            Ok(format!("已保存迭代产物：`{}`（{}）", name, path.display()))
        }
        _ => bail!("未知的迭代编排 MCP 工具：{tool_name}"),
    }
}

fn try_execute_todo_tool(
    service: &Arc<WorkbenchService>,
    scope: &McpTokenScope,
    tool_name: &str,
    args: &Value,
) -> Option<Result<String>> {
    let res = match tool_name {
        "aio_todo_add" => (|| {
            let title = required_str(args, "title")?.to_owned();
            let detail = args["detail"].as_str().unwrap_or_default().to_owned();
            let priority = match optional_str_arg(args, "priority")? {
                Some(raw) => TodoPriority::parse_strict(raw)?,
                None => TodoPriority::Medium,
            };
            let tags = string_array_arg(args, "tags");
            let related_files = string_array_arg(args, "related_files");
            let is_global = args["global"].as_bool().unwrap_or(false);
            let (project_id, source_session_id) = match scope {
                McpTokenScope::Session {
                    session_id,
                    project_id,
                } => (
                    (!is_global && !crate::remote::is_internal_project_id(project_id))
                        .then(|| project_id.clone()),
                    Some(session_id.clone()),
                ),
                McpTokenScope::BotOrchestrator => {
                    let pid = (!is_global)
                        .then(|| {
                            args["project_id"]
                                .as_str()
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .map(ToOwned::to_owned)
                        })
                        .flatten();
                    (pid, None)
                }
            };
            let item = service.create_todo(NewTodoInput {
                project_id,
                title,
                detail,
                priority,
                tags,
                source_session_id,
                related_files,
            })?;
            let scope_label = item
                .project_id
                .as_deref()
                .and_then(|pid| service.get_project(pid))
                .map(|p| format!("项目「{}」", p.name))
                .unwrap_or_else(|| "全局".to_owned());
            Ok(format!(
                "已加入需求池（{} · 优先级：{}）\nid: `{}`\n标题：{}",
                scope_label,
                item.priority.label(),
                &item.id[..8.min(item.id.len())],
                item.title
            ))
        })(),
        "aio_todo_list" => (|| {
            let default_scope = match scope {
                McpTokenScope::Session { .. } => "current_project",
                McpTokenScope::BotOrchestrator => "all",
            };
            let scope_arg = optional_str_arg(args, "scope")?.unwrap_or(default_scope);
            let project_filter = match scope_arg {
                "current_project" => match scope {
                    McpTokenScope::Session { project_id, .. }
                        if !crate::remote::is_internal_project_id(project_id) =>
                    {
                        Some(project_id.as_str())
                    }
                    _ => None,
                },
                "all" => None,
                other => bail!("不支持的 scope 参数：{other}（仅支持 current_project / all）"),
            };
            let status_filter = optional_str_arg(args, "status")?.unwrap_or("open");
            enum TodoStatusQuery {
                All,
                Open,
                Exact(TodoStatus),
            }
            let parsed_status = match status_filter {
                "all" => TodoStatusQuery::All,
                "open" => TodoStatusQuery::Open,
                other => TodoStatusQuery::Exact(TodoStatus::parse_strict(other)?),
            };
            let items: Vec<_> = service
                .list_todos(project_filter)
                .into_iter()
                .filter(|item| match parsed_status {
                    TodoStatusQuery::All => true,
                    TodoStatusQuery::Open => item.status.is_open(),
                    TodoStatusQuery::Exact(s) => item.status == s,
                })
                .collect();
            if items.is_empty() {
                return Ok("当前筛选条件下暂无待办记录。".to_owned());
            }
            let mut lines = vec![format!("需求池共 {} 条记录：", items.len())];
            for item in items.iter().take(40) {
                let short_id = &item.id[..8.min(item.id.len())];
                let proj = item
                    .project_id
                    .as_deref()
                    .and_then(|pid| service.get_project(pid))
                    .map(|p| format!(" · {}", p.name))
                    .unwrap_or_default();
                let tags = if item.tags.is_empty() {
                    String::new()
                } else {
                    format!(" [{}]", item.tags.join(", "))
                };
                lines.push(format!(
                    "- `{short_id}` [{} | 优先级:{}]{proj} {}{tags}",
                    item.status.label(),
                    item.priority.label(),
                    item.title
                ));
                if !item.detail.is_empty() {
                    let preview: String = item.detail.lines().next().unwrap_or_default().chars().take(120).collect();
                    lines.push(format!("  {preview}"));
                }
            }
            Ok(lines.join("\n"))
        })(),
        "aio_todo_update" => (|| {
            let id_raw = required_str(args, "id")?;
            let id = service.resolve_todo_id(id_raw)?;
            let status = match optional_str_arg(args, "status")? {
                Some(raw) => Some(TodoStatus::parse_strict(raw)?),
                None => None,
            };
            let priority = match optional_str_arg(args, "priority")? {
                Some(raw) => Some(TodoPriority::parse_strict(raw)?),
                None => None,
            };
            let title = args["title"].as_str().map(ToOwned::to_owned);
            let detail = args["detail"].as_str().map(ToOwned::to_owned);
            let tags = args
                .get("tags")
                .and_then(Value::as_array)
                .map(|_| string_array_arg(args, "tags"));
            let updated = service.update_todo(
                &id,
                TodoPatch {
                    title,
                    detail,
                    status,
                    priority,
                    tags,
                    ..Default::default()
                },
            )?;
            Ok(format!(
                "已更新待办 `{}`：[{} | 优先级:{}] {}",
                &updated.id[..8.min(updated.id.len())],
                updated.status.label(),
                updated.priority.label(),
                updated.title
            ))
        })(),
        _ => return None,
    };
    Some(res)
}

fn string_array_arg(args: &Value, key: &str) -> Vec<String> {
    args.get(key)
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(ToOwned::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

async fn try_execute_workspace_tool(
    service: &Arc<WorkbenchService>,
    tool_name: &str,
    args: &Value,
) -> Option<Result<String>> {
    let res = match tool_name {
        "aio_list_workspaces" => Ok(service.workspace_l0_index(None, None)),
        "aio_inspect_session" => (|| {
            let sid = required_str(args, "session_id")?;
            let level = match optional_str_arg(args, "detail_level")?.unwrap_or("summary") {
                "summary" => InspectDetailLevel::Summary,
                "raw_recent" => InspectDetailLevel::RawRecent,
                "full_last_reply" => InspectDetailLevel::FullLastReply,
                other => bail!(
                    "不支持的 detail_level 参数：{other}（仅支持 summary / raw_recent / full_last_reply）"
                ),
            };
            let snap = service
                .session_snapshot(sid)
                .with_context(|| format!("找不到会话：{sid}"))?;
            let proj_name = service
                .get_project(&snap.record.project_id)
                .map(|p| p.name)
                .unwrap_or_else(|| "项目".to_owned());
            let cached = service.cached_session_ref_summary(sid);
            Ok(extract_session_content_for_bot(
                &snap,
                &proj_name,
                level,
                cached.as_ref(),
            ))
        })(),
        "aio_dispatch_task" => {
            async {
                let sid = required_str(args, "session_id")?;
                let prompt = required_str(args, "prompt")?;
                let snap = service
                    .session_snapshot(sid)
                    .with_context(|| format!("找不到会话：{sid}"))?;
                let proj_name = service
                    .get_project(&snap.record.project_id)
                    .map(|p| p.name)
                    .unwrap_or_else(|| "项目".to_owned());
                let inherited_mode = service.sync_bot_permission_to_session(sid).await;
                let outcome =
                    service.dispatch_from_bot_to_session(sid.to_owned(), prompt.to_owned());
                let perm_note = inherited_mode
                    .map(|m| format!("，权限已继承 Bot：{m}"))
                    .unwrap_or_default();
                Ok(format!(
                    "已派发到「{proj_name} / {}」（状态：{outcome:?}{perm_note}）。执行完成或需要审批时将自动回报。",
                    snap.record.title
                ))
            }
            .await
        }
        "aio_create_session" => {
            async {
                let project_id = required_str(args, "project_id")?;
                let project = service
                    .get_project(project_id)
                    .with_context(|| format!("找不到项目：{project_id}"))?;
                let kind = match optional_str_arg(args, "agent")?.filter(|s| !s.is_empty()) {
                    Some(raw) => AgentKind::from_id(raw).with_context(|| {
                        format!("不支持的 CLI：{raw}（仅支持 agy / codex）")
                    })?,
                    None => service.preferred_enabled_agent(),
                };
                let title = args["title"]
                    .as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned);
                let rec = service
                    .create_session(project_id, kind, title, false, None, Vec::new())
                    .await?;
                let inherited_mode = service.sync_bot_permission_to_session(&rec.id).await;
                let perm_note = inherited_mode
                    .map(|m| format!("，权限已继承 Bot：{m}"))
                    .unwrap_or_default();
                if let Some(prompt) = args["prompt"]
                    .as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    let outcome =
                        service.dispatch_from_bot_to_session(rec.id.clone(), prompt.to_owned());
                    Ok(format!(
                        "已在「{}」新建 {} 会话「{}」(id={}) 并派发首条任务（状态：{outcome:?}{perm_note}）。",
                        project.name,
                        kind.name(),
                        rec.title,
                        rec.id
                    ))
                } else {
                    Ok(format!(
                        "已在「{}」新建 {} 会话「{}」(id={}{perm_note})。",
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
        "aio_switch_agent" => {
            async {
                let sid = required_str(args, "session_id")?;
                let agent_str = required_str(args, "agent")?;
                let target = AgentKind::from_id(agent_str)
                    .with_context(|| format!("不支持的 CLI：{agent_str}（仅支持 agy / codex）"))?;
                match service.request_switch_session_agent(sid, target)? {
                    SwitchAgentOutcome::Switched { inherited_turns } => {
                        let perm_note = service
                            .sync_bot_permission_to_session(sid)
                            .await
                            .map(|m| format!("，权限已继承 Bot：{m}"))
                            .unwrap_or_default();
                        Ok(format!(
                            "已原地切换至 {}（下条消息自动继承最近 {inherited_turns} 轮上下文{perm_note}）。",
                            target.name()
                        ))
                    }
                    SwitchAgentOutcome::SummarizingBeforeSwitch { from, to, .. } => Ok(format!(
                        "正在由 {} 生成交接摘要，完成后自动切换至 {}。",
                        from.name(),
                        to.name()
                    )),
                }
            }
            .await
        }
        "aio_send_weixin_image" => {
            async {
                let path = required_str(args, "path")?;
                let caption = args["caption"].as_str();
                service.send_weixin_image_file(path, caption).await
            }
            .await
        }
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
            let section_filter = optional_str_arg(args, "section")?.unwrap_or("all");
            let target_section = match section_filter {
                "all" => None,
                "wiki" => Some(crate::wiki::WikiSection::Wiki),
                "raw" => Some(crate::wiki::WikiSection::Raw),
                "meta" => Some(crate::wiki::WikiSection::Meta),
                other => bail!("不支持的 section 参数：{other}（仅支持 all / wiki / raw / meta）"),
            };
            let root = service.wiki_root();
            ensure_wiki_layout(&root)?;
            let docs = list_wiki_documents(&root)?;
            let filtered: Vec<_> = docs
                .into_iter()
                .filter(|d| target_section.is_none_or(|sec| d.section == sec))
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
        _ => return None,
    };
    Some(res)
}

fn execute_wiki_save_raw(
    service: &Arc<WorkbenchService>,
    scope: &McpTokenScope,
    args: &Value,
) -> Result<String> {
    let title = required_str(args, "title")?;
    let body = required_str(args, "body")?;
    let auto_cluster = args["auto_cluster"].as_bool().unwrap_or(true);
    let root = service.wiki_root();
    ensure_wiki_layout(&root)?;
    let rel_path = create_raw_capture(&root, title, body)?;
    let _ = service
        .events_tx
        .send(crate::models::WorkbenchEvent::VaultChanged);
    if auto_cluster {
        let (source_project_id, source_session_id) = match scope {
            McpTokenScope::Session {
                session_id,
                project_id,
            } => (Some(project_id.clone()), Some(session_id.clone())),
            McpTokenScope::BotOrchestrator => (None, None),
        };
        let _ = service
            .events_tx
            .send(crate::models::WorkbenchEvent::WikiRawCaptured {
                rel_path: rel_path.clone(),
                source_project_id,
                source_session_id,
            });
        Ok(format!(
            "已将整理后的知识素材保存到知识库收件箱：`{rel_path}`，并已触发知识库助手后台自动聚类归并到 wiki/。"
        ))
    } else {
        Ok(format!("已将原始素材保存到知识库收件箱：`{rel_path}`。"))
    }
}

fn try_execute_infra_tool(
    service: &Arc<WorkbenchService>,
    tool_name: &str,
    args: &Value,
) -> Option<Result<String>> {
    let res = match tool_name {
        "aio_vault_search" => execute_vault_search(service, args),
        "aio_list_hosts_and_databases" => Ok(execute_list_hosts_and_databases(service, args)),
        _ => return None,
    };
    Some(res)
}

fn execute_vault_search(service: &Arc<WorkbenchService>, args: &Value) -> Result<String> {
    let query = args["query"]
        .as_str()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    let kind_filter = optional_str_arg(args, "kind")?.unwrap_or("all");
    let target_kind = match kind_filter {
        "all" => None,
        "secret" => Some(VaultEntryKind::Secret),
        "command" => Some(VaultEntryKind::Command),
        "note" => Some(VaultEntryKind::Note),
        "link" => Some(VaultEntryKind::Link),
        other => bail!("不支持的 kind 参数：{other}（仅支持 all / secret / command / note / link）"),
    };
    let entries = service.list_vault_entries();
    let matched: Vec<_> = entries
        .into_iter()
        .filter(|e| {
            if target_kind.is_some_and(|k| e.kind != k) {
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
        return Ok("片段与凭据库中未找到匹配条目。".to_owned());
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
            let prod_note = if is_vault_entry_prod(e) {
                " [PROD/未标注·需@授权]"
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
    Ok(out.join("\n"))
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
            let prod = if is_host_prod(h) {
                " [PROD·需@授权]"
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
    let kernel = service.db_kernel();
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
        let prod = if is_sql_source_prod(s, &tags) {
            " [PROD·需@授权]"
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
        let prod = if is_redis_source_prod(r) {
            " [PROD·需@授权]"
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
