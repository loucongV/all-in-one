#!/usr/bin/env python3
"""Deterministic stdio peer used by the workbench integration tests."""

import json
import sys


def send(message: dict) -> None:
    print(json.dumps(message), flush=True)


def notify(method: str, **params: object) -> None:
    send({"method": method, "params": {"threadId": "thread", **params}})


if sys.argv[1:] == ["--version"]:
    print("test 1.0")
    sys.exit()
if sys.argv[1:] == ["usage", "--json"]:
    send({"status": "SUCCESS", "command": {"data": {"groups": []}}})
    sys.exit()

argv = list(sys.argv[1:])
# Codex injects per-process MCP overrides via leading `-c key=value` pairs before `app-server`.
while len(argv) >= 2 and argv[0] == "-c":
    argv = argv[2:]
assert argv in (["acp", "--stdio"], ["acp"], ["app-server", "--stdio"]), f"unexpected argv: {sys.argv[1:]}"
is_acp = argv[0] == "acp"
is_kimi = argv == ["acp"]
is_initialized = False
turn_number = 0
loaded_thread = None
for line in sys.stdin:
    request = json.loads(line)
    method = request.get("method")
    params = request.get("params")
    if method == "initialized":
        is_initialized = True
        continue
    if not is_acp and method != "initialize":
        assert is_initialized
    reply = {}
    if method == "initialize":
        assert is_acp == ("protocolVersion" in params)
    elif method == "account/read":
        reply = {"account": {"type": "chatgpt", "planType": "test"}}
    elif method == "account/rateLimits/read":
        reply = {"rateLimits": {"primary": {"usedPercent": 30}}}
    elif method == "skills/list":
        reply = {"data": [{"skills": [{"name": "review", "enabled": True}]}]}
    elif method == "mcpServerStatus/list":
        reply = {"data": [{"name": "codex-only", "httpUrl": "https://test/?key=secret"}]}
    elif method == "thread/list":
        if params.get("cursor") == "page2":
            reply = {"data": [{"id": "thread", "cwd": params["cwd"], "preview": "Codex"}]}
        else:
            reply = {"data": [], "nextCursor": "page2"}
    elif method == "session/list":
        reply = {"sessions": [{"sessionId": "thread", "cwd": params["cwd"],
                               "title": "Kimi" if is_kimi else "Agy"}]}
    elif method == "session/new":
        assert is_acp
        reply = {"sessionId": "acp", "_meta": {"antigravity": {"tier": {"name": "agy-tier"}}}}
    elif method == "session/load":
        assert is_acp
        sid = params["sessionId"]
        send({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": sid,
                "update": {
                    "sessionUpdate": "user_message_chunk",
                    "content": {"type": "text", "text": "你是一个小猪吗？"},
                },
            },
        })
        send({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": sid,
                "update": {
                    "sessionUpdate": "agent_message_chunk",
                    "messageId": "replayed-agy-1",
                    "content": {"type": "text", "text": "不是小猪"},
                },
            },
        })
        reply = {"sessionId": sid}
    elif method == "session/prompt":
        assert is_acp
        sid = params["sessionId"]
        send({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": sid,
                "update": {
                    "sessionUpdate": "agent_message_chunk",
                    "messageId": "handoff-memo-1",
                    "content": {"type": "text", "text": "## 交接摘要\n- 已完成核心分析，交由 Codex 实现"},
                },
            },
        })
        reply = {"stopReason": "end_turn"}
    elif method in ("thread/start", "thread/resume"):
        assert not is_acp
        if params.get("threadId") == "missing":
            send({"id": request["id"], "error": {"code": -1, "message": "missing"}})
            continue
        history = [{"type": "userMessage", "content": [{"type": "text", "text": "past"}]},
                   {"type": "agentMessage", "text": "answer", "id": "old"}]
        loaded_thread = params.get("threadId", "thread")
        reply = {"thread": {"id": loaded_thread, "turns": [{"items": history}]},
                 "approvalPolicy": "untrusted", "model": "native", "reasoningEffort": "low"}
    elif method == "model/list":
        reply = {"data": [{"model": "model-x", "displayName": "Model X",
                           "serviceTiers": [{"id": "priority"}]}]}
    elif method == "thread/fork":
        assert loaded_thread is None and params["threadId"] == "thread"
        reply = {"thread": {"id": "child", "cwd": params["cwd"]}}
    elif method == "thread/compact/start":
        assert params["threadId"] == loaded_thread
        if loaded_thread == "child":
            send({"id": request["id"], "error": {"code": -1, "message": "compact failed"}})
            continue
        notify("turn/started", turn={"id": "compaction"})
        notify("turn/completed", turn={"status": "completed"})
    elif method == "thread/archive":
        if params["threadId"] == "child":
            send({"id": request["id"], "error": {"code": -1, "message": "archive failed"}})
            continue
        assert params["threadId"] == loaded_thread
    elif method == "thread/unarchive":
        assert params["threadId"] == "thread" and loaded_thread is None
    elif method == "feedback/upload":
        assert params == {"threadId": "thread", "classification": "other",
                          "includeLogs": False, "reason": "test feedback"}
        reply = {"threadId": "thread"}
    elif method == "turn/start":
        assert params["model"] == "model-x" and params["effort"] == "high"
        assert params["approvalPolicy"] == "on-request" and params["threadId"] == "thread"
        turn_number += 1
        turn = {"id": str(turn_number)}
        notify("turn/started", turn=turn)
        send({"id": request["id"], "result": {"turn": turn}})
        if turn_number == 1:
            send({"id": "ask", "method": "item/commandExecution/requestApproval",
                  "params": {"threadId": "thread", "command": "echo ok", "itemId": "tool",
                             "availableDecisions": ["accept", "decline"]}})
        continue
    elif request["id"] == "ask":
        assert request["result"] == {"decision": "accept"}
        notify("item/agentMessage/delta", itemId="msg", delta="hello")
        notify("item/completed", item={"id": "msg", "type": "agentMessage", "text": "hello"})
        tokens = {"inputTokens": 15, "outputTokens": 2, "totalTokens": 17}
        notify("thread/tokenUsage/updated", tokenUsage={"last": tokens, "total": tokens})
        notify("turn/completed", turn={"status": "completed"})
        continue
    elif method == "turn/interrupt":
        assert params["turnId"] == "2"
        notify("turn/completed", turn={"status": "interrupted"})
    else:
        raise AssertionError(method)
    send({"id": request["id"], "result": reply})
