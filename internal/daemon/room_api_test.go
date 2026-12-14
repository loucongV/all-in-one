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
	"time"

	"github.com/loucongV/all-in-one/internal/adapter"
	"github.com/loucongV/all-in-one/internal/agentproto"
	"github.com/loucongV/all-in-one/internal/protocol"
	"github.com/loucongV/all-in-one/internal/store"
)

func TestLatestTurnTraceKeepsStepsAcrossSteering(t *testing.T) {
	events := []agentproto.Event{
		{Type: agentproto.EventThinkingDelta, TurnID: "old", Text: "old turn"},
		{Type: agentproto.EventTurnComplete, TurnID: "old"},
		{Type: agentproto.EventTurnStart, TurnID: "current"},
		{Type: agentproto.EventThinkingDelta, TurnID: "current", Text: "before"},
		{Type: agentproto.EventToolUse, TurnID: "current", ItemID: "step", ToolName: "read"},
		{Type: agentproto.EventUserMessage, TurnID: "current", Text: "additional instruction"},
		{Type: agentproto.EventToolResult, TurnID: "current", ItemID: "step", ToolOutput: "done"},
		{Type: agentproto.EventThinkingDelta, TurnID: "current", Text: " after"},
		{Type: agentproto.EventTurnComplete, TurnID: "current"},
	}
	trace := latestTurnTrace(events)
	if trace.Thinking != "before after" || len(trace.Tools) != 1 || trace.Tools[0].Name != "read" || trace.Tools[0].Output != "done" {
		t.Fatalf("steering split a single turn: %+v", trace)
	}
	events = append(events, agentproto.Event{Type: agentproto.EventUserMessage}, agentproto.Event{Type: agentproto.EventTurnComplete})
	if next := latestTurnTrace(events); next.Thinking != "" || len(next.Tools) != 0 {
		t.Fatalf("previous steps leaked into a later turn: %+v", next)
	}
}

func newTestRoomServer(t *testing.T) (*Server, *http.ServeMux, protocol.Task, []protocol.Run) {
	t.Helper()
	home := t.TempDir()
	st, err := store.Open(home)
	if err != nil {
		t.Fatalf("open store: %v", err)
	}
	repoDir := filepath.Join(home, "repo")
	if err := os.MkdirAll(repoDir, 0o755); err != nil {
		t.Fatalf("mkdir repo: %v", err)
	}
	proj := protocol.Project{ID: "proj-1", Name: "demo", RepoPath: repoDir, CreatedAt: time.Now()}
	if _, err := st.AddProject(proj); err != nil {
		t.Fatalf("add project: %v", err)
	}
	task := protocol.Task{ID: "task-1", ProjectID: proj.ID, Title: "登录鉴权改造", CreatedAt: time.Now()}
	runs := []protocol.Run{
		{ID: "run-dev", TaskID: task.ID, ProjectID: proj.ID, Agent: "codex", Role: "backend", WorktreePath: repoDir, Status: protocol.StatusDone, StartedAt: time.Now(), UpdatedAt: time.Now()},
		{ID: "run-qa", TaskID: task.ID, ProjectID: proj.ID, Agent: "claude", Role: "qa", WorktreePath: repoDir, Status: protocol.StatusDone, StartedAt: time.Now(), UpdatedAt: time.Now()},
	}
	if err := st.AddTask(task, runs); err != nil {
		t.Fatalf("add task: %v", err)
	}
	srv := NewServer(st, adapter.DefaultRegistry(), filepath.Join(home, "aio.sock"), "aio")
	mux := http.NewServeMux()
	srv.registerRoomRoutes(mux)
	return srv, mux, task, runs
}

func TestRoomDefaultRelayOffAndMentionResolution(t *testing.T) {
	srv, mux, task, _ := newTestRoomServer(t)

	// 1. Default room state must have auto-relay OFF.
	req := httptest.NewRequest(http.MethodGet, "/api/tasks/"+task.ID+"/room", nil)
	rec := httptest.NewRecorder()
	mux.ServeHTTP(rec, req)
	if rec.Code != http.StatusOK {
		t.Fatalf("GET room status = %d: %s", rec.Code, rec.Body.String())
	}
	var roomResp struct {
		Relay    protocol.TaskRelayConfig `json:"relay"`
		Messages []protocol.RoomMessage   `json:"messages"`
	}
	if err := json.Unmarshal(rec.Body.Bytes(), &roomResp); err != nil {
		t.Fatalf("decode room: %v", err)
	}
	if roomResp.Relay.Enabled {
		t.Fatalf("expected default relay.enabled=false, got true")
	}
	if len(roomResp.Relay.Rules) != 0 {
		t.Fatalf("expected zero default rules, got %d", len(roomResp.Relay.Rules))
	}

	// 2. Post user message mentioning @开发 with an intermediate artifact (no_dispatch=true since PTY isn't started in unit test).
	payload := map[string]any{
		"content":          "@开发 请先实现 JWT 刷新接口",
		"artifact_name":    "spec.md",
		"artifact_content": "# JWT Spec\n- refresh endpoint",
		"no_dispatch":      true,
	}
	raw, _ := json.Marshal(payload)
	postReq := httptest.NewRequest(http.MethodPost, "/api/tasks/"+task.ID+"/room/messages", bytes.NewReader(raw))
	postRec := httptest.NewRecorder()
	mux.ServeHTTP(postRec, postReq)
	if postRec.Code != http.StatusOK {
		t.Fatalf("POST room message status = %d: %s", postRec.Code, postRec.Body.String())
	}
	var postResp struct {
		Message protocol.RoomMessage `json:"message"`
	}
	if err := json.Unmarshal(postRec.Body.Bytes(), &postResp); err != nil {
		t.Fatalf("decode post: %v", err)
	}
	if len(postResp.Message.TargetRunIDs) != 1 || postResp.Message.TargetRunIDs[0] != "run-dev" {
		t.Fatalf("expected @开发 to resolve to run-dev, got %v", postResp.Message.TargetRunIDs)
	}

	// 3. Artifact is stored outside user repo under ~/.aio/tasks/<id>/artifacts/
	artPath := filepath.Join(srv.taskArtifactsDir(task.ID), "spec.md")
	if _, err := os.Stat(artPath); err != nil {
		t.Fatalf("expected artifact at %s: %v", artPath, err)
	}
	// Verify artifact read API works and rejects traversal.
	artReq := httptest.NewRequest(http.MethodGet, "/api/tasks/"+task.ID+"/artifacts/spec.md", nil)
	artRec := httptest.NewRecorder()
	mux.ServeHTTP(artRec, artReq)
	if artRec.Code != http.StatusOK || !strings.Contains(artRec.Body.String(), "JWT Spec") {
		t.Fatalf("GET artifact unexpected: %d %s", artRec.Code, artRec.Body.String())
	}
	badReq := httptest.NewRequest(http.MethodGet, "/api/tasks/"+task.ID+"/artifacts/..%2Fsecret.txt", nil)
	badRec := httptest.NewRecorder()
	mux.ServeHTTP(badRec, badReq)
	if badRec.Code == http.StatusOK {
		t.Fatalf("expected path traversal artifact read to fail")
	}
}

func TestRoomRelayOrchestrationAcceptAndOverview(t *testing.T) {
	_, mux, task, _ := newTestRoomServer(t)

	// 1. User explicitly orchestrates Dev <-> QA loop & enables it.
	relayCfg := protocol.TaskRelayConfig{
		Enabled:   true,
		MaxRounds: 4,
		Rules: []protocol.RelayRule{
			{FromRole: "backend", Condition: protocol.RelayCondAlways, ToRole: "qa"},
			{FromRole: "qa", Condition: protocol.RelayCondOnBug, ToRole: "backend"},
			{FromRole: "qa", Condition: protocol.RelayCondOnPass, ToRole: "user"},
		},
	}
	raw, _ := json.Marshal(relayCfg)
	putReq := httptest.NewRequest(http.MethodPut, "/api/tasks/"+task.ID+"/room/relay", bytes.NewReader(raw))
	putRec := httptest.NewRecorder()
	mux.ServeHTTP(putRec, putReq)
	if putRec.Code != http.StatusOK {
		t.Fatalf("PUT relay status = %d: %s", putRec.Code, putRec.Body.String())
	}

	// 2. Acceptance marks task accepted and pauses relay WITHOUT auto-merging or deploying.
	accReq := httptest.NewRequest(http.MethodPost, "/api/tasks/"+task.ID+"/room/accept", strings.NewReader(`{"action":"accept"}`))
	accRec := httptest.NewRecorder()
	mux.ServeHTTP(accRec, accReq)
	if accRec.Code != http.StatusOK {
		t.Fatalf("POST accept status = %d: %s", accRec.Code, accRec.Body.String())
	}
	var accResp struct {
		Relay   protocol.TaskRelayConfig `json:"relay"`
		Message protocol.RoomMessage     `json:"message"`
	}
	if err := json.Unmarshal(accRec.Body.Bytes(), &accResp); err != nil {
		t.Fatalf("decode accept: %v", err)
	}
	if accResp.Relay.Acceptance != "accepted" || !accResp.Relay.Paused {
		t.Fatalf("expected acceptance=accepted and paused=true, got %+v", accResp.Relay)
	}

	// 3. Overview returns complete panorama (relay + messages + conversations).
	ovReq := httptest.NewRequest(http.MethodGet, "/api/tasks/"+task.ID+"/overview", nil)
	ovRec := httptest.NewRecorder()
	mux.ServeHTTP(ovRec, ovReq)
	if ovRec.Code != http.StatusOK {
		t.Fatalf("GET overview status = %d: %s", ovRec.Code, ovRec.Body.String())
	}
	var ovResp struct {
		Relay         protocol.TaskRelayConfig `json:"relay"`
		Messages      []protocol.RoomMessage   `json:"messages"`
		Conversations []any                    `json:"conversations"`
	}
	if err := json.Unmarshal(ovRec.Body.Bytes(), &ovResp); err != nil {
		t.Fatalf("decode overview: %v", err)
	}
	if len(ovResp.Messages) == 0 || len(ovResp.Conversations) != 2 {
		t.Fatalf("expected room messages and 2 run conversations, got msgs=%d convs=%d", len(ovResp.Messages), len(ovResp.Conversations))
	}
}

func TestDetectVerdict(t *testing.T) {
	if v := detectVerdict("全部用例通过，[VERDICT: PASS]"); v != protocol.VerdictPass {
		t.Fatalf("expected pass, got %q", v)
	}
	if v := detectVerdict("发现空指针问题，[VERDICT: BUG]"); v != protocol.VerdictBug {
		t.Fatalf("expected bug, got %q", v)
	}
	if v := detectVerdict("发现 BUG：token 过期未刷新，建议返工"); v != protocol.VerdictBug {
		t.Fatalf("expected heuristic bug, got %q", v)
	}
	if v := detectVerdict("代码审阅完成，无阻断问题，建议放行。"); v != protocol.VerdictPass {
		t.Fatalf("expected heuristic pass, got %q", v)
	}
}
