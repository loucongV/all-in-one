//! Translates Claude Code `--output-format stream-json` lines into workbench [`AgentEvent`]s.
//!
//! Shape recap (Claude Code 2.1): a turn emits `stream_event` (Anthropic API deltas:
//! `thinking_delta` / `text_delta` / `input_json_delta`), then one `assistant` line per final
//! content block (`thinking` / `text` / `tool_use`), `user` lines carrying `tool_result` +
//! structured `tool_use_result`, and a final `result` line with `usage` / `modelUsage`.
//! Permissions arrive as `control_request{subtype:"can_use_tool"}` answered by
//! `control_response{behavior:"allow"|"deny"}`.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use aio_agent::*;
use serde_json::{Value, json};

use crate::commands;

/// Outcome of a client-bound `control_request`; the process layer answers unsupported
/// subtypes with an error response so Claude Code never blocks on the client.
pub enum ControlOutcome {
    Events(Vec<AgentEvent>),
    Unsupported,
}

pub struct Stream {
    pub session_id: Option<String>,
    /// `true` until the first `system/init` reveals the id of a freshly created session.
    pub awaiting_session_id: bool,
    pub turn_active: bool,
    saw_output: bool,
    cancel_requested: bool,
    compacting: bool,
    /// `true` once `initialize` already delivered described slash commands so bare
    /// `system/init.slash_commands` names don't clobber descriptions.
    has_described_commands: bool,
    /// `request_id` → (`tool_use_id`, raw tool input) for in-flight `can_use_tool` requests.
    approvals: HashMap<String, (String, Value)>,
    /// Tool metadata remembered from `tool_use` so the matching `tool_result` completes the
    /// same timeline card with identical name / title / raw input.
    tools: HashMap<String, ToolCallState>,
    /// Per API message id and block kind: distinct content block indices that already streamed
    /// as deltas, so final `assistant` blocks never duplicate deltas or swallow unstreamed blocks.
    streamed: HashMap<(String, &'static str), HashSet<u64>>,
    seen: HashMap<(String, &'static str), usize>,
    context_used: Option<u64>,
    context_size: Option<u64>,
    config: Arc<Mutex<SessionConfigState>>,
}

impl Default for Stream {
    fn default() -> Self {
        Self::new(false, Arc::new(Mutex::new(commands::options())))
    }
}

impl Stream {
    pub fn new(awaiting_session_id: bool, config: Arc<Mutex<SessionConfigState>>) -> Self {
        Self {
            session_id: None,
            awaiting_session_id,
            turn_active: false,
            saw_output: false,
            cancel_requested: false,
            compacting: false,
            has_described_commands: false,
            approvals: HashMap::new(),
            tools: HashMap::new(),
            streamed: HashMap::new(),
            seen: HashMap::new(),
            context_used: None,
            context_size: None,
            config,
        }
    }

    pub fn mark_described_commands(&mut self) {
        self.has_described_commands = true;
    }

    pub fn begin_turn(&mut self, compacting: bool) {
        self.turn_active = true;
        self.saw_output = false;
        self.cancel_requested = false;
        self.compacting = compacting;
        self.streamed.clear();
        self.seen.clear();
        self.tools.clear();
    }

    pub fn note_cancel(&mut self) {
        self.cancel_requested = true;
    }

    pub fn handle(&mut self, message: &Value) -> Vec<AgentEvent> {
        match message["type"].as_str() {
            Some("system") => self.on_system(message),
            Some("stream_event") => self.on_stream_event(message),
            Some("assistant") => self.on_assistant(message),
            Some("user") => self.on_user(message),
            Some("result") => self.on_result(message),
            _ => Vec::new(),
        }
    }

    fn on_system(&mut self, message: &Value) -> Vec<AgentEvent> {
        if message["subtype"] != "init" {
            return Vec::new();
        }
        let mut events = Vec::new();
        if let Some(session_id) = message["session_id"].as_str().filter(|s| !s.is_empty()) {
            let first = self.session_id.is_none();
            self.session_id = Some(session_id.to_owned());
            if first && self.awaiting_session_id {
                // A fresh session id only exists once Claude Code has started the first turn.
                self.awaiting_session_id = false;
                events.push(AgentEvent::SessionPersisted {
                    session_id: session_id.to_owned(),
                });
            }
        }
        let config_snapshot = {
            let mut config = self.config.lock().unwrap_or_else(|e| e.into_inner());
            if config.available_modes.is_empty() {
                *config = commands::options();
            }
            if let Some(model) = message["model"].as_str().filter(|m| !m.is_empty()) {
                config.model = Some(model.to_owned());
                if !config.available_models.iter().any(|m| m.value == model) {
                    config.available_models.push(SelectOption {
                        value: model.to_owned(),
                        name: format!("当前 ({model})"),
                        description: Some("Claude Code 当前实际使用的模型".into()),
                    });
                }
            }
            if let Some(mode) = message["permissionMode"].as_str().filter(|m| !m.is_empty()) {
                config.mode = Some(mode.to_owned());
            }
            config.clone()
        };
        if !self.has_described_commands
            && let Some(slash_commands) = message["slash_commands"].as_array()
        {
            // Command names are reported bare; the workbench adds the leading `/` itself.
            events.push(AgentEvent::AvailableCommands {
                commands: slash_commands
                    .iter()
                    .filter_map(|c| c.as_str())
                    .map(|name| SlashCommandInfo {
                        name: name.trim_start_matches('/').to_owned(),
                        description: String::new(),
                    })
                    .collect(),
            });
        }
        events.push(AgentEvent::ConfigUpdated {
            config: config_snapshot,
        });
        events
    }

    fn on_stream_event(&mut self, message: &Value) -> Vec<AgentEvent> {
        let event = &message["event"];
        match event["type"].as_str() {
            Some("message_start") => {
                let usage = &event["message"]["usage"];
                let input = usage["input_tokens"].as_u64().unwrap_or(0);
                let cache_read = usage["cache_read_input_tokens"].as_u64().unwrap_or(0);
                let cache_write = usage["cache_creation_input_tokens"].as_u64().unwrap_or(0);
                self.context_used = Some(input + cache_read + cache_write);
                Vec::new()
            }
            Some("content_block_delta") => {
                let (kind, text) = match event["delta"]["type"].as_str() {
                    Some("text_delta") => ("text", event["delta"]["text"].as_str()),
                    Some("thinking_delta") => ("thinking", event["delta"]["thinking"].as_str()),
                    _ => return Vec::new(),
                };
                let Some(text) = text.filter(|t| !t.is_empty()) else {
                    return Vec::new();
                };
                let id = message["api_message_id"]
                    .as_str()
                    .or_else(|| event.pointer("/message/id").and_then(Value::as_str))
                    .unwrap_or_default()
                    .to_owned();
                let block_idx = event["index"].as_u64().unwrap_or(0);
                self.streamed
                    .entry((id.clone(), kind))
                    .or_default()
                    .insert(block_idx);
                self.saw_output = true;
                vec![if kind == "thinking" {
                    AgentEvent::ThoughtDelta {
                        text: text.to_owned(),
                        message_id: Some(id),
                    }
                } else {
                    AgentEvent::MessageDelta {
                        text: text.to_owned(),
                        message_id: Some(id),
                    }
                }]
            }
            _ => Vec::new(),
        }
    }

    fn on_assistant(&mut self, message: &Value) -> Vec<AgentEvent> {
        let mut events = Vec::new();
        let api_message = &message["message"];
        let api_id = api_message["id"].as_str().unwrap_or_default().to_owned();
        for block in api_message["content"].as_array().into_iter().flatten() {
            match block["type"].as_str() {
                Some(kind @ ("text" | "thinking")) => {
                    let key = (api_id.clone(), if kind == "text" { "text" } else { "thinking" });
                    let seen = self.seen.entry(key.clone()).or_default();
                    *seen += 1;
                    let streamed_count = self.streamed.get(&key).map_or(0, HashSet::len);
                    if *seen <= streamed_count {
                        continue;
                    }
                    let Some(text) = block[kind].as_str().filter(|t| !t.is_empty()) else {
                        continue;
                    };
                    self.saw_output = true;
                    events.push(if kind == "thinking" {
                        AgentEvent::ThoughtDelta {
                            text: text.to_owned(),
                            message_id: Some(api_id.clone()),
                        }
                    } else {
                        AgentEvent::MessageDelta {
                            text: text.to_owned(),
                            message_id: Some(api_id.clone()),
                        }
                    });
                }
                Some("tool_use") => {
                    if let Some(tool_call) = tool_use_block(block) {
                        self.tools
                            .insert(tool_call.tool_call_id.clone(), tool_call.clone());
                        self.saw_output = true;
                        events.push(AgentEvent::ToolCall { tool_call });
                    }
                }
                _ => {}
            }
        }
        events
    }

    fn on_user(&mut self, message: &Value) -> Vec<AgentEvent> {
        let mut events = Vec::new();
        let Some(content) = message.pointer("/message/content").and_then(Value::as_array) else {
            return events;
        };
        for block in content {
            if block["type"] != "tool_result" {
                continue;
            }
            let Some(tool_use_id) = block["tool_use_id"].as_str() else {
                continue;
            };
            let mut tool_call = self
                .tools
                .remove(tool_use_id)
                .unwrap_or_else(|| ToolCallState::default_tool(tool_use_id));
            tool_call.status = if block["is_error"] == true {
                "failed".into()
            } else {
                "completed".into()
            };
            tool_call.raw_output = Some(tool_result_text(block, &message["tool_use_result"]));
            if let Some(diff) = structured_patch(&message["tool_use_result"]) {
                tool_call.diff_preview = Some(diff);
            }
            events.push(AgentEvent::ToolCall { tool_call });
        }
        events
    }

    fn on_result(&mut self, message: &Value) -> Vec<AgentEvent> {
        let interrupted = self.cancel_requested;
        self.turn_active = false;
        let compacted = std::mem::take(&mut self.compacting);
        let mut events: Vec<AgentEvent> = self
            .approvals
            .drain()
            .map(|(request_id, _)| AgentEvent::PermissionResolved {
                request_id: RpcId::String(request_id),
                option_id: "cancel".into(),
            })
            .collect();
        let usage = result_usage(&message["usage"]);
        let size = message["modelUsage"]
            .as_object()
            .and_then(|m| m.values().next())
            .and_then(|v| v["contextWindow"].as_u64())
            .or(self.context_size);
        self.context_size = size;
        events.push(AgentEvent::UsageUpdated {
            context: ContextUsage {
                used: self.context_used.unwrap_or(usage.total_tokens),
                size: size.unwrap_or(0),
            },
            turn_usage: Some(usage),
        });
        match message["subtype"].as_str() {
            Some("success") => {
                let stop_reason = if compacted {
                    "compacted"
                } else {
                    message["stop_reason"].as_str().unwrap_or("end_turn")
                };
                events.push(AgentEvent::TurnFinished {
                    stop_reason: stop_reason.to_owned(),
                    usage: Some(usage),
                    empty_reply: !compacted && !self.saw_output && stop_reason == "end_turn",
                });
            }
            Some("error_during_execution") if interrupted => events.push(AgentEvent::TurnFinished {
                stop_reason: "cancelled".into(),
                usage: Some(usage),
                empty_reply: false,
            }),
            Some(other) => {
                let detail = message["errors"]
                    .as_array()
                    .map(|errs| {
                        errs.iter()
                            .filter_map(Value::as_str)
                            .collect::<Vec<_>>()
                            .join("; ")
                    })
                    .filter(|s| !s.is_empty())
                    .map(|s| format!(": {s}"))
                    .unwrap_or_default();
                events.push(AgentEvent::Error {
                    message: format!("Claude Code 轮次失败 ({other}){detail}"),
                });
                events.push(AgentEvent::TurnFinished {
                    stop_reason: "error".into(),
                    usage: Some(usage),
                    empty_reply: false,
                });
            }
            None => {}
        }
        self.cancel_requested = false;
        events
    }

    pub fn on_control_request(&mut self, message: &Value) -> ControlOutcome {
        let Some(request_id) = message["request_id"].as_str() else {
            return ControlOutcome::Unsupported;
        };
        let request = &message["request"];
        if request["subtype"] != "can_use_tool" {
            return ControlOutcome::Unsupported;
        }
        let Some(mut tool_call) = tool_use_block(&json!({
            "type": "tool_use",
            "id": request["tool_use_id"],
            "name": request["tool_name"],
            "input": request["input"],
        })) else {
            return ControlOutcome::Unsupported;
        };
        tool_call.title = request["description"]
            .as_str()
            .filter(|s| !s.is_empty())
            .or(tool_call.title.as_deref())
            .map(str::to_owned);
        tool_call.status = "pending".into();
        self.approvals.insert(
            request_id.to_owned(),
            (tool_call.tool_call_id.clone(), request["input"].clone()),
        );
        ControlOutcome::Events(vec![AgentEvent::PermissionRequested {
            request: PermissionRequest {
                request_id: RpcId::String(request_id.to_owned()),
                session_id: self.session_id.clone().unwrap_or_default(),
                tool_call,
                options: vec![
                    PermissionOption {
                        option_id: "allow".into(),
                        name: "允许".into(),
                        kind: Some("allow_once".into()),
                    },
                    PermissionOption {
                        option_id: "deny".into(),
                        name: "拒绝".into(),
                        kind: Some("reject_once".into()),
                    },
                ],
            },
        }])
    }

    pub fn resolve_approval(&mut self, request_id: &str) -> Option<Value> {
        self.approvals.remove(request_id).map(|(_, input)| input)
    }
}

trait DefaultTool: Sized {
    fn default_tool(id: &str) -> Self;
}

impl DefaultTool for ToolCallState {
    fn default_tool(id: &str) -> Self {
        Self {
            tool_call_id: id.to_owned(),
            name: "tool".into(),
            kind: None,
            title: None,
            status: String::new(),
            locations: Vec::new(),
            raw_input: None,
            raw_output: None,
            diff_preview: None,
        }
    }
}

fn tool_use_block(block: &Value) -> Option<ToolCallState> {
    let tool_call_id = block["id"].as_str()?.to_owned();
    let name = block["name"].as_str().unwrap_or("tool").to_owned();
    let input = block.get("input").cloned().unwrap_or(Value::Null);
    let title = input["description"]
        .as_str()
        .filter(|s| !s.is_empty())
        .or_else(|| input["file_path"].as_str())
        .or_else(|| input["command"].as_str())
        .map(str::to_owned);
    let locations = input["file_path"]
        .as_str()
        .filter(|p| !p.is_empty())
        .map(|path| {
            vec![ToolLocation {
                path: path.to_owned(),
                line: None,
            }]
        })
        .unwrap_or_default();
    let kind = match name.as_str() {
        "Edit" | "Write" | "NotebookEdit" | "MultiEdit" => "edit",
        "Read" | "Glob" | "Grep" | "LS" => "read",
        "Bash" | "PowerShell" => "execute",
        "Task" | "Agent" => "agent",
        "WebSearch" | "WebFetch" => "search",
        _ => "other",
    }
    .to_owned();
    let diff_preview = edit_diff(&input);
    Some(ToolCallState {
        tool_call_id,
        name,
        kind: Some(kind),
        title,
        status: "in_progress".into(),
        locations,
        raw_input: Some(input),
        raw_output: None,
        diff_preview,
    })
}

/// Previews Edit/Write payloads as a unified `-old / +new` snippet before the tool runs.
fn edit_diff(input: &Value) -> Option<String> {
    let (old, new) = match input["old_string"].as_str() {
        Some(old) => (old, input["new_string"].as_str().unwrap_or("")),
        None => ("", input["content"].as_str()?),
    };
    if old.is_empty() && new.is_empty() {
        return None;
    }
    let mut out = String::new();
    for line in old.lines().take(30) {
        out.push_str("- ");
        out.push_str(line);
        out.push('\n');
    }
    for line in new.lines().take(30) {
        out.push_str("+ ");
        out.push_str(line);
        out.push('\n');
    }
    Some(out)
}

fn tool_result_text(block: &Value, structured: &Value) -> String {
    let mut parts = Vec::new();
    match block.get("content") {
        Some(Value::String(s)) if !s.is_empty() => parts.push(s.clone()),
        Some(Value::Array(items)) => {
            for item in items {
                if let Some(text) = item["text"].as_str() {
                    parts.push(text.to_owned());
                }
            }
        }
        _ => {}
    }
    if parts.is_empty() {
        match structured["type"].as_str() {
            Some("create") => {
                if let Some(path) = structured["filePath"].as_str() {
                    parts.push(format!("已创建文件 {path}"));
                }
            }
            Some("update") => {
                if let Some(path) = structured["filePath"].as_str() {
                    parts.push(format!("已修改文件 {path}"));
                }
            }
            _ => {
                if let Some(stdout) = structured["stdout"].as_str() {
                    parts.push(stdout.to_owned());
                }
                if let Some(stderr) = structured["stderr"].as_str()
                    && !stderr.is_empty()
                {
                    parts.push(format!("[stderr] {stderr}"));
                }
            }
        }
    }
    if structured["interrupted"] == true {
        parts.push("[已中断]".into());
    }
    parts.join("\n")
}

/// Renders the `structuredPatch` hunks Claude Code attaches to Edit/Write results.
fn structured_patch(structured: &Value) -> Option<String> {
    let hunks = structured["structuredPatch"].as_array()?;
    let mut out = String::new();
    for hunk in hunks {
        for line in hunk["lines"].as_array().into_iter().flatten() {
            if let Some(text) = line.as_str() {
                out.push_str(text);
                out.push('\n');
            }
        }
    }
    (!out.is_empty()).then_some(out)
}

pub fn result_usage(usage: &Value) -> TurnUsage {
    let count = |key: &str| usage[key].as_u64().unwrap_or(0);
    let input = count("input_tokens");
    let cache_read = count("cache_read_input_tokens");
    let cache_write = count("cache_creation_input_tokens");
    let output = count("output_tokens");
    let thought = usage["output_tokens_details"]["thinking_tokens"]
        .as_u64()
        .unwrap_or(0);
    TurnUsage {
        input_tokens: input,
        output_tokens: output,
        cached_read_tokens: cache_read,
        cached_write_tokens: cache_write,
        thought_tokens: thought,
        total_tokens: input + cache_read + cache_write + output,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn last_config(events: &[AgentEvent]) -> SessionConfigState {
        events
            .iter()
            .rev()
            .find_map(|e| match e {
                AgentEvent::ConfigUpdated { config } => Some(config.clone()),
                _ => None,
            })
            .expect("config update event")
    }

    #[test]
    fn result_usage_sums_all_input_buckets() {
        let usage = json!({"input_tokens": 10, "cache_read_input_tokens": 100, "cache_creation_input_tokens": 5, "output_tokens": 7, "output_tokens_details": {"thinking_tokens": 3}});
        let u = result_usage(&usage);
        assert_eq!(u.input_tokens, 10);
        assert_eq!(u.cached_read_tokens, 100);
        assert_eq!(u.cached_write_tokens, 5);
        assert_eq!(u.output_tokens, 7);
        assert_eq!(u.thought_tokens, 3);
        assert_eq!(u.total_tokens, 122);
    }

    #[test]
    fn tool_use_block_derives_title_locations_kind_and_edit_diff() {
        let edit = tool_use_block(&json!({"type":"tool_use","id":"toolu_1","name":"Edit","input":{"file_path":"/a/b.rs","old_string":"fn old(){}","new_string":"fn new(){}"}})).unwrap();
        assert_eq!(edit.name, "Edit");
        assert_eq!(edit.kind.as_deref(), Some("edit"));
        assert_eq!(edit.locations[0].path, "/a/b.rs");
        assert_eq!(edit.title.as_deref(), Some("/a/b.rs"));
        let diff = edit.diff_preview.unwrap();
        assert!(diff.contains("- fn old(){}"));
        assert!(diff.contains("+ fn new(){}"));

        let bash = tool_use_block(&json!({"type":"tool_use","id":"toolu_2","name":"Bash","input":{"command":"ls -la","description":"List files"}})).unwrap();
        assert_eq!(bash.title.as_deref(), Some("List files"));
        assert_eq!(bash.kind.as_deref(), Some("execute"));
        assert!(bash.diff_preview.is_none());
    }

    #[test]
    fn tool_result_text_prefers_content_and_falls_back_to_structured_stdout() {
        let block = json!({"type":"tool_result","tool_use_id":"t","content":"hello","is_error":false});
        assert_eq!(tool_result_text(&block, &Value::Null), "hello");
        let block = json!({"type":"tool_result","tool_use_id":"t","content":[{"type":"text","text":"a"},{"type":"text","text":"b"}]});
        assert_eq!(tool_result_text(&block, &Value::Null), "a\nb");
        let block = json!({"type":"tool_result","tool_use_id":"t","content":""});
        let structured = json!({"stdout":"out","stderr":"err","interrupted":false});
        assert_eq!(tool_result_text(&block, &structured), "out\n[stderr] err");
        let structured = json!({"type":"create","filePath":"/x.txt","content":"k"});
        assert_eq!(tool_result_text(&block, &structured), "已创建文件 /x.txt");
    }

    #[test]
    fn structured_patch_renders_lines_with_markers() {
        let structured = json!({"structuredPatch":[{"oldStart":1,"lines":["-old","+new"," ctx"]}]});
        assert_eq!(structured_patch(&structured).unwrap(), "-old\n+new\n ctx\n");
    }

    #[test]
    fn init_publishes_fresh_session_id_once_and_tracks_model_and_mode() {
        let mut stream = Stream {
            awaiting_session_id: true,
            ..Default::default()
        };
        let init = json!({"type":"system","subtype":"init","session_id":"s1","model":"glm-5.4[1m]","permissionMode":"default","slash_commands":["compact","clear"]});
        let events = stream.handle(&init);
        assert!(matches!(events[0], AgentEvent::SessionPersisted { ref session_id } if session_id == "s1"));
        assert!(events.iter().any(|e| matches!(e, AgentEvent::AvailableCommands { commands } if commands.iter().any(|c| c.name == "compact"))));
        let cfg = last_config(&events);
        assert_eq!(cfg.model.as_deref(), Some("glm-5.4[1m]"));
        assert!(cfg.available_models.iter().any(|m| m.value == "glm-5.4[1m]"));
        assert_eq!(cfg.mode.as_deref(), Some("default"));

        let again = stream.handle(&json!({"type":"system","subtype":"init","session_id":"s1","model":"haiku","permissionMode":"plan"}));
        assert!(!again.iter().any(|e| matches!(e, AgentEvent::SessionPersisted { .. })));
        assert_eq!(last_config(&again).mode.as_deref(), Some("plan"));
    }

    #[test]
    fn final_assistant_text_is_not_duplicated_after_streamed_deltas() {
        let mut stream = Stream::default();
        stream.begin_turn(false);
        let deltas = json!({"type":"stream_event","api_message_id":"msg_1","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"Hel"}}});
        assert_eq!(stream.handle(&deltas).len(), 1);
        let deltas = json!({"type":"stream_event","api_message_id":"msg_1","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"lo"}}});
        assert_eq!(stream.handle(&deltas).len(), 1);
        let final_text = json!({"type":"assistant","message":{"id":"msg_1","content":[{"type":"text","text":"Hello"}]}});
        assert!(stream.handle(&final_text).is_empty(), "streamed block must not be re-emitted");

        let unstreamed = json!({"type":"assistant","message":{"id":"msg_2","content":[{"type":"text","text":"Second block"}]}});
        let events = stream.handle(&unstreamed);
        assert!(matches!(&events[0], AgentEvent::MessageDelta { text, message_id: Some(id) } if text == "Second block" && id == "msg_2"));
    }

    #[test]
    fn tool_use_then_tool_result_completes_the_same_card() {
        let mut stream = Stream::default();
        stream.begin_turn(false);
        let use_ev = json!({"type":"assistant","message":{"id":"m","content":[{"type":"tool_use","id":"toolu_9","name":"Bash","input":{"command":"echo hi","description":"Say hi"}}]}});
        let events = stream.handle(&use_ev);
        let Some(AgentEvent::ToolCall { tool_call }) = events.first() else {
            panic!("expected tool call");
        };
        assert_eq!(tool_call.tool_call_id, "toolu_9");
        assert_eq!(tool_call.status, "in_progress");
        let result_ev = json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"toolu_9","content":"hi","is_error":false}]},"tool_use_result":{"stdout":"hi","stderr":""}});
        let events = stream.handle(&result_ev);
        let Some(AgentEvent::ToolCall { tool_call }) = events.first() else {
            panic!("expected tool completion");
        };
        assert_eq!(tool_call.status, "completed");
        assert_eq!(tool_call.name, "Bash");
        assert_eq!(tool_call.title.as_deref(), Some("Say hi"));
        assert_eq!(tool_call.raw_output.as_deref(), Some("hi"));
    }

    #[test]
    fn result_maps_interrupt_and_failure_to_turn_outcomes() {
        let mut stream = Stream::default();
        stream.begin_turn(false);
        stream.note_cancel();
        let events = stream.handle(&json!({"type":"result","subtype":"error_during_execution","stop_reason":null,"usage":{"input_tokens":1,"output_tokens":2}}));
        assert!(matches!(events.last(), Some(AgentEvent::TurnFinished { stop_reason, .. }) if stop_reason == "cancelled"));

        let mut stream = Stream::default();
        stream.begin_turn(false);
        let events = stream.handle(&json!({"type":"result","subtype":"error_max_turns","errors":["max turns"],"usage":{}}));
        assert!(events.iter().any(|e| matches!(e, AgentEvent::Error { message } if message.contains("error_max_turns") && message.contains("max turns"))));
        assert!(matches!(events.last(), Some(AgentEvent::TurnFinished { stop_reason, .. }) if stop_reason == "error"));

        let mut stream = Stream::default();
        stream.begin_turn(true);
        let events = stream.handle(&json!({"type":"result","subtype":"success","stop_reason":"end_turn","usage":{},"modelUsage":{"m":{"contextWindow":200000}}}));
        assert!(matches!(events.last(), Some(AgentEvent::TurnFinished { stop_reason, .. }) if stop_reason == "compacted"));
        assert!(events.iter().any(|e| matches!(e, AgentEvent::UsageUpdated { context, .. } if context.size == 200000)));
    }

    #[test]
    fn can_use_tool_builds_permission_request_with_allow_and_deny() {
        let mut stream = Stream {
            session_id: Some("s1".into()),
            ..Default::default()
        };
        let req = json!({"type":"control_request","request_id":"req_1","request":{"subtype":"can_use_tool","tool_name":"Write","display_name":"Write","input":{"file_path":"/tmp/x.txt","content":"k"},"description":"x.txt","tool_use_id":"toolu_1"}});
        let ControlOutcome::Events(events) = stream.on_control_request(&req) else {
            panic!("expected permission events");
        };
        let Some(AgentEvent::PermissionRequested { request }) = events.first() else {
            panic!("expected permission request");
        };
        assert_eq!(request.session_id, "s1");
        assert_eq!(request.tool_call.tool_call_id, "toolu_1");
        assert_eq!(request.tool_call.name, "Write");
        assert_eq!(request.tool_call.status, "pending");
        assert_eq!(request.options.len(), 2);
        assert_eq!(request.select_allow_option_id().as_deref(), Some("allow"));
        assert_eq!(request.select_reject_option_id().as_deref(), Some("deny"));
        let input = stream.resolve_approval("req_1").expect("pending approval");
        assert_eq!(input["file_path"], "/tmp/x.txt");
        assert!(stream.resolve_approval("req_1").is_none());

        let other = json!({"type":"control_request","request_id":"req_2","request":{"subtype":"hook_callback"}});
        assert!(matches!(stream.on_control_request(&other), ControlOutcome::Unsupported));
    }

    #[test]
    fn multi_delta_first_block_does_not_suppress_unstreamed_second_block() {
        let mut stream = Stream::default();
        stream.begin_turn(false);
        // Block 0 streams across 3 delta chunks.
        for chunk in ["hello", " ", "world"] {
            let evs = stream.handle(&json!({
                "type": "stream_event",
                "api_message_id": "msg_1",
                "event": {
                    "type": "content_block_delta",
                    "index": 0,
                    "delta": { "type": "text_delta", "text": chunk }
                }
            }));
            assert_eq!(evs.len(), 1);
        }
        // Final assistant carries block 0 (already streamed) + block 1 (never streamed).
        let final_evs = stream.handle(&json!({
            "type": "assistant",
            "message": {
                "id": "msg_1",
                "content": [
                    { "type": "text", "text": "hello world" },
                    { "type": "text", "text": "second block" }
                ]
            }
        }));
        assert_eq!(final_evs.len(), 1);
        assert!(matches!(
            &final_evs[0],
            AgentEvent::MessageDelta { text, .. } if text == "second block"
        ));
    }
}
