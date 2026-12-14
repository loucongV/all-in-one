package daemon

import (
	"bytes"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/loucongV/all-in-one/internal/protocol"
)

func TestProjectStandardsAutoDiscoveryAndChangeReinjection(t *testing.T) {
	f := newRoomFixture(t)
	s := f.server
	f.mux.HandleFunc("GET /api/projects/{id}/standards", s.handleGetProjectStandards)
	f.mux.HandleFunc("PATCH /api/projects/{id}", s.handleUpdateProject)

	proj, ok := s.store.GetProject("proj-1")
	if !ok {
		t.Fatalf("expected proj-1 to exist")
	}

	// Create AGENTS.md, docs/UI-SYSTEM.md, and a custom docs/API.md inside the repo.
	if err := os.WriteFile(filepath.Join(proj.RepoPath, "AGENTS.md"), []byte("# 项目规范\n- 所有新按钮必须使用 components/ui 的 Button。\n"), 0o644); err != nil {
		t.Fatal(err)
	}
	if err := os.MkdirAll(filepath.Join(proj.RepoPath, "docs"), 0o755); err != nil {
		t.Fatal(err)
	}
	uiDocPath := filepath.Join(proj.RepoPath, "docs", "UI-SYSTEM.md")
	if err := os.WriteFile(uiDocPath, []byte("# UI 设计基准\n- 禁止原生 select，统一使用 SelectField。\n"), 0o644); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(proj.RepoPath, "docs", "API.md"), []byte("# API 约定\n- 全部使用 JSON。\n"), 0o644); err != nil {
		t.Fatal(err)
	}

	// Update project with custom standards note + files (including invalid traversal paths to ensure filtering).
	patchBody, _ := json.Marshal(map[string]any{
		"standards_note":  "弹窗统一使用 Modal 原语，严禁照抄旧弹窗。",
		"standards_files": []string{"docs/API.md", "../outside.md", "/etc/passwd"},
	})
	rec := httptest.NewRecorder()
	f.mux.ServeHTTP(rec, httptest.NewRequest(http.MethodPatch, "/api/projects/proj-1", bytes.NewReader(patchBody)))
	if rec.Code != http.StatusOK {
		t.Fatalf("PATCH project failed: %d %s", rec.Code, rec.Body.String())
	}

	// Verify GET /api/projects/proj-1/standards returns auto + custom sources and blocks traversal.
	rec = httptest.NewRecorder()
	f.mux.ServeHTTP(rec, httptest.NewRequest(http.MethodGet, "/api/projects/proj-1/standards", nil))
	if rec.Code != http.StatusOK {
		t.Fatalf("GET standards failed: %d %s", rec.Code, rec.Body.String())
	}
	var resp protocol.ProjectStandardsResponse
	if err := json.Unmarshal(rec.Body.Bytes(), &resp); err != nil {
		t.Fatalf("decode standards response: %v", err)
	}
	if len(resp.StandardsFiles) != 1 || resp.StandardsFiles[0] != "docs/API.md" {
		t.Fatalf("expected sanitized standards_files [docs/API.md], got %+v", resp.StandardsFiles)
	}
	if len(resp.Sources) != 3 {
		t.Fatalf("expected 3 discovered standards files (AGENTS.md, docs/UI-SYSTEM.md, docs/API.md), got %d: %+v", len(resp.Sources), resp.Sources)
	}
	if !strings.Contains(resp.InjectedBlock, "弹窗统一使用 Modal 原语") || !strings.Contains(resp.InjectedBlock, "SelectField") {
		t.Fatalf("injected block missing expected rules: %s", resp.InjectedBlock)
	}

	// 1st turn: project standards block is injected.
	f.send("新增一个设置页面")
	first := f.codex.receive(t, "[项目规范")
	if !strings.Contains(first.Prompt, "SelectField") || !strings.Contains(first.Prompt, "弹窗统一使用 Modal 原语") {
		t.Fatalf("first turn missing project standards: %s", first.Prompt)
	}
	f.codex.finish("已按规范实现", "success")
	f.waitFor(1, 0, 0)

	// 2nd turn: unchanged standards should NOT be re-injected (token saving).
	f.send("再微调一下间距")
	second := f.codex.receive(t, "再微调一下间距")
	if strings.Contains(second.Prompt, "[项目规范") {
		t.Fatalf("unchanged standards should not be re-injected on 2nd turn: %s", second.Prompt)
	}
	f.codex.finish("已调整", "success")
	f.waitFor(2, 0, 0)

	// 3rd turn: after updating docs/UI-SYSTEM.md, new design rule is automatically re-injected!
	if err := os.WriteFile(uiDocPath, []byte("# UI 设计基准\n- 卡片圆角统一升级为 rounded-2xl。\n"), 0o644); err != nil {
		t.Fatal(err)
	}
	f.send("再做一个新卡片")
	third := f.codex.receive(t, "rounded-2xl")
	if !strings.Contains(third.Prompt, "[项目规范") {
		t.Fatalf("updated standards should re-inject automatically: %s", third.Prompt)
	}
	f.codex.finish("已用 rounded-2xl 实现", "success")
	f.waitFor(3, 0, 0)
}
