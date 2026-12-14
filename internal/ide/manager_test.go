package ide

import (
	"os"
	"path/filepath"
	"strings"
	"testing"
)

func TestStripFrameAncestors(t *testing.T) {
	in := "default-src 'self'; frame-ancestors 'none'; script-src 'self' 'unsafe-inline'"
	got := stripFrameAncestors(in)
	want := "default-src 'self'; script-src 'self' 'unsafe-inline'"
	if got != want {
		t.Fatalf("got %q, want %q", got, want)
	}
}

func TestSeedDefaultSettingsAndStatus(t *testing.T) {
	home := t.TempDir()
	mgr := NewManager(home)
	mgr.seedDefaultSettings()

	settingsPath := filepath.Join(home, "ide", "user-data", "User", "settings.json")
	raw, err := os.ReadFile(settingsPath)
	if err != nil {
		t.Fatalf("expected settings.json to be created: %v", err)
	}
	if len(raw) == 0 {
		t.Fatalf("expected non-empty settings.json")
	}

	st := mgr.Status()
	if st.BasePath != BasePath || st.Version != OpenVSCodeVersion {
		t.Fatalf("unexpected status: %+v", st)
	}
	if st.Running {
		t.Fatalf("expected not running initially")
	}

	presets := mgr.Presets()
	if len(presets) < 4 {
		t.Fatalf("expected curated extension presets, got %d", len(presets))
	}
}

func TestPatchWorkbenchHTML(t *testing.T) {
	sample := `<!DOCTYPE html><html><head><meta id="vscode-workbench-web-configuration" data-settings="{&quot;productConfiguration&quot;:{&quot;nameShort&quot;:&quot;OpenVSCode&quot;}}"></head><body></body></html>`
	out := string(patchWorkbenchHTML([]byte(sample), "linear"))
	if !strings.Contains(out, "#0a0b0d") {
		t.Fatalf("expected Obsidian canvas color #0a0b0d in patched HTML")
	}
	if !strings.Contains(out, "Default Dark Modern") {
		t.Fatalf("expected Default Dark Modern in patched HTML")
	}
	if !strings.Contains(out, "window.commandCenter") {
		t.Fatalf("expected window.commandCenter default in patched HTML")
	}
	lightOut := string(patchWorkbenchHTML([]byte(sample), "paper"))
	if !strings.Contains(lightOut, "Default Light Modern") {
		t.Fatalf("expected Default Light Modern for paper theme")
	}
}
