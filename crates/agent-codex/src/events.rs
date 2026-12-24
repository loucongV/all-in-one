use std::collections::{HashMap, HashSet};

use aio_agent::*;
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};

use crate::rpc::Rpc;

#[derive(Default)]
pub struct Stream {
    pub thread: Option<String>,
    turn: Option<String>,
    pub starting: bool,
    compacting: bool,
    cancel_requested: bool,
    streamed: HashSet<String>,
    approvals: HashMap<RpcId, Vec<PermissionOption>>,
    saw_output: bool,
    usage: Option<TurnUsage>,
    total: Option<TurnUsage>,
}

impl Stream {
    pub fn start_compaction(&mut self) {
        self.starting = true;
        self.compacting = true;
    }

    pub fn clear_compaction(&mut self) {
        self.starting = false;
        self.compacting = false;
        self.cancel_requested = false;
    }

    pub fn cancel(&mut self, rpc: &Rpc, thread: &str) -> Result<()> {
        if let Some(turn) = &self.turn {
            rpc.interrupt(thread, turn)?;
        } else if self.starting {
            self.cancel_requested = true;
        }
        Ok(())
    }

    pub fn approve(&mut self, rpc: &Rpc, id: RpcId, decision: &str) -> Result<()> {
        let choices = self.approvals.get(&id).context("审批已失效")?;
        ensure!(
            choices.iter().any(|opt| opt.option_id == decision),
            "无效的审批选项"
        );
        rpc.send(json!({"id":id, "result":{"decision":decision}}))?;
        self.approvals.remove(&id);
        let _ = rpc.events.send(AgentEvent::PermissionResolved {
            request_id: id,
            option_id: decision.into(),
        });
        Ok(())
    }

    pub fn dispatch(&mut self, rpc: &Rpc, method: &str, params: &Value, id: &Value) {
        let matched_thread = self
            .thread
            .as_deref()
            .filter(|thread| params["threadId"].as_str() == Some(*thread))
            .map(str::to_owned);
        if !id.is_null() {
            if let Some(ref thread_id) = matched_thread
                && matches!(
                    method,
                    "item/commandExecution/requestApproval" | "item/fileChange/requestApproval"
                )
                && let Ok(request_id) = serde_json::from_value(id.clone())
            {
                let request = approval(request_id, thread_id, method, params);
                if !request.options.is_empty() {
                    self.approvals
                        .insert(request.request_id.clone(), request.options.clone());
                    let _ = rpc.events.send(AgentEvent::PermissionRequested { request });
                    return;
                }
            }
            let _ = rpc.send(
                json!({"id":id,"error":{"code":-32601,"message":"Unsupported client request"}}),
            );
            return;
        }
        let Some(thread_id) = matched_thread else {
            return;
        };
        let event = match method {
            "turn/started" => {
                // App Server creates a durable rollout only once the first turn starts.
                let _ = rpc.events.send(AgentEvent::SessionPersisted {
                    session_id: thread_id.clone(),
                });
                self.starting = false;
                self.turn = params["turn"]["id"].as_str().map(str::to_owned);
                self.streamed.clear();
                self.saw_output = false;
                self.usage = None;
                if std::mem::take(&mut self.cancel_requested)
                    && let Some(turn) = &self.turn
                {
                    let _ = rpc.interrupt(&thread_id, turn);
                }
                return;
            }
            "thread/name/updated" => AgentEvent::TitleUpdated {
                title: params["threadName"].as_str().unwrap_or_default().into(),
            },
            "item/agentMessage/delta"
            | "item/reasoning/summaryTextDelta"
            | "item/reasoning/textDelta" => {
                let Some(text) = params["delta"].as_str().filter(|s| !s.is_empty()) else {
                    return;
                };
                let message_id = params["itemId"].as_str().map(str::to_owned);
                if let Some(key) = &message_id {
                    self.streamed.insert(key.clone());
                }
                if method == "item/agentMessage/delta" {
                    self.saw_output = true;
                    AgentEvent::MessageDelta {
                        text: text.into(),
                        message_id,
                    }
                } else {
                    AgentEvent::ThoughtDelta {
                        text: text.into(),
                        message_id,
                    }
                }
            }
            "item/started" | "item/completed" => {
                let item = &params["item"];
                if matches!(
                    item["type"].as_str(),
                    Some("agentMessage" | "reasoning" | "userMessage")
                ) && (method == "item/started"
                    || item["type"] == "userMessage"
                    || item["id"]
                        .as_str()
                        .is_some_and(|id| self.streamed.contains(id)))
                {
                    return;
                }
                let Some(event) = replay_item(item) else {
                    return;
                };
                self.saw_output |= matches!(
                    event,
                    AgentEvent::MessageDelta { .. } | AgentEvent::ToolCall { .. }
                );
                event
            }
            "thread/tokenUsage/updated" => {
                let tokens = &params["tokenUsage"];
                let last = usage(&tokens["last"]);
                let total = usage(&tokens["total"]);
                if let Some(before) = self.total {
                    self.usage = Some(difference(total, before, self.usage.unwrap_or_default()));
                } else {
                    self.usage = Some(last);
                }
                self.total = Some(total);
                AgentEvent::UsageUpdated {
                    context: ContextUsage {
                        used: last.total_tokens,
                        size: tokens["modelContextWindow"].as_u64().unwrap_or_default(),
                    },
                    turn_usage: self.usage,
                }
            }
            "turn/completed" => {
                self.turn = None;
                self.starting = false;
                for (request_id, _) in self.approvals.drain() {
                    let _ = rpc.events.send(AgentEvent::PermissionResolved {
                        request_id,
                        option_id: "cancel".into(),
                    });
                }
                let turn = &params["turn"];
                let status = turn["status"].as_str();
                let compacted = std::mem::take(&mut self.compacting);
                match status {
                    Some("failed") => AgentEvent::Error {
                        message: turn["error"]["message"]
                            .as_str()
                            .unwrap_or("Codex 运行失败")
                            .to_owned(),
                    },
                    Some("completed" | "interrupted") => AgentEvent::TurnFinished {
                        stop_reason: if status == Some("interrupted") {
                            "cancelled"
                        } else if compacted {
                            "compacted"
                        } else {
                            "end_turn"
                        }
                        .into(),
                        usage: self.usage.take(),
                        empty_reply: !compacted && !self.saw_output,
                    },
                    _ => AgentEvent::Error {
                        message: "Codex 轮次状态无效".into(),
                    },
                }
            }
            _ => return,
        };
        let _ = rpc.events.send(event);
    }
}

fn usage(tokens: &Value) -> TurnUsage {
    let count = |key: &str| tokens[key].as_u64().unwrap_or_default();
    TurnUsage {
        input_tokens: count("inputTokens"),
        output_tokens: count("outputTokens"),
        cached_read_tokens: count("cachedInputTokens"),
        cached_write_tokens: count("cacheWriteInputTokens"),
        thought_tokens: count("reasoningOutputTokens"),
        total_tokens: count("totalTokens"),
    }
}

fn difference(now: TurnUsage, before: TurnUsage, previous: TurnUsage) -> TurnUsage {
    TurnUsage {
        input_tokens: previous.input_tokens + now.input_tokens.saturating_sub(before.input_tokens),
        output_tokens: previous.output_tokens
            + now.output_tokens.saturating_sub(before.output_tokens),
        cached_read_tokens: previous.cached_read_tokens
            + now
                .cached_read_tokens
                .saturating_sub(before.cached_read_tokens),
        cached_write_tokens: previous.cached_write_tokens
            + now
                .cached_write_tokens
                .saturating_sub(before.cached_write_tokens),
        thought_tokens: previous.thought_tokens
            + now.thought_tokens.saturating_sub(before.thought_tokens),
        total_tokens: previous.total_tokens + now.total_tokens.saturating_sub(before.total_tokens),
    }
}

fn approval(request_id: RpcId, thread_id: &str, method: &str, params: &Value) -> PermissionRequest {
    let allowed = params["availableDecisions"].as_array();
    let options = [
        ("accept", "允许一次", "allow_once"),
        ("decline", "拒绝", "reject_once"),
        ("cancel", "中断", "reject_once"),
    ]
    .into_iter()
    .filter(|(id, _, _)| allowed.is_none_or(|values| values.iter().any(|v| v == id)))
    .map(|(id, name, kind)| PermissionOption {
        option_id: id.into(),
        name: name.into(),
        kind: Some(kind.into()),
    })
    .collect();
    let mut tool_call = tool(params);
    tool_call.title = params["command"]
        .as_str()
        .or_else(|| params["reason"].as_str())
        .map(str::to_owned);
    tool_call.name = if method == "item/fileChange/requestApproval" {
        "修改文件"
    } else {
        "执行命令"
    }
    .into();
    let mut details = json!({});
    for key in ["cwd", "reason", "grantRoot", "networkApprovalContext"] {
        if !params[key].is_null() {
            details[key] = params[key].clone();
        }
    }
    if details != json!({}) {
        tool_call.raw_input = Some(details);
    }
    PermissionRequest {
        request_id,
        session_id: thread_id.to_owned(),
        tool_call,
        options,
    }
}

fn tool(item: &Value) -> ToolCallState {
    let name = item["type"].as_str().unwrap_or("approval");
    let changes = item["changes"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let diffs = changes
        .iter()
        .filter_map(|change| change["diff"].as_str())
        .collect::<Vec<_>>()
        .join("\n");
    ToolCallState {
        tool_call_id: item["id"]
            .as_str()
            .or_else(|| item["itemId"].as_str())
            .unwrap_or_default()
            .into(),
        kind: Some(name.into()),
        name: name.into(),
        title: item["command"]
            .as_str()
            .or_else(|| item["tool"].as_str())
            .map(str::to_owned),
        status: item["status"].as_str().unwrap_or("inProgress").to_owned(),
        locations: changes
            .iter()
            .filter_map(|change| {
                Some(ToolLocation {
                    path: change["path"].as_str()?.into(),
                    line: None,
                })
            })
            .collect(),
        raw_input: None,
        raw_output: item["aggregatedOutput"].as_str().map(str::to_owned),
        diff_preview: (!diffs.is_empty()).then_some(diffs),
    }
}

pub fn replay_item(item: &Value) -> Option<AgentEvent> {
    let message_id = item["id"].as_str().map(str::to_owned);
    match item["type"].as_str()? {
        "agentMessage" => Some(AgentEvent::MessageDelta {
            text: item["text"].as_str()?.into(),
            message_id,
        }),
        "userMessage" => {
            let text = item["content"]
                .as_array()?
                .iter()
                .filter_map(|part| match part["type"].as_str()? {
                    "image" | "localImage" => Some("[图片]"),
                    _ => part["text"].as_str(),
                })
                .collect::<Vec<_>>()
                .join("\n");
            Some(AgentEvent::UserMessageReplayed { text })
        }
        "reasoning" => {
            let text = item["summary"]
                .as_array()?
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join("\n");
            (!text.is_empty()).then_some(AgentEvent::ThoughtDelta { text, message_id })
        }
        "commandExecution"
        | "fileChange"
        | "mcpToolCall"
        | "dynamicToolCall"
        | "webSearch"
        | "collabAgentToolCall" => Some(AgentEvent::ToolCall {
            tool_call: tool(item),
        }),
        _ => None,
    }
}
