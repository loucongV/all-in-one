use serde::{Deserialize, Serialize};
use serde_json::Value;

use aio_agent::{
    AgentEvent, ContextUsage, NativeSessionSummary, PermissionOption, PermissionRequest,
    SelectOption, SessionConfigState, SlashCommandInfo, ToolCallState, ToolLocation, TurnUsage,
};

pub use aio_agent::RpcId;

#[derive(Debug, Clone, Serialize)]
pub struct OutgoingRequest<'a> {
    pub jsonrpc: &'static str,
    pub id: RpcId,
    pub method: &'a str,
    pub params: Value,
}

#[derive(Debug, Clone, Serialize)]
pub struct OutgoingNotification<'a> {
    pub jsonrpc: &'static str,
    pub method: &'a str,
    pub params: Value,
}

#[derive(Debug, Clone, Serialize)]
pub struct OutgoingResponse {
    pub jsonrpc: &'static str,
    pub id: RpcId,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<RpcError>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RpcError {
    pub code: i64,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

#[derive(Debug, Clone)]
pub enum IncomingMessage {
    Response {
        id: RpcId,
        result: Option<Value>,
        error: Option<RpcError>,
    },
    Request {
        id: RpcId,
        method: String,
        params: Value,
    },
    Notification {
        method: String,
        params: Value,
    },
}

pub fn parse_incoming_line(line: &str) -> Result<IncomingMessage, serde_json::Error> {
    let val: Value = serde_json::from_str(line)?;
    let Value::Object(mut obj) = val else {
        return Ok(IncomingMessage::Notification {
            method: "unknown".to_string(),
            params: val,
        });
    };
    let method = obj
        .remove("method")
        .and_then(|v| match v {
            Value::String(s) => Some(s),
            _ => None,
        });
    let id = obj
        .remove("id")
        .filter(|v| !v.is_null())
        .and_then(|v| serde_json::from_value::<RpcId>(v).ok());

    match (method, id) {
        (Some(method), Some(id)) => Ok(IncomingMessage::Request {
            id,
            method,
            params: obj.remove("params").unwrap_or(Value::Null),
        }),
        (Some(method), None) => Ok(IncomingMessage::Notification {
            method,
            params: obj.remove("params").unwrap_or(Value::Null),
        }),
        (None, Some(id)) => {
            let error = obj
                .remove("error")
                .and_then(|e| serde_json::from_value::<RpcError>(e).ok());
            Ok(IncomingMessage::Response {
                id,
                result: obj.remove("result"),
                error,
            })
        }
        (None, None) => Ok(IncomingMessage::Notification {
            method: "unknown".to_string(),
            params: Value::Object(obj),
        }),
    }
}

/// Normalizes an ACP `configOptions[].id` (Antigravity: `thought_level`; Kimi: `thinking`)
/// together with the optional `category` field into the three slots the workbench understands.
pub fn config_slot(opt: &Value) -> Option<&'static str> {
    let category = opt.get("category").and_then(Value::as_str);
    let id = opt.get("id").and_then(Value::as_str);
    let candidate = |s: &str| match s {
        "model" => Some("model"),
        "thought_level" | "thinking" => Some("thought_level"),
        "mode" => Some("mode"),
        _ => None,
    };
    category.and_then(candidate).or_else(|| id.and_then(candidate))
}

/// Maps each workbench slot (`model` / `thought_level` / `mode`) to the raw `configOptions[].id`
/// the agent expects in `session/set_config_option`, learned from the agent's own advertisement.
pub fn config_ids(result: &Value) -> Vec<(&'static str, String)> {
    result
        .get("configOptions")
        .and_then(Value::as_array)
        .map(|opts| {
            opts.iter()
                .filter_map(|opt| {
                    let slot = config_slot(opt)?;
                    let raw = opt.get("id")?.as_str()?.to_string();
                    Some((slot, raw))
                })
                .collect()
        })
        .unwrap_or_default()
}

pub fn parse_config_state(result: &Value) -> SessionConfigState {
    let mut state = SessionConfigState::default();

    if let Some(opts) = result.get("configOptions").and_then(Value::as_array) {
        for opt in opts {
            let Some(slot) = config_slot(opt) else {
                continue;
            };
            let current = opt
                .get("currentValue")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned);
            let parsed_options: Vec<SelectOption> = opt
                .get("options")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|item| {
                            let value = item.get("value").and_then(Value::as_str)?.to_string();
                            let name = item
                                .get("name")
                                .and_then(Value::as_str)
                                .unwrap_or(&value)
                                .to_string();
                            let description = item
                                .get("description")
                                .and_then(Value::as_str)
                                .map(ToOwned::to_owned);
                            Some(SelectOption {
                                value,
                                name,
                                description,
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();

            match slot {
                "model" => {
                    state.model = current;
                    state.available_models = parsed_options;
                }
                "thought_level" => {
                    state.thought_level = current;
                    state.available_thought_levels = parsed_options;
                }
                _ => {
                    state.mode = current;
                    state.available_modes = parsed_options;
                }
            }
        }
    }

    // Fallback to top-level `models` / `modes` if `configOptions` was omitted.
    if state.available_models.is_empty()
        && let Some(models) = result.get("models")
    {
        state.model = models
            .get("currentModelId")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned);
        if let Some(arr) = models.get("availableModels").and_then(Value::as_array) {
            state.available_models = arr
                .iter()
                .filter_map(|m| {
                    let value = m.get("modelId").and_then(Value::as_str)?.to_string();
                    let name = m
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or(&value)
                        .to_string();
                    Some(SelectOption {
                        value,
                        name,
                        description: None,
                    })
                })
                .collect();
        }
    }

    if state.available_modes.is_empty()
        && let Some(modes) = result.get("modes")
    {
        state.mode = modes
            .get("currentModeId")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned);
        if let Some(arr) = modes.get("availableModes").and_then(Value::as_array) {
            state.available_modes = arr
                .iter()
                .filter_map(|m| {
                    let value = m.get("id").and_then(Value::as_str)?.to_string();
                    let name = m
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or(&value)
                        .to_string();
                    let description = m
                        .get("description")
                        .and_then(Value::as_str)
                        .map(ToOwned::to_owned);
                    Some(SelectOption {
                        value,
                        name,
                        description,
                    })
                })
                .collect();
        }
    }

    state
}

pub fn parse_tier_name(result: &Value) -> Option<String> {
    result
        .pointer("/_meta/antigravity/tier/name")
        .and_then(Value::as_str)
        .map(ToOwned::to_owned)
}

pub fn parse_turn_usage(val: &Value) -> Option<TurnUsage> {
    if !val.is_object() {
        return None;
    }
    Some(TurnUsage {
        input_tokens: val.get("inputTokens").and_then(Value::as_u64).unwrap_or(0),
        output_tokens: val.get("outputTokens").and_then(Value::as_u64).unwrap_or(0),
        cached_read_tokens: val
            .get("cachedReadTokens")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        cached_write_tokens: val
            .get("cachedWriteTokens")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        thought_tokens: val
            .get("thoughtTokens")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        total_tokens: val.get("totalTokens").and_then(Value::as_u64).unwrap_or(0),
    })
}

pub fn parse_tool_call(val: &Value) -> Option<ToolCallState> {
    let tool_call_id = val.get("toolCallId").and_then(Value::as_str)?.to_string();
    let title = val
        .get("title")
        .and_then(Value::as_str)
        .map(ToOwned::to_owned);
    // Some agents (Kimi) omit `name` on permission requests and only carry a human `title`.
    let name = val
        .get("name")
        .and_then(Value::as_str)
        .or(title.as_deref())
        .unwrap_or("tool")
        .to_string();
    let kind = val.get("kind").and_then(Value::as_str).map(ToOwned::to_owned);
    let status = val
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or("in_progress")
        .to_string();
    let locations = val
        .get("locations")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|loc| {
                    let path = loc.get("path").and_then(Value::as_str)?.to_string();
                    let line = loc.get("line").and_then(Value::as_u64);
                    Some(ToolLocation { path, line })
                })
                .collect()
        })
        .unwrap_or_default();

    let raw_input = val
        .get("rawInput")
        .or_else(|| val.get("args"))
        .cloned();
    let raw_output = extract_tool_output_text(val);
    let diff_preview = extract_diff_preview(val, raw_input.as_ref());

    Some(ToolCallState {
        tool_call_id,
        name,
        kind,
        title,
        status,
        locations,
        raw_input,
        raw_output,
        diff_preview,
    })
}

fn extract_tool_output_text(val: &Value) -> Option<String> {
    if let Some(s) = val.get("rawOutput").and_then(Value::as_str) {
        return Some(s.to_string());
    }
    if let Some(arr) = val.get("content").and_then(Value::as_array) {
        let mut parts = Vec::new();
        for item in arr {
            if let Some(text) = item.pointer("/content/text").and_then(Value::as_str) {
                parts.push(text.to_string());
            } else if let Some(text) = item.get("text").and_then(Value::as_str) {
                parts.push(text.to_string());
            }
        }
        if !parts.is_empty() {
            return Some(parts.join("\n"));
        }
    }
    val.get("rawOutput")
        .filter(|v| !v.is_null())
        .map(|v| serde_json::to_string_pretty(v).unwrap_or_default())
}

fn extract_diff_preview(val: &Value, raw_input: Option<&Value>) -> Option<String> {
    if let Some(arr) = val.get("content").and_then(Value::as_array) {
        for item in arr {
            if item.get("type").and_then(Value::as_str) == Some("diff") {
                let old_text = item.get("oldText").and_then(Value::as_str).unwrap_or("");
                let new_text = item.get("newText").and_then(Value::as_str).unwrap_or("");
                return Some(format_simple_diff(old_text, new_text));
            }
        }
    }
    if let Some(inp) = raw_input {
        let old = inp
            .get("Target")
            .or_else(|| inp.get("old_str"))
            .and_then(Value::as_str);
        let new = inp
            .get("Replacement")
            .or_else(|| inp.get("new_str"))
            .and_then(Value::as_str);
        if let (Some(o), Some(n)) = (old, new) {
            return Some(format_simple_diff(o, n));
        }
    }
    None
}

fn format_simple_diff(old_text: &str, new_text: &str) -> String {
    let mut out = String::new();
    for line in old_text.lines().take(30) {
        out.push_str("- ");
        out.push_str(line);
        out.push('\n');
    }
    for line in new_text.lines().take(30) {
        out.push_str("+ ");
        out.push_str(line);
        out.push('\n');
    }
    out
}

pub fn parse_session_update(params: &Value) -> Option<AgentEvent> {
    let update = params.get("update")?;
    let kind = update.get("sessionUpdate").and_then(Value::as_str)?;
    match kind {
        "session_info_update" => {
            let title = update.get("title").and_then(Value::as_str)?.to_string();
            Some(AgentEvent::TitleUpdated { title })
        }
        "available_commands_update" => {
            let commands = update
                .get("availableCommands")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|c| {
                            let name = c.get("name").and_then(Value::as_str)?.to_string();
                            let description = c
                                .get("description")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_string();
                            Some(SlashCommandInfo { name, description })
                        })
                        .collect()
                })
                .unwrap_or_default();
            Some(AgentEvent::AvailableCommands { commands })
        }
        "config_option_update" => {
            let config = parse_config_state(update);
            Some(AgentEvent::ConfigUpdated { config })
        }
        "user_message_chunk" => {
            let text = update
                .pointer("/content/text")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            Some(AgentEvent::UserMessageReplayed { text })
        }
        "agent_thought_chunk" => {
            let text = update
                .pointer("/content/text")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let message_id = update
                .get("messageId")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned);
            Some(AgentEvent::ThoughtDelta { text, message_id })
        }
        "agent_message_chunk" => {
            let text = update
                .pointer("/content/text")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let message_id = update
                .get("messageId")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned);
            Some(AgentEvent::MessageDelta { text, message_id })
        }
        "tool_call" | "tool_call_update" => {
            let tool_call = parse_tool_call(update)?;
            Some(AgentEvent::ToolCall { tool_call })
        }
        "usage_update" => {
            let used = update.get("used").and_then(Value::as_u64).unwrap_or(0);
            let size = update.get("size").and_then(Value::as_u64).unwrap_or(0);
            let turn_usage = update
                .pointer("/_meta/antigravity/turnUsage")
                .and_then(parse_turn_usage);
            Some(AgentEvent::UsageUpdated {
                context: ContextUsage { used, size },
                turn_usage,
            })
        }
        _ => None,
    }
}

pub fn parse_permission_request(id: RpcId, params: &Value) -> Option<PermissionRequest> {
    let session_id = params
        .get("sessionId")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let tool_call = parse_tool_call(params.get("toolCall")?)?;
    let options = params
        .get("options")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|o| {
                    let option_id = o.get("optionId").and_then(Value::as_str)?.to_string();
                    let name = o
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or(&option_id)
                        .to_string();
                    let kind = o.get("kind").and_then(Value::as_str).map(ToOwned::to_owned);
                    Some(PermissionOption {
                        option_id,
                        name,
                        kind,
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    Some(PermissionRequest {
        request_id: id,
        session_id,
        tool_call,
        options,
    })
}

pub fn parse_session_list(result: &Value) -> Vec<NativeSessionSummary> {
    result
        .get("sessions")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|item| {
                    let session_id = item.get("sessionId").and_then(Value::as_str)?.to_string();
                    let cwd = item
                        .get("cwd")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string();
                    let title = item
                        .get("title")
                        .and_then(Value::as_str)
                        .filter(|t| !t.is_empty())
                        .unwrap_or("Untitled")
                        .to_string();
                    let updated_at = item
                        .get("updatedAt")
                        .and_then(Value::as_str)
                        .map(ToOwned::to_owned);
                    Some(NativeSessionSummary {
                        session_id,
                        cwd,
                        title,
                        updated_at,
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_string_and_numeric_rpc_ids() {
        let req_line = r#"{"jsonrpc":"2.0","id":"1","method":"session/request_permission","params":{"sessionId":"s1","toolCall":{"toolCallId":"c1","name":"run_command","status":"pending"},"options":[{"optionId":"allow","name":"Allow","kind":"allow_once"}]}}"#;
        match parse_incoming_line(req_line).expect("parse request") {
            IncomingMessage::Request { id, method, params } => {
                assert_eq!(id, RpcId::String("1".to_string()));
                assert_eq!(method, "session/request_permission");
                let perm = parse_permission_request(id, &params).expect("parse perm");
                assert_eq!(perm.tool_call.name, "run_command");
                assert_eq!(perm.options.len(), 1);
            }
            other => panic!("expected request, got {other:?}"),
        }

        let res_line = r#"{"jsonrpc":"2.0","id":42,"result":{"stopReason":"end_turn"}}"#;
        match parse_incoming_line(res_line).expect("parse response") {
            IncomingMessage::Response { id, result, error } => {
                assert_eq!(id, RpcId::Number(42));
                assert!(error.is_none());
                assert_eq!(
                    result.unwrap().get("stopReason").and_then(Value::as_str),
                    Some("end_turn")
                );
            }
            other => panic!("expected response, got {other:?}"),
        }
    }

    #[test]
    fn parses_usage_update_separating_context_and_turn_usage() {
        let params = json!({
            "sessionId": "s1",
            "update": {
                "sessionUpdate": "usage_update",
                "used": 9955,
                "size": 1048576,
                "_meta": {
                    "antigravity": {
                        "turnUsage": {
                            "inputTokens": 9864,
                            "outputTokens": 91,
                            "cachedReadTokens": 120,
                            "thoughtTokens": 58,
                            "totalTokens": 9955
                        }
                    }
                }
            }
        });
        match parse_session_update(&params) {
            Some(AgentEvent::UsageUpdated {
                context,
                turn_usage,
            }) => {
                assert_eq!(context.used, 9955);
                assert_eq!(context.size, 1048576);
                let u = turn_usage.expect("turn usage");
                assert_eq!(u.input_tokens, 9864);
                assert_eq!(u.thought_tokens, 58);
            }
            other => panic!("unexpected event: {other:?}"),
        }
    }

    #[test]
    fn parses_config_options_for_model_thought_level_and_mode() {
        let payload = json!({
            "configOptions": [
                {
                    "id": "model",
                    "currentValue": "gemini-4-neon",
                    "options": [{"value": "gemini-4-neon", "name": "Gemini 4 Neon"}]
                },
                {
                    "id": "thought_level",
                    "currentValue": "high",
                    "options": [{"value": "low", "name": "Low"}, {"value": "high", "name": "High"}]
                },
                {
                    "id": "mode",
                    "currentValue": "default",
                    "options": [{"value": "default", "name": "Default"}, {"value": "auto", "name": "Auto"}]
                }
            ]
        });
        let cfg = parse_config_state(&payload);
        assert_eq!(cfg.model.as_deref(), Some("gemini-4-neon"));
        assert_eq!(cfg.thought_level.as_deref(), Some("high"));
        assert_eq!(cfg.mode.as_deref(), Some("default"));
        assert_eq!(cfg.available_thought_levels.len(), 2);
    }

    #[test]
    fn parses_kimi_config_options_keyed_by_category_and_thinking_id() {
        let payload = json!({
            "configOptions": [
                {"type": "select", "id": "model", "category": "model", "currentValue": "kimi-code/k3.2-flash",
                 "options": [{"value": "kimi-code/k3", "name": "K3"}, {"value": "kimi-code/k3.2-flash", "name": "K3.2 Flash"}]},
                {"type": "select", "id": "thinking", "category": "thought_level", "currentValue": "high",
                 "options": [{"value": "low", "name": "Thinking Low"}, {"value": "high", "name": "Thinking High"}]},
                {"type": "select", "id": "mode", "category": "mode", "currentValue": "default",
                 "options": [{"value": "default", "name": "Default", "description": "Manual approvals."}, {"value": "yolo", "name": "YOLO"}]}
            ]
        });
        let cfg = parse_config_state(&payload);
        assert_eq!(cfg.model.as_deref(), Some("kimi-code/k3.2-flash"));
        assert_eq!(cfg.available_models.len(), 2);
        assert_eq!(cfg.thought_level.as_deref(), Some("high"));
        assert_eq!(cfg.available_thought_levels.len(), 2);
        assert_eq!(cfg.mode.as_deref(), Some("default"));
        assert_eq!(cfg.available_modes[1].description.as_deref(), None);
        assert_eq!(cfg.available_modes[0].description.as_deref(), Some("Manual approvals."));
    }

    #[test]
    fn kimi_permission_tool_call_without_name_falls_back_to_title() {
        let params = json!({
            "sessionId": "s1",
            "options": [
                {"optionId": "approve_once", "name": "Approve once", "kind": "allow_once"},
                {"optionId": "approve_always", "name": "Approve for this session", "kind": "allow_always"},
                {"optionId": "reject", "name": "Reject", "kind": "reject_once"}
            ],
            "toolCall": {"toolCallId": "0:tool_x", "title": "Bash", "content": [{"type": "content", "content": {"type": "text", "text": "Requesting approval to Running: ls"}}]}
        });
        let perm = parse_permission_request(RpcId::Number(7), &params).expect("permission");
        assert_eq!(perm.tool_call.name, "Bash");
        assert_eq!(perm.tool_call.title.as_deref(), Some("Bash"));
        assert_eq!(perm.tool_call.status, "in_progress");
        assert_eq!(perm.options.len(), 3);
        assert!(perm.options[0].decision_kind().is_allow());
        assert!(perm.options[1].decision_kind().is_allow());
        assert!(perm.options[2].decision_kind().is_reject());
        assert_eq!(
            perm.tool_call.raw_output.as_deref(),
            Some("Requesting approval to Running: ls")
        );
    }

    #[test]
    fn kimi_session_list_tolerates_null_title() {
        let res = json!({"sessions": [{"sessionId": "session_1", "cwd": "/tmp/x", "title": null, "updatedAt": "2026-12-28T09:40:56.751Z"}], "nextCursor": null});
        let list = parse_session_list(&res);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].title, "Untitled");
        assert_eq!(list[0].updated_at.as_deref(), Some("2026-12-28T09:40:56.751Z"));
    }
}
