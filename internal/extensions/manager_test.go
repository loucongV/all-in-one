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

func TestNativeConfigCannotBeClaimedByManagedExtensions(t *testing.T) {
	home := t.TempDir()
	m := NewManager(filepath.Join(home, "aio"), home)
	if err := os.MkdirAll(filepath.Join(home, ".codex"), 0755); err != nil {
		t.Fatal(err)
	}
	for path, content := range map[string]string{
		".claude.json":       `{"mcpServers":{"local":{"command":"own"}}}`,
		".codex/config.toml": "[mcp_servers.special]\ncommand=\"own\"\n",
	} {
		if err := os.WriteFile(filepath.Join(home, path), []byte(content), 0600); err != nil {
			t.Fatal(err)
		}
	}
	for _, name := range []string{"local", "special"} {
		if m.UpsertMCP(MCPServer{Name: name, Command: "test", Agents: []string{"agy"}}) == nil {
			t.Fatal("existing native config was claimed")
		}
		if m.RemoveMCP(name) == nil {
			t.Fatal("unmanaged name was removed")
		}
	}
	if len(m.loadRegistry().ManagedMCP) != 0 {
		t.Fatal("unexpected managed names")
	}
	if _, err := m.ToggleSkill("native"); err == nil {
		t.Fatal("unknown skill toggled")
	}
	if m.RemoveSkill("native") == nil {
		t.Fatal("unknown skill removed")
	}
}
