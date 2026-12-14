package transcript

import (
	"os"
	"path/filepath"
	"testing"
)

func TestInspectClaudeTranscript(t *testing.T) {
	home := t.TempDir()
	workDir := "/tmp/demo_proj"
	enc := encodeClaudeProjectDir(workDir)
	dir := filepath.Join(home, ".claude", "projects", enc)
	if err := os.MkdirAll(dir, 0o755); err != nil {
		t.Fatal(err)
	}
	sid := "11111111-2222-3333-4444-555555555555"
	jsonl := `{"type":"user","timestamp":"2026-12-04T02:00:00Z","message":{"role":"user","content":"帮我重构终端状态栏"}}
{"type":"assistant","timestamp":"2026-12-04T02:00:05Z","message":{"role":"assistant","model":"claude-sonnet-4-5","usage":{"input_tokens":12000,"cache_read_input_tokens":150000,"cache_creation_input_tokens":6000,"output_tokens":2400}}}
{"type":"user","timestamp":"2026-12-04T02:01:00Z","message":{"role":"user","content":[{"type":"text","text":"再把端口护航也加上"}]}}
`
	if err := os.WriteFile(filepath.Join(dir, sid+".jsonl"), []byte(jsonl), 0o644); err != nil {
		t.Fatal(err)
	}

	got := InspectRun(home, "claude", workDir, sid)
	if got.Model != "claude-sonnet-4-5" {
		t.Fatalf("unexpected model: %q", got.Model)
	}
	if len(got.Prompts) != 2 || got.Prompts[0].Text != "帮我重构终端状态栏" || got.Prompts[1].Text != "再把端口护航也加上" {
		t.Fatalf("unexpected prompts: %+v", got.Prompts)
	}
	if got.ContextPct < 83 || got.ContextPct > 85 || !got.SuggestHandoff {
		t.Fatalf("expected ~84%% context & SuggestHandoff=true, got pct=%.1f handoff=%v", got.ContextPct, got.SuggestHandoff)
	}
	if got.CacheHitPct < 88 {
		t.Fatalf("expected high cache hit pct, got %.1f", got.CacheHitPct)
	}
}

func TestInspectCodexTranscript(t *testing.T) {
	home := t.TempDir()
	dir := filepath.Join(home, ".codex", "sessions", "2026", "12", "04")
	if err := os.MkdirAll(dir, 0o755); err != nil {
		t.Fatal(err)
	}
	sid := "abc-codex-123"
	jsonl := `{"type":"session_meta","payload":{"session_id":"abc-codex-123","cwd":"/tmp/demo"}}
{"type":"turn_context","payload":{"model":"gpt-5-codex"}}
{"type":"event_msg","payload":{"type":"user_message","message":"优化 git 多子仓 diff"}}
{"type":"event_msg","payload":{"type":"token_count","info":{"model_context_window":256000,"total_token_usage":{"input_tokens":40000,"cached_input_tokens":30000,"output_tokens":4000},"last_token_usage":{"total_tokens":51200}}}}
`
	if err := os.WriteFile(filepath.Join(dir, "rollout-2026-12-04-"+sid+".jsonl"), []byte(jsonl), 0o644); err != nil {
		t.Fatal(err)
	}

	got := InspectRun(home, "codex", "/tmp/demo", sid)
	if got.Model != "gpt-5-codex" {
		t.Fatalf("unexpected codex model: %q", got.Model)
	}
	if len(got.Prompts) != 1 || got.Prompts[0].Text != "优化 git 多子仓 diff" {
		t.Fatalf("unexpected codex prompts: %+v", got.Prompts)
	}
	if got.ContextPct < 19 || got.ContextPct > 21 || got.SuggestHandoff {
		t.Fatalf("unexpected codex context pct=%.1f handoff=%v", got.ContextPct, got.SuggestHandoff)
	}
}
