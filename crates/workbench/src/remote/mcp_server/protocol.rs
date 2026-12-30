use std::sync::{Arc, Weak};

use serde_json::{Value, json};

use super::McpTokenRegistry;
use super::tools::{execute_mcp_tool, tool_definitions};
use crate::service::WorkbenchService;

/// Validates Bearer auth and handles a single MCP JSON-RPC 2.0 request payload.
pub(crate) async fn dispatch_mcp_http_payload(
    auth_header: &str,
    body: &str,
    registry: &Arc<McpTokenRegistry>,
    weak_svc: &Weak<WorkbenchService>,
) -> (u16, String) {
    let provided = auth_header
        .trim()
        .strip_prefix("Bearer ")
        .or_else(|| auth_header.trim().strip_prefix("bearer "))
        .unwrap_or_default()
        .trim();
    let Some(scope) = registry.resolve(provided) else {
        return (
            401,
            json!({"error": "unauthorized: valid AIO MCP token required"}).to_string(),
        );
    };

    let req: Value = match serde_json::from_str(body) {
        Ok(v) => v,
        Err(err) => {
            return (
                400,
                json!({
                    "jsonrpc": "2.0",
                    "id": null,
                    "error": {"code": -32700, "message": format!("Parse error: {err}")}
                })
                .to_string(),
            );
        }
    };

    let method = req["method"].as_str().unwrap_or_default();
    let id = req.get("id").cloned();

    // JSON-RPC notifications have no `id` and expect HTTP 202 Accepted with empty body.
    if id.is_none() || method.starts_with("notifications/") {
        return (202, String::new());
    }
    let id = id.unwrap();

    let response = match method {
        "initialize" => {
            let client_ver = req
                .pointer("/params/protocolVersion")
                .and_then(Value::as_str)
                .unwrap_or("2025-03-26");
            json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "protocolVersion": client_ver,
                    "capabilities": {
                        "tools": { "listChanged": false }
                    },
                    "serverInfo": {
                        "name": scope.server_name(),
                        "version": env!("CARGO_PKG_VERSION")
                    }
                }
            })
        }
        "ping" => json!({"jsonrpc": "2.0", "id": id, "result": {}}),
        "tools/list" => {
            let todo_enabled = weak_svc
                .upgrade()
                .map(|svc| svc.agent_settings().todo_mcp_enabled)
                .unwrap_or(true);
            json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": { "tools": tool_definitions(&scope, todo_enabled) }
            })
        }
        "tools/call" => {
            let tool_name = req
                .pointer("/params/name")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let args = req
                .pointer("/params/arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            match weak_svc.upgrade() {
                Some(svc) => match execute_mcp_tool(&svc, registry, &scope, tool_name, &args).await {
                    Ok(text) => json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "content": [{ "type": "text", "text": text }],
                            "isError": false
                        }
                    }),
                    Err(err) => json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "content": [{ "type": "text", "text": format!("错误：{err}") }],
                            "isError": true
                        }
                    }),
                },
                None => json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": {"code": -32603, "message": "WorkbenchService 已关闭"}
                }),
            }
        }
        other => json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": {"code": -32601, "message": format!("Method not found: {other}")}
        }),
    };

    (200, response.to_string())
}
