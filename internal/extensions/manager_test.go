package extensions

import (
	"encoding/json"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

func TestSkillImportToggleAndSafeSymlinkSync(t *testing.T) {
	tmp := t.TempDir()
	aioHome := filepath.Join(tmp, "aio")
	userHome := filepath.Join(tmp, "home")

	// Pre-create a user-owned non-aio skill in ~/.claude/skills/user-own that MUST never be touched.
	userOwnDir := filepath.Join(userHome, ".claude", "skills", "user-own")
	if err := os.MkdirAll(userOwnDir, 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(userOwnDir, "SKILL.md"), []byte("---\nname: user-own\ndescription: User personal skill\n---\n# Body"), 0o644); err != nil {
		t.Fatal(err)
	}

	// Create a local skill to import.
	srcSkill := filepath.Join(tmp, "go-reviewer")
	if err := os.MkdirAll(srcSkill, 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(srcSkill, "SKILL.md"), []byte("---\nname: go-reviewer\ndescription: Strict Go concurrency and idiom reviewer\n---\nAlways check race conditions."), 0o644); err != nil {
		t.Fatal(err)
	}

	mgr := NewManager(aioHome, userHome)
	name, err := mgr.ImportLocalSkill(srcSkill)
	if err != nil {
		t.Fatalf("ImportLocalSkill: %v", err)
	}
	if name != "go-reviewer" {
		t.Fatalf("got name %q, want go-reviewer", name)
	}

	// Verify symlinks exist across Claude, Codex, Agy, Cursor, OpenCode.
	for _, ag := range AllSyncAgents {
		lp := filepath.Join(mgr.agentSkillDir(ag), "go-reviewer")
		if _, err := os.Readlink(lp); err != nil {
			t.Fatalf("expected symlink for %s at %s: %v", ag, lp, err)
		}
	}

	snap := mgr.Inspect()
	if snap.EnabledSkillCount != 2 { // go-reviewer + discovered user-own
		t.Fatalf("expected 2 enabled skills, got %d: %+v", snap.EnabledSkillCount, snap.Skills)
	}

	// Disable go-reviewer -> symlinks removed, user-own untouched.
	enabled, err := mgr.ToggleSkill("go-reviewer")
	if err != nil || enabled {
		t.Fatalf("expected ToggleSkill to disable, got enabled=%v err=%v", enabled, err)
	}
	if _, err := os.Lstat(filepath.Join(mgr.agentSkillDir("claude"), "go-reviewer")); !os.IsNotExist(err) {
		t.Fatalf("expected claude symlink to be removed after disable")
	}
	if _, err := os.Stat(filepath.Join(userOwnDir, "SKILL.md")); err != nil {
		t.Fatalf("user-own skill must remain intact: %v", err)
	}
}

func TestMCPSyncPreservesUserConfigAndUpdatesAllDialects(t *testing.T) {
	tmp := t.TempDir()
	aioHome := filepath.Join(tmp, "aio")
	userHome := filepath.Join(tmp, "home")

	// Existing ~/.claude.json with unmanaged server + other fields.
	if err := os.MkdirAll(userHome, 0o755); err != nil {
		t.Fatal(err)
	}
	claudeInit := `{"theme":"dark","mcpServers":{"user-custom":{"command":"my-mcp"}}}`
	if err := os.WriteFile(filepath.Join(userHome, ".claude.json"), []byte(claudeInit), 0o600); err != nil {
		t.Fatal(err)
	}
	// Existing ~/.codex/config.toml with user settings.
	if err := os.MkdirAll(filepath.Join(userHome, ".codex"), 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(userHome, ".codex", "config.toml"), []byte("model = \"gpt-6\"\n"), 0o600); err != nil {
		t.Fatal(err)
	}

	mgr := NewManager(aioHome, userHome)
	err := mgr.UpsertMCP(MCPServer{
		Name:      "fetch",
		Transport: "stdio",
		Command:   "uvx",
		Args:      []string{"mcp-server-fetch"},
		Enabled:   true,
	})
	if err != nil {
		t.Fatalf("UpsertMCP: %v", err)
	}

	// Verify ~/.claude.json preserves theme & user-custom AND adds fetch.
	rawClaude, err := os.ReadFile(filepath.Join(userHome, ".claude.json"))
	if err != nil {
		t.Fatal(err)
	}
	var parsed map[string]any
	if err := json.Unmarshal(rawClaude, &parsed); err != nil {
		t.Fatal(err)
	}
	if parsed["theme"] != "dark" {
		t.Fatalf("lost claude theme field")
	}
	mcps := parsed["mcpServers"].(map[string]any)
	if _, ok := mcps["user-custom"]; !ok {
		t.Fatalf("lost user-custom mcp server")
	}
	if _, ok := mcps["fetch"]; !ok {
		t.Fatalf("missing synced fetch mcp server")
	}

	// Verify ~/.codex/config.toml preserves model = "gpt-6" AND adds managed TOML block.
	rawCodex, err := os.ReadFile(filepath.Join(userHome, ".codex", "config.toml"))
	if err != nil {
		t.Fatal(err)
	}
	sCodex := string(rawCodex)
	if !strings.Contains(sCodex, `model = "gpt-6"`) || !strings.Contains(sCodex, `[mcp_servers."fetch"]`) {
		t.Fatalf("unexpected codex config.toml:\n%s", sCodex)
	}

	// Disable fetch -> removed from both Claude & Codex while user-custom & model remain intact.
	if _, err := mgr.ToggleMCP("fetch"); err != nil {
		t.Fatal(err)
	}
	rawCodex2, _ := os.ReadFile(filepath.Join(userHome, ".codex", "config.toml"))
	if strings.Contains(string(rawCodex2), "fetch") || !strings.Contains(string(rawCodex2), `model = "gpt-6"`) {
		t.Fatalf("expected fetch removed and model preserved in codex config:\n%s", string(rawCodex2))
	}
}

func TestNativeHarnessMCPDiscoveryToggleEditAndRemove(t *testing.T) {
	home := t.TempDir()
	aioHome := filepath.Join(home, "aio")
	m := NewManager(aioHome, home)

	// Seed native MCP configs across agy (official ~/.gemini/config/mcp_config.json),
	// codex (~/.codex/config.toml), claude (~/.claude.json), and cursor (~/.cursor/mcp.json).
	if err := os.MkdirAll(filepath.Join(home, ".gemini", "config"), 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.MkdirAll(filepath.Join(home, ".codex"), 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.MkdirAll(filepath.Join(home, ".cursor"), 0o755); err != nil {
		t.Fatal(err)
	}

	agyInit := `{
  "mcpServers": {
    "workhub": {
      "command": "/usr/local/bin/workhub-mcp",
      "args": ["--stdio"],
      "env": {"WH_ENV": "prod"},
      "disabled": false
    },
    "paused-mcp": {
      "url": "https://paused.example.com/mcp",
      "disabled": true
    }
  }
}`
	codexInit := `model = "gpt-5"

[mcp_servers.codex_native]
command = "npx"
args = ["-y", "@example/codex-mcp"]

[mcp_servers.codex_native.env]
TOKEN = "keep-until-removed"

[mcp_servers.stay_untouched]
url = "https://keep.example.com/mcp"
http_headers = { "X-Api-Key" = "secret" }
`
	claudeInit := `{"theme":"dark","mcpServers":{"claude-only":{"command":"uvx","args":["mcp-a"]}}}`
	cursorInit := `{"mcpServers":{"claude-only":{"command":"uvx","args":["mcp-a"]}}}`

	for rel, content := range map[string]string{
		".gemini/config/mcp_config.json": agyInit,
		".codex/config.toml":             codexInit,
		".claude.json":                   claudeInit,
		".cursor/mcp.json":               cursorInit,
	} {
		if err := os.WriteFile(filepath.Join(home, rel), []byte(content), 0o600); err != nil {
			t.Fatal(err)
		}
	}

	// 1. Inspect discovers all native MCP servers across harnesses with merged agent sets and enabled state.
	snap := m.Inspect()
	byName := make(map[string]MCPServer, len(snap.MCPServers))
	for _, s := range snap.MCPServers {
		byName[s.Name] = s
	}
	if len(byName) != 5 {
		t.Fatalf("expected 5 discovered MCP servers, got %d: %+v", len(byName), snap.MCPServers)
	}
	wh := byName["workhub"]
	if wh.Managed || !wh.Enabled || wh.Command != "/usr/local/bin/workhub-mcp" || wh.Env["WH_ENV"] != "prod" {
		t.Fatalf("unexpected workhub discovery: %+v", wh)
	}
	if strings.Join(wh.Agents, ",") != "agy" || strings.Join(wh.SyncedTo, ",") != "agy" {
		t.Fatalf("unexpected workhub agents/synced_to: %+v / %+v", wh.Agents, wh.SyncedTo)
	}
	if byName["paused-mcp"].Enabled {
		t.Fatalf("expected paused-mcp to be disabled")
	}
	if strings.Join(byName["claude-only"].Agents, ",") != "claude,cursor" {
		t.Fatalf("expected claude-only merged across claude,cursor, got %+v", byName["claude-only"].Agents)
	}
	if byName["stay_untouched"].Headers["X-Api-Key"] != "secret" {
		t.Fatalf("expected codex http_headers parsed, got %+v", byName["stay_untouched"].Headers)
	}

	// 2. Toggle native agy MCP off -> adopted & removed from agy config, then toggle back on -> restored with env/args.
	enabled, err := m.ToggleMCP("workhub")
	if err != nil || enabled {
		t.Fatalf("ToggleMCP(workhub) off: enabled=%v err=%v", enabled, err)
	}
	rawAgy, _ := os.ReadFile(filepath.Join(home, ".gemini", "config", "mcp_config.json"))
	if strings.Contains(string(rawAgy), `"workhub"`) || !strings.Contains(string(rawAgy), `"paused-mcp"`) {
		t.Fatalf("expected workhub removed and paused-mcp kept:\n%s", string(rawAgy))
	}

	enabled, err = m.ToggleMCP("workhub")
	if err != nil || !enabled {
		t.Fatalf("ToggleMCP(workhub) on: enabled=%v err=%v", enabled, err)
	}
	rawAgy2, _ := os.ReadFile(filepath.Join(home, ".gemini", "config", "mcp_config.json"))
	if !strings.Contains(string(rawAgy2), `"workhub"`) || !strings.Contains(string(rawAgy2), `"WH_ENV": "prod"`) {
		t.Fatalf("expected workhub restored with env:\n%s", string(rawAgy2))
	}

	// 3. Edit adopted workhub to also sync into codex & claude.
	wh.Agents = []string{"agy", "codex", "claude"}
	wh.Enabled = true
	if err := m.UpsertMCP(wh); err != nil {
		t.Fatalf("UpsertMCP(workhub): %v", err)
	}
	rawCodex, _ := os.ReadFile(filepath.Join(home, ".codex", "config.toml"))
	if !strings.Contains(string(rawCodex), `[mcp_servers."workhub"]`) || !strings.Contains(string(rawCodex), `[mcp_servers.stay_untouched]`) {
		t.Fatalf("expected workhub synced to codex while preserving stay_untouched:\n%s", string(rawCodex))
	}
	rawClaude, _ := os.ReadFile(filepath.Join(home, ".claude.json"))
	if !strings.Contains(string(rawClaude), `"workhub"`) || !strings.Contains(string(rawClaude), `"theme": "dark"`) {
		t.Fatalf("expected workhub synced to claude while preserving theme:\n%s", string(rawClaude))
	}

	// 4. Remove native Codex MCP (including its .env subtable) -> stripped cleanly, stay_untouched intact.
	if err := m.RemoveMCP("codex_native"); err != nil {
		t.Fatalf("RemoveMCP(codex_native): %v", err)
	}
	rawCodex2, _ := os.ReadFile(filepath.Join(home, ".codex", "config.toml"))
	sCodex2 := string(rawCodex2)
	if strings.Contains(sCodex2, "codex_native") || strings.Contains(sCodex2, "keep-until-removed") {
		t.Fatalf("expected codex_native and its env subtable removed:\n%s", sCodex2)
	}
	if !strings.Contains(sCodex2, `model = "gpt-5"`) || !strings.Contains(sCodex2, `[mcp_servers.stay_untouched]`) || !strings.Contains(sCodex2, `[mcp_servers."workhub"]`) {
		t.Fatalf("expected other codex config preserved:\n%s", sCodex2)
	}
	// Verify Codex TOML remains valid and parseable after stripping.
	if discovered := readCodexTOMLMCP(filepath.Join(home, ".codex", "config.toml")); len(discovered) != 2 {
		t.Fatalf("expected 2 valid codex MCP entries left, got %d: %+v", len(discovered), discovered)
	}
	// Removed name must not linger in ManagedMCP.
	for _, mn := range m.loadRegistry().ManagedMCP {
		if mn == "codex_native" {
			t.Fatalf("removed mcp should be pruned from ManagedMCP")
		}
	}

	// 5. Native unmanaged skills remain protected.
	if _, err := m.ToggleSkill("native"); err == nil {
		t.Fatal("unknown skill toggled")
	}
	if m.RemoveSkill("native") == nil {
		t.Fatal("unknown skill removed")
	}
}

func TestMCPEdgeCasesLegacyAgyHeadersAndValidation(t *testing.T) {
	home := t.TempDir()
	m := NewManager(filepath.Join(home, "aio"), home)

	// Legacy agy path ~/.gemini/antigravity-cli/mcp_config.json should be discovered,
	// and when edited/adopted, migrated to ~/.gemini/config/mcp_config.json while cleaning the legacy entry.
	legacyDir := filepath.Join(home, ".gemini", "antigravity-cli")
	if err := os.MkdirAll(legacyDir, 0o755); err != nil {
		t.Fatal(err)
	}
	legacyPath := filepath.Join(legacyDir, "mcp_config.json")
	if err := os.WriteFile(legacyPath, []byte(`{"mcpServers":{"old-agy":{"url":"https://legacy.example.com/mcp"}}}`), 0o600); err != nil {
		t.Fatal(err)
	}

	snap := m.Inspect()
	if len(snap.MCPServers) != 1 || snap.MCPServers[0].Name != "old-agy" {
		t.Fatalf("expected legacy agy mcp discovered, got %+v", snap.MCPServers)
	}

	// Upsert with HTTP headers and sync to agy + codex.
	err := m.UpsertMCP(MCPServer{
		Name:      "old-agy",
		Transport: "http",
		URL:       "https://new.example.com/mcp",
		Headers:   map[string]string{"Authorization": "Bearer abc", "X-Custom.Header": "v1"},
		Enabled:   true,
		Agents:    []string{"agy", "codex"},
	})
	if err != nil {
		t.Fatalf("UpsertMCP: %v", err)
	}
	rawLegacy, _ := os.ReadFile(legacyPath)
	if strings.Contains(string(rawLegacy), "old-agy") {
		t.Fatalf("expected old-agy cleaned from legacy agy path:\n%s", string(rawLegacy))
	}
	rawOfficial, err := os.ReadFile(filepath.Join(home, ".gemini", "config", "mcp_config.json"))
	if err != nil || !strings.Contains(string(rawOfficial), "https://new.example.com/mcp") {
		t.Fatalf("expected old-agy written to official agy path, err=%v content=%s", err, string(rawOfficial))
	}
	// Codex TOML must parse back with quoted dotted header key intact.
	codexDisc := readCodexTOMLMCP(filepath.Join(home, ".codex", "config.toml"))
	if len(codexDisc) != 1 || codexDisc[0].server.Headers["X-Custom.Header"] != "v1" {
		t.Fatalf("expected codex http_headers round-trip, got %+v", codexDisc)
	}

	// Validation & missing target failure paths.
	for _, bad := range []string{"", "has space", "bad/name", `bad"quote`, "bad[bracket]"} {
		if err := m.UpsertMCP(MCPServer{Name: bad, Transport: "stdio", Command: "npx"}); err == nil {
			t.Fatalf("expected validation error for MCP name %q", bad)
		}
	}
	if err := m.RemoveMCP("does-not-exist"); err == nil {
		t.Fatal("expected error removing missing MCP")
	}
	if _, err := m.ToggleMCP("does-not-exist"); err == nil {
		t.Fatal("expected error toggling missing MCP")
	}
}
