package daemon

import (
	"bytes"
	"context"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/gorilla/websocket"
	"github.com/loucongV/all-in-one/internal/adapter"
	"github.com/loucongV/all-in-one/internal/agentproto"
	"github.com/loucongV/all-in-one/internal/protocol"
	"github.com/loucongV/all-in-one/internal/store"
)

type stubStructuredDriver struct {
	name string
}

type stubStructuredSession struct {
	emit agentproto.EventSink
	cfg  agentproto.LaunchConfig
	mu   sync.Mutex
	sid  string
}

func (d *stubStructuredDriver) Name() string { return d.name }
func (d *stubStructuredDriver) Open(cfg agentproto.LaunchConfig, emit agentproto.EventSink) (agentproto.Session, error) {
	return &stubStructuredSession{emit: emit, cfg: cfg, sid: cfg.SessionID}, nil
}
func (s *stubStructuredSession) SendTurn(_ context.Context, opts agentproto.TurnOptions) error {
	s.mu.Lock()
	if s.sid == "" {
		s.sid = "conv-stub-999"
	}
	sid := s.sid
	s.mu.Unlock()

	go func() {
		s.emit(agentproto.Event{RunID: s.cfg.RunID, Type: agentproto.EventSessionInit, ExternalSessionID: sid})
		s.emit(agentproto.Event{RunID: s.cfg.RunID, Type: agentproto.EventUserMessage, Text: opts.Prompt})
		s.emit(agentproto.Event{RunID: s.cfg.RunID, Type: agentproto.EventTurnStart})
		s.emit(agentproto.Event{RunID: s.cfg.RunID, Type: agentproto.EventTextDelta, Text: "Structured reply to: " + opts.Prompt})
		s.emit(agentproto.Event{RunID: s.cfg.RunID, Type: agentproto.EventTurnComplete, Status: "success", Text: "Structured reply to: " + opts.Prompt})
	}()
	return nil
}
func (s *stubStructuredSession) Interrupt(_ context.Context) error { return nil }
func (s *stubStructuredSession) RespondApproval(_ context.Context, _ agentproto.ApprovalResponse) error {
	return nil
}
func (s *stubStructuredSession) UpdateConfig(_ protocol.PermMode, _ string) {}
func (s *stubStructuredSession) ExternalSessionID() string                  { return s.sid }
func (s *stubStructuredSession) IsBusy() bool                               { return false }
func (s *stubStructuredSession) Close() error                               { return nil }

func TestStructuredRunLifecycleEventsAndRoomDispatch(t *testing.T) {
	home := t.TempDir()
	workDir := t.TempDir()
	st, err := store.Open(home)
	if err != nil {
		t.Fatal(err)
	}
	srv := NewServer(st, adapter.DefaultRegistry(), "", "")
	defer srv.Shutdown()
	srv.proto.RegisterDriver(&stubStructuredDriver{name: "agy"})

	mux := http.NewServeMux()
	mux.HandleFunc("POST /api/projects", srv.handleAddProject)
	mux.HandleFunc("POST /api/tasks", srv.handleCreateTask)
	srv.registerStructuredRoutes(mux)
	srv.registerRoomRoutes(mux)

	ts := httptest.NewServer(mux)
	defer ts.Close()

	// 1. Add project
	projResp := mustPostJSON(t, ts.URL+"/api/projects", map[string]any{"repo_path": workDir})
	var proj protocol.Project
	_ = json.Unmarshal(projResp, &proj)

	// 2. Create task with agy -> defaults to exec_mode: "structured"
	taskResp := mustPostJSON(t, ts.URL+"/api/tasks", map[string]any{
		"project_id": proj.ID,
		"title":      "Structured Test",
		"agents":     []string{"agy"},
		"work_mode":  "local",
	})
	var created protocol.CreateTaskResponse
	_ = json.Unmarshal(taskResp, &created)
	if len(created.Runs) != 1 {
		t.Fatalf("expected 1 run, got %d", len(created.Runs))
	}
	run := created.Runs[0]
	if run.ExecMode != "structured" {
		t.Fatalf("expected exec_mode=structured, got %q", run.ExecMode)
	}

	// 3. Connect WS subscriber before sending message
	wsURL := "ws" + strings.TrimPrefix(ts.URL, "http") + "/ws/runs/" + run.ID + "/events?after=0"
	conn, _, err := websocket.DefaultDialer.Dial(wsURL, nil)
	if err != nil {
		t.Fatalf("ws dial: %v", err)
	}
	defer conn.Close()

	// 4. Send message via Task Room API (dispatches into structured run)
	mustPostJSON(t, ts.URL+"/api/tasks/"+created.Task.ID+"/room/messages", map[string]any{
		"content":        "ping structured",
		"target_run_ids": []string{run.ID},
	})

	var sawComplete bool
	_ = conn.SetReadDeadline(time.Now().Add(3 * time.Second))
	for !sawComplete {
		var ev agentproto.Event
		if err := conn.ReadJSON(&ev); err != nil {
			t.Fatalf("ws read: %v", err)
		}
		if ev.Type == agentproto.EventTurnComplete {
			sawComplete = true
			if !strings.Contains(ev.Text, "ping structured") {
				t.Fatalf("unexpected complete text: %q", ev.Text)
			}
		}
	}

	// 5. Verify GET /api/runs/{id}/events persisted the session_id and events
	resp, err := http.Get(ts.URL + "/api/runs/" + run.ID + "/events")
	if err != nil {
		t.Fatal(err)
	}
	defer resp.Body.Close()
	var evSnap struct {
		Run             protocol.Run       `json:"run"`
		ExternalSession string             `json:"external_session"`
		Events          []agentproto.Event `json:"events"`
	}
	_ = json.NewDecoder(resp.Body).Decode(&evSnap)
	if evSnap.ExternalSession != "conv-stub-999" || len(evSnap.Events) < 4 {
		t.Fatalf("unexpected events snapshot: sid=%q len=%d", evSnap.ExternalSession, len(evSnap.Events))
	}

	// 6. Verify Room captured the structured reply cleanly
	deadline := time.Now().Add(2 * time.Second)
	var roomGotAgent bool
	for time.Now().Before(deadline) {
		rResp, err := http.Get(ts.URL + "/api/tasks/" + created.Task.ID + "/room")
		if err != nil {
			t.Fatal(err)
		}
		var room struct {
			Messages []protocol.RoomMessage `json:"messages"`
		}
		_ = json.NewDecoder(rResp.Body).Decode(&room)
		_ = rResp.Body.Close()
		for _, m := range room.Messages {
			if m.Kind == protocol.RoomMsgAgent && strings.Contains(m.Content, "ping structured") {
				roomGotAgent = true
				break
			}
		}
		if roomGotAgent {
			break
		}
		time.Sleep(50 * time.Millisecond)
	}
	if !roomGotAgent {
		t.Fatalf("expected structured turn reply to be captured into task room")
	}
}

func mustPostJSON(t *testing.T, url string, payload any) []byte {
	t.Helper()
	b, _ := json.Marshal(payload)
	resp, err := http.Post(url, "application/json", bytes.NewReader(b))
	if err != nil {
		t.Fatalf("POST %s: %v", url, err)
	}
	defer resp.Body.Close()
	var buf bytes.Buffer
	_, _ = buf.ReadFrom(resp.Body)
	if resp.StatusCode >= 300 {
		t.Fatalf("POST %s returned %d: %s", url, resp.StatusCode, buf.String())
	}
	return buf.Bytes()
}

func TestMemberModelsReachRoomTurns(t *testing.T) {
	st, err := store.Open(t.TempDir())
	if err != nil {
		t.Fatal(err)
	}
	srv := NewServer(st, adapter.DefaultRegistry(), "", "")
	defer srv.Shutdown()
	turns := make(chan agentproto.TurnOptions, 4)
	srv.proto.RegisterDriver(modelTestDriver{turns: turns})
	mux := http.NewServeMux()
	mux.HandleFunc("POST /api/tasks", srv.handleCreateTask)
	mux.HandleFunc("PATCH /api/runs/{id}", srv.handleUpdateRun)
	srv.registerStructuredRoutes(mux)
	ts := httptest.NewServer(mux)
	defer ts.Close()
	var created protocol.CreateTaskResponse
	raw := mustPostJSON(t, ts.URL+"/api/tasks", map[string]any{"free_chat": true, "title": "models", "members": []map[string]string{{"agent": "agy", "model": "alpha"}, {"agent": "agy", "model": "beta"}}})
	if err := json.Unmarshal(raw, &created); err != nil || len(created.Runs) != 2 {
		t.Fatalf("creation: %s", raw)
	}
	send := func(id, want string) {
		t.Helper()
		r, ok := st.GetRun(id)
		if !ok || r.Model != want {
			t.Fatalf("stored model %q, want %q", r.Model, want)
		}
		if err := srv.sendStructuredMessage(r, "test", nil, "", ""); err != nil {
			t.Fatal(err)
		}
		select {
		case turn := <-turns:
			if turn.Model != want {
				t.Fatalf("sent model %q, want %q", turn.Model, want)
			}
		case <-time.After(time.Second):
			t.Fatal("no turn")
		}
	}
	a, b := created.Runs[0].ID, created.Runs[1].ID
	send(a, "alpha")
	send(b, "beta")
	for _, model := range []string{"gamma", ""} {
		body, _ := json.Marshal(map[string]string{"model": model})
		req, _ := http.NewRequest(http.MethodPatch, ts.URL+"/api/runs/"+a, bytes.NewReader(body))
		resp, err := http.DefaultClient.Do(req)
		if err != nil {
			t.Fatal(err)
		}
		resp.Body.Close()
		if resp.StatusCode != 200 {
			t.Fatal(resp.Status)
		}
		send(a, model)
		send(b, "beta")
	}
}

type modelTestDriver struct{ turns chan agentproto.TurnOptions }

func (d modelTestDriver) Name() string { return "agy" }
func (d modelTestDriver) Open(cfg agentproto.LaunchConfig, emit agentproto.EventSink) (agentproto.Session, error) {
	return &modelTestSession{stubStructuredSession: stubStructuredSession{cfg: cfg, emit: emit}, turns: d.turns}, nil
}

type modelTestSession struct {
	stubStructuredSession
	turns chan agentproto.TurnOptions
}

func (s *modelTestSession) SendTurn(_ context.Context, opts agentproto.TurnOptions) error {
	s.turns <- opts
	return nil
}

func TestRoomReplayPreservesUnfinishedTurn(t *testing.T) {
	events := []agentproto.Event{
		{Seq: 1, Type: agentproto.EventSessionInit, Model: "m"},
		{Seq: 2, Type: agentproto.EventTextDelta, Text: "past reply"},
		{Seq: 3, Type: agentproto.EventUsage, Usage: &agentproto.Usage{ContextTokens: 33}},
		{Seq: 4, Type: agentproto.EventTurnComplete, Text: "past reply"},
		{Seq: 5, Type: agentproto.EventTurnStart},
		{Seq: 6, Type: agentproto.EventTextDelta, Text: "live reply"},
	}
	got := roomReplay(events)
	if len(got) != 5 || got[0].Model != "m" || got[1].Usage.ContextTokens != 33 || got[2].Type != agentproto.EventTurnComplete || got[2].Text != "" || got[3].Seq != 5 || got[4].Text != "live reply" || events[3].Text != "past reply" {
		t.Fatalf("unexpected replay: %#v", got)
	}
}

func TestAgyHighUsageAndManualCompactionKeepConversation(t *testing.T) {
	f := newRoomFixture(t)
	f.send("@agy 第一条")
	f.agy.receive(t, "第一条")
	f.agy.emit(agentproto.Event{Type: agentproto.EventSessionInit, ExternalSessionID: "original"})
	f.agy.busy.Store(false)
	f.agy.emit(agentproto.Event{
		Type: agentproto.EventTurnComplete, Status: "success", Text: "收到",
		Usage: &agentproto.Usage{TotalTokens: 2_000_000, ContextTokens: 900_000, ContextWindow: 1_000_000},
	})
	f.waitFor(1, 0, 0)
	s := f.server
	run, _ := s.store.GetRun("run-qa")
	s.roomMu.Lock()
	scheduled := s.autoCompacting[run.ID]
	s.roomMu.Unlock()
	if scheduled || run.SessionID != "original" {
		t.Fatalf("unexpected auto-compaction: scheduled=%v id=%q", scheduled, run.SessionID)
	}
	// Old clients can still call the endpoint after the action disappears.
	rec := httptest.NewRecorder()
	f.mux.ServeHTTP(rec, httptest.NewRequest(http.MethodPost, "/api/runs/run-qa/compact", nil))
	if rec.Code != http.StatusConflict {
		t.Fatalf("manual compaction: %d %s", rec.Code, rec.Body.String())
	}
	run, _ = s.store.GetRun(run.ID)
	if run.SessionID != "original" || !s.proto.HasSession(run.ID) {
		t.Fatalf("lost session %q", run.SessionID)
	}
	f.send("@agy 第二条")
	if opts := f.agy.receive(t, "第二条"); strings.Contains(opts.Prompt, "上下文已压缩") {
		t.Fatalf("unexpected fresh-session summary: %s", opts.Prompt)
	}
	f.agy.finish("完成", "success")
	f.waitFor(2, 0, 0)
}

type compactDriver struct {
	opens, compacts int
}

func (*compactDriver) Name() string { return "codex" }
func (d *compactDriver) Open(cfg agentproto.LaunchConfig, emit agentproto.EventSink) (agentproto.Session, error) {
	d.opens++
	return &compactSession{stubStructuredSession: stubStructuredSession{cfg: cfg, emit: emit, sid: cfg.SessionID}, driver: d}, nil
}

type compactSession struct {
	stubStructuredSession
	driver *compactDriver
}

func (s *compactSession) Compact(context.Context) error {
	s.driver.compacts++
	return nil
}

func TestCodexCompactionUsesOpenThread(t *testing.T) {
	f := newRoomFixture(t)
	d := &compactDriver{}
	f.server.proto.RegisterDriver(d)
	run, _ := f.server.store.GetRun("run-dev")
	run.SessionID = "original-thread"
	if err := f.server.store.UpdateRun(run); err != nil {
		t.Fatal(err)
	}
	for range 2 {
		rec := httptest.NewRecorder()
		f.mux.ServeHTTP(rec, httptest.NewRequest(http.MethodPost, "/api/runs/run-dev/compact", nil))
		if rec.Code != http.StatusOK || !strings.Contains(rec.Body.String(), "native") {
			t.Fatalf("manual compaction: %d %s", rec.Code, rec.Body.String())
		}
	}
	if d.opens != 1 || d.compacts != 2 || f.server.proto.Snapshot(run, 0).ExternalSession != run.SessionID {
		t.Fatalf("compaction did not reuse open session: %+v", d)
	}
}

func TestRoomReplayReportsOnlyTheLatestLegacyEmptyAgyReply(t *testing.T) {
	events := []agentproto.Event{{Seq: 1, Type: agentproto.EventTurnComplete, Agent: "agy", Status: "success", Text: " "}}
	got := roomReplay(events)
	if len(got) != 1 || got[0].Status != "error" || got[0].Error == "" || events[0].Status != "success" {
		t.Fatalf("silent or mutated legacy turn: %+v", got)
	}
	events = append(events, agentproto.Event{Seq: 2, Type: agentproto.EventTurnComplete, Agent: "agy", Status: "success", Text: "已核对"})
	got = roomReplay(events)
	if len(got) != 1 || got[0].Seq != 2 || got[0].Error != "" || got[0].Status != "success" {
		t.Fatalf("stale warning after reply: %+v", got)
	}
}
