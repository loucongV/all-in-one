package transcript

import (
	"os"
	"path/filepath"
	"testing"
)

func TestReadChatAgyCodexClaude(t *testing.T) {
	home := t.TempDir()

	// 1. AGY transcript
	agyDir := filepath.Join(home, ".gemini", "antigravity-cli", "brain", "conv-123", ".system_generated", "logs")
	if err := os.MkdirAll(agyDir, 0o755); err != nil {
		t.Fatal(err)
	}
	agyContent := `{"step_index":1,"source":"USER_EXPLICIT","type":"USER_INPUT","created_at":"2026-12-04T04:00:00Z","content":"<USER_REQUEST>\n/home/demo/.aio/tmp/clip-20261204-120304-abc.png 请看这张图\n</USER_REQUEST>\n<ADDITIONAL_METADATA>x</ADDITIONAL_METADATA>"}
{"step_index":2,"source":"MODEL","type":"PLANNER_RESPONSE","created_at":"2026-12-04T04:00:02Z","model":"gemini-4-neon-high","thinking":"Inspecting screenshot","tool_calls":[{"name":"read_file","args":{"Path":"/tmp/a.png"}}]}
{"step_index":3,"source":"MODEL","type":"PLANNER_RESPONSE","created_at":"2026-12-04T04:00:05Z","model":"gemini-4-neon-high","content":"### 修复完成\n\n已经调整了布局。"}
`
	if err := os.WriteFile(filepath.Join(agyDir, "transcript.jsonl"), []byte(agyContent), 0o600); err != nil {
		t.Fatal(err)
	}

	agyChat := ReadChat(home, "agy", "", "conv-123", 50)
	if !agyChat.Available || len(agyChat.Messages) != 2 {
		t.Fatalf("expected 2 coalesced agy messages, got %+v", agyChat)
	}
	if agyChat.Messages[0].Role != "user" || agyChat.Messages[0].Text != "请看这张图" || len(agyChat.Messages[0].Images) != 1 {
		t.Fatalf("unexpected agy user msg: %+v", agyChat.Messages[0])
	}
	if agyChat.Messages[1].Role != "assistant" || len(agyChat.Messages[1].Tools) != 1 || agyChat.Messages[1].Thinking != "Inspecting screenshot" {
		t.Fatalf("unexpected agy assistant msg: %+v", agyChat.Messages[1])
	}

	// 2. Codex transcript
	codexDir := filepath.Join(home, ".codex", "sessions", "2026", "08", "22")
	if err := os.MkdirAll(codexDir, 0o755); err != nil {
		t.Fatal(err)
	}
	codexContent := `{"timestamp":"2026-12-03T07:00:00Z","type":"session_meta","payload":{"cwd":"/repo/demo"}}
{"timestamp":"2026-12-03T07:00:01Z","type":"turn_context","payload":{"model":"gpt-6-astra"}}
{"timestamp":"2026-12-03T07:00:02Z","type":"event_msg","payload":{"type":"user_message","message":"修复一下登录问题"}}
{"timestamp":"2026-12-03T07:00:03Z","type":"event_msg","payload":{"type":"item_completed","item":{"type":"CommandExecution","command":["go","test","./..."]}}}
{"timestamp":"2026-12-03T07:00:05Z","type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"已完成修复并通过测试。"}]}}
`
	if err := os.WriteFile(filepath.Join(codexDir, "rollout-2026-08-22-sid-codex-1.jsonl"), []byte(codexContent), 0o600); err != nil {
		t.Fatal(err)
	}
	codexChat := ReadChat(home, "codex", "/repo/demo", "sid-codex-1", 50)
	if !codexChat.Available || len(codexChat.Messages) != 2 {
		t.Fatalf("expected 2 codex messages, got %+v", codexChat)
	}
	if codexChat.Messages[1].Text != "已完成修复并通过测试。" || len(codexChat.Messages[1].Tools) != 1 {
		t.Fatalf("unexpected codex assistant msg: %+v", codexChat.Messages[1])
	}

	// 3. Claude transcript
	claudeDir := filepath.Join(home, ".claude", "projects", "-repo-demo")
	if err := os.MkdirAll(claudeDir, 0o755); err != nil {
		t.Fatal(err)
	}
	claudeContent := `{"type":"user","isMeta":false,"timestamp":"2026-12-04T01:00:00Z","message":{"role":"user","content":"你好"}}
{"type":"assistant","timestamp":"2026-12-04T01:00:01Z","message":{"role":"assistant","model":"claude-sonnet-4-6","content":[{"type":"thinking","thinking":"greet"},{"type":"tool_use","name":"Read","input":{"file_path":"main.go"}},{"type":"text","text":"你好，需要什么帮助？"}]}}
`
	if err := os.WriteFile(filepath.Join(claudeDir, "sid-claude-1.jsonl"), []byte(claudeContent), 0o600); err != nil {
		t.Fatal(err)
	}
	claudeChat := ReadChat(home, "claude", "/repo/demo", "sid-claude-1", 50)
	if !claudeChat.Available || len(claudeChat.Messages) != 2 {
		t.Fatalf("expected 2 claude messages, got %+v", claudeChat)
	}
	if claudeChat.Messages[1].Thinking != "greet" || len(claudeChat.Messages[1].Tools) != 1 {
		t.Fatalf("unexpected claude assistant msg: %+v", claudeChat.Messages[1])
	}
}
