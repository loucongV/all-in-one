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

	"github.com/loucongV/all-in-one/internal/memory"
	"github.com/loucongV/all-in-one/internal/protocol"
)

func TestAIO2DirectPassAndReadOnlyMode(t *testing.T) {
	f := newRoomFixture(t)
	f.setPermission("run-dev", protocol.PermYolo)

	// Default message goes directly to the single lead member without AIO_ROUTE two-stage interception.
	f.send("把登录页按钮间距调大一点")
	turn := f.codex.receive(t, "把登录页按钮间距调大一点")
	if strings.Contains(turn.Prompt, "AIO_ROUTE_") || strings.Contains(turn.Prompt, "[AIO 自动") {
		t.Fatalf("unexpected two-stage route wrapper in default mode: %s", turn.Prompt)
	}
	if turn.PermMode != protocol.PermYolo {
		t.Fatalf("expected member YOLO permission, got %q", turn.PermMode)
	}
	if len(f.agy.requests) != 0 {
		t.Fatalf("peer agent should not wake up on un-@ed message")
	}
	f.codex.finish("已修改按钮间距", "success")
	f.waitFor(1, 0, 0)

	// Explicit readonly mode sends a single-round read-only prompt directly.
	f.post("messages", map[string]any{"content": "评估一下这个架构风险", "workflow": "readonly"})
	ro := f.codex.receive(t, "[AIO 只读模式]")
	if strings.Contains(ro.Prompt, "AIO_ROUTE_") {
		t.Fatalf("readonly mode must not use AIO_ROUTE: %s", ro.Prompt)
	}
	f.codex.finish("风险可控", "success")
	f.waitFor(2, 0, 0)
}

func TestAIO2ProjectFixedTeamInheritanceAndMemoryInjection(t *testing.T) {
	f := newRoomFixture(t)
	s := f.server
	s.registerMemoryRoutes(f.mux)
	f.mux.HandleFunc("PATCH /api/projects/{id}", s.handleUpdateProject)
	f.mux.HandleFunc("POST /api/tasks", s.handleCreateTask)

	// 1. Configure a fixed team on proj-1 via PATCH /api/projects/{id}.
	patchBody, _ := json.Marshal(map[string]any{
		"description":       "AIO 2.0 协作平台",
		"default_work_mode": "local",
		"team": []map[string]any{
			{"agent": "codex", "role": "backend", "role_desc": "后端主力", "perm_mode": "yolo", "is_lead": true},
			{"agent": "agy", "role": "qa", "role_desc": "代码评审", "perm_mode": "plan"},
		},
	})
	rec := httptest.NewRecorder()
	f.mux.ServeHTTP(rec, httptest.NewRequest(http.MethodPatch, "/api/projects/proj-1", bytes.NewReader(patchBody)))
	if rec.Code != http.StatusOK {
		t.Fatalf("PATCH project failed: %d %s", rec.Code, rec.Body.String())
	}
	proj, ok := s.store.GetProject("proj-1")
	if !ok || len(proj.Team) != 2 || proj.DefaultWorkMode != "local" || proj.Team[0].PermMode != protocol.PermYolo {
		t.Fatalf("project team not saved: %+v", proj)
	}

	// 2. Save a project memory via POST /api/memories and verify hash-deduped injection.
	memBody, _ := json.Marshal(memory.Item{
		Scope:     memory.ScopeProject,
		Kind:      memory.KindDecision,
		Title:     "默认单人直达",
		Content:   "未点名时只唤醒一位成员，防止多 Agent 浪费 Token",
		ProjectID: "proj-1",
		Pinned:    true,
	})
	rec = httptest.NewRecorder()
	f.mux.ServeHTTP(rec, httptest.NewRequest(http.MethodPost, "/api/memories", bytes.NewReader(memBody)))
	if rec.Code != http.StatusOK {
		t.Fatalf("POST /api/memories failed: %d %s", rec.Code, rec.Body.String())
	}

	// First turn injects the memory block.
	f.send("按既定规范实现")
	first := f.codex.receive(t, "[共享记忆]")
	if !strings.Contains(first.Prompt, "默认单人直达") {
		t.Fatalf("expected project memory in prompt: %s", first.Prompt)
	}
	f.codex.finish("好的", "success")
	f.waitFor(1, 0, 0)

	// Second turn with unchanged memories MUST NOT re-inject the same memory block (saves tokens).
	f.send("继续下一步")
	second := f.codex.receive(t, "继续下一步")
	if strings.Contains(second.Prompt, "[共享记忆]") {
		t.Fatalf("unchanged memory block should be deduplicated on second turn: %s", second.Prompt)
	}
	f.codex.finish("完成", "success")
	f.waitFor(2, 0, 0)
}

func TestAIO2CrossReviewAssignmentsAndHandoffCard(t *testing.T) {
	f, dir, _ := setupBoard(t)
	s := f.server
	s.registerCollabRoutes(f.mux)

	// Create a real file diff in the workspace.
	if err := os.WriteFile(filepath.Join(dir, "app.txt"), []byte("hello aio 2.0\n"), 0o600); err != nil {
		t.Fatal(err)
	}

	// 1. Atomic assignment claim & duplicate scope conflict protection (409).
	claim := func(owner, title, scope string) int {
		body, _ := json.Marshal(map[string]any{"title": title, "scope": scope, "owner_run_id": owner})
		rec := httptest.NewRecorder()
		f.mux.ServeHTTP(rec, httptest.NewRequest(http.MethodPost, "/api/tasks/"+f.taskID+"/assignments", bytes.NewReader(body)))
		return rec.Code
	}
	if code := claim("run-dev", "后端接口改造", "internal/daemon"); code != http.StatusCreated {
		t.Fatalf("first claim failed: %d", code)
	}
	if code := claim("run-qa", "重复改造后端", "internal/daemon"); code != http.StatusConflict {
		t.Fatalf("expected 409 conflict on overlapping scope claim, got %d", code)
	}

	// 2. One-click cross-review with inline diff comments dispatches to QA peer in readonly mode.
	revBody, _ := json.Marshal(map[string]any{
		"mode":  "review",
		"focus": "检查边界条件",
		"comments": []map[string]any{
			{"path": "app.txt", "line": 1, "snippet": "hello aio 2.0", "comment": "确认编码格式"},
		},
	})
	rec := httptest.NewRecorder()
	f.mux.ServeHTTP(rec, httptest.NewRequest(http.MethodPost, "/api/tasks/"+f.taskID+"/review", bytes.NewReader(revBody)))
	if rec.Code != http.StatusOK {
		t.Fatalf("cross-review failed: %d %s", rec.Code, rec.Body.String())
	}
	revTurn := f.agy.receive(t, "[AIO 只读模式]")
	if !strings.Contains(revTurn.Prompt, "app.txt:1 — 确认编码格式") || !strings.Contains(revTurn.Prompt, "检查边界条件") {
		t.Fatalf("review prompt missing inline comment or focus: %s", revTurn.Prompt)
	}
	f.agy.finish("评审通过，无阻断问题", "success")
	f.waitFor(1, 0, 0)

	// 3. Lightweight handoff card delivers goal + workspace diff summary directly to target member.
	hoBody, _ := json.Marshal(map[string]any{
		"from_run_id": "run-qa",
		"to_run_id":   "run-dev",
		"summary":     "评审已通过",
		"next_step":   "准备最终验证",
	})
	rec = httptest.NewRecorder()
	f.mux.ServeHTTP(rec, httptest.NewRequest(http.MethodPost, "/api/tasks/"+f.taskID+"/handoff-card", bytes.NewReader(hoBody)))
	if rec.Code != http.StatusOK {
		t.Fatalf("handoff-card failed: %d %s", rec.Code, rec.Body.String())
	}
	hoTurn := f.codex.receive(t, "【轻量交接卡")
	if !strings.Contains(hoTurn.Prompt, "准备最终验证") || !strings.Contains(hoTurn.Prompt, "app.txt") {
		t.Fatalf("handoff prompt missing details: %s", hoTurn.Prompt)
	}
	f.codex.finish("收到，开始验证", "success")
	f.waitFor(2, 0, 0)
}

func TestAIO2ConfigurableMultiRoundDiscussion(t *testing.T) {
	f := newRoomFixture(t)
	f.post("messages", map[string]any{"content": "@所有人 方案讨论", "discuss": true, "max_rounds": 3})
	f.codex.receive(t, "第 1/3 轮")
	f.agy.receive(t, "第 1/3 轮")
	f.codex.finish("c1", "success")
	f.agy.finish("a1", "success")

	f.codex.receive(t, "第 2/3 轮")
	f.agy.receive(t, "第 2/3 轮")
	f.codex.finish("c2", "success")
	f.agy.finish("a2", "success")

	f.codex.receive(t, "第 3/3 轮")
	f.agy.receive(t, "第 3/3 轮")
	f.codex.finish("c3", "success")
	f.agy.finish("a3", "success")
	f.waitFor(6, 0, 0)
}
