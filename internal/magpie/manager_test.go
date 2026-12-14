package magpie

import "testing"

func TestParseProvidersOutput(t *testing.T) {
	raw := `
  Codex  codex  chatgpt.com  ● signed in as dev@example.com  10 of 10 models · fetched 24h ago
  DeepSeek  deepseek  api.deepseek.com  sk-***1234  2 of 2 models
`
	got := ParseProvidersOutput(raw)
	if len(got) != 2 {
		t.Fatalf("expected 2 providers, got %d: %+v", len(got), got)
	}
	if got[0].ID != "codex" || got[0].Host != "chatgpt.com" {
		t.Fatalf("unexpected first provider: %+v", got[0])
	}
	if got[1].ID != "deepseek" || got[1].Name != "DeepSeek" {
		t.Fatalf("unexpected second provider: %+v", got[1])
	}
}

func TestParseModelsOutput(t *testing.T) {
	raw := `
  Codex
  codex/gpt-6.2-sol    GPT-6.2-Sol  low/medium/high/xhigh/max/ultra
  deepseek/deepseek-chat  DeepSeek Chat
  http://127.0.0.1:3425/v1
`
	models, gw := ParseModelsOutput(raw)
	if gw != "http://127.0.0.1:3425/v1" {
		t.Fatalf("gateway = %q, want http://127.0.0.1:3425/v1", gw)
	}
	if len(models) != 2 {
		t.Fatalf("expected 2 models, got %d: %+v", len(models), models)
	}
	if models[0].Route != "codex/gpt-6.2-sol" || models[0].Provider != "codex" || models[0].DisplayName != "GPT-6.2-Sol" {
		t.Fatalf("unexpected first model: %+v", models[0])
	}
	if models[1].Route != "deepseek/deepseek-chat" || models[1].Provider != "deepseek" {
		t.Fatalf("unexpected second model: %+v", models[1])
	}
}

func TestParseLSOutput(t *testing.T) {
	raw := `
  Claude Code           deepseek/deepseek-chat  ·  effort xhigh  ~/.claude/settings.json
  Codex                 gpt-6.2-astra  ·  effort xhigh           ~/.codex/config.toml
  Cursor CLI            grok-4.7                                 ~/.cursor/cli-config.json
  Pi                    CLI not found                            ~/.pi/agent/settings.json
  Kimi Code             —  ·  thinking —                         ~/.kimi-code/config.toml
`
	got := ParseLSOutput(raw)
	if len(got) != 4 {
		t.Fatalf("expected 4 known aio agents, got %d: %+v", len(got), got)
	}
	if got[0].AgentKey != "claude" || got[1].AgentKey != "codex" || got[2].AgentKey != "cursor" || got[3].AgentKey != "kimi" {
		t.Fatalf("unexpected agent keys: %+v", got)
	}
}

func TestParsePrivacySettingsJSON(t *testing.T) {
	raw := `[
		{"key": "theme", "type": "text", "value": "dark"},
		{"key": "redact", "type": "on|off", "value": true},
		{"key": "redactPersonal", "type": "on|off", "value": false}
	]`
	r, rp := ParsePrivacySettingsJSON(raw)
	if !r || rp {
		t.Fatalf("got redact=%v redactPersonal=%v, want true/false", r, rp)
	}
}
