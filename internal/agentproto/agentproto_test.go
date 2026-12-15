package agentproto

import (
	"context"
	"encoding/json"
	"io"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/loucongV/all-in-one/internal/protocol"
)

func TestAgyWireParsingRealFixture(t *testing.T) {
	var events []Event
	sess := &agySession{
		cfg: LaunchConfig{RunID: "run-agy-1", Agent: "agy"},
		emit: func(ev Event) {
			events = append(events, ev)
		},
	}

	fixtureLines := []string{
		`{"event":"init","conversation_id":"fe06b28e-8acf-4f67-aed0-49b7b7bb273f","init":{"cwd":"/tmp/ws","permission_mode":"always-proceed"}}`,
		`{"event":"step_update","step_update":{"conversation_id":"fe06b28e-8acf-4f67-aed0-49b7b7bb273f","step_index":0,"state":"DONE","step_type":"user_input"}}`,
		`{"event":"step_update","step_update":{"conversation_id":"fe06b28e-8acf-4f67-aed0-49b7b7bb273f","step_index":2,"state":"ACTIVE","step_type":"tool","tool_name":"run_command","tool_info":{"name":"run_command","parameters":{"CommandLine":"echo HELLO_AGY"}}}}`,
		`{"event":"step_update","step_update":{"conversation_id":"fe06b28e-8acf-4f67-aed0-49b7b7bb273f","step_index":2,"state":"DONE","step_type":"tool","tool_name":"run_command","duration_seconds":1.12,"tool_info":{"name":"run_command","parameters":{"CommandLine":"echo HELLO_AGY"},"output":"HELLO_AGY\n"}}}`,
		`{"event":"step_update","step_update":{"conversation_id":"fe06b28e-8acf-4f67-aed0-49b7b7bb273f","step_index":3,"state":"ACTIVE","step_type":"agent_response","thinking_delta":"checking output","text_delta":"DONE"}}`,
		`{"event":"step_update","step_update":{"conversation_id":"fe06b28e-8acf-4f67-aed0-49b7b7bb273f","step_index":3,"state":"DONE","step_type":"agent_response","text_delta":"\n","duration_seconds":3.12,"usage":{"input_tokens":2177,"output_tokens":18,"thinking_tokens":16,"cache_read_tokens":7686,"total_tokens":2195}}}`,
		`{"event":"result","result":{"conversation_id":"fe06b28e-8acf-4f67-aed0-49b7b7bb273f","status":"SUCCESS","response":"DONE\n","duration_seconds":7.6,"num_turns":1,"usage":{"input_tokens":4355,"output_tokens":101,"thinking_tokens":56,"cache_read_tokens":15251,"total_tokens":4456}}}`,
	}

	var turn agyTurn
	for _, line := range fixtureLines {
		sess.handleAgyLine([]byte(line), "turn-1", &turn)
	}
	if turn.completion == nil {
		t.Fatal("missing result")
	}
	sess.emit(*turn.completion)
	if sess.ExternalSessionID() != "fe06b28e-8acf-4f67-aed0-49b7b7bb273f" {
		t.Fatalf("unexpected conversation id: %q", sess.ExternalSessionID())
	}

	var sawInit, sawToolUse, sawToolRes, sawThink, sawComplete bool
	var text strings.Builder
	for _, ev := range events {
		switch ev.Type {
		case EventSessionInit:
			sawInit = true
		case EventToolUse:
			sawToolUse = true
			if ev.ToolName != "run_command" || ev.ToolSummary != "echo HELLO_AGY" {
				t.Fatalf("unexpected tool use: %+v", ev)
			}
		case EventToolResult:
			sawToolRes = true
			if !strings.Contains(ev.ToolOutput, "HELLO_AGY") || ev.DurationMs != 1120 {
				t.Fatalf("unexpected tool result: %+v", ev)
			}
		case EventThinkingDelta:
			sawThink = true
		case EventTextDelta:
			text.WriteString(ev.Text)
		case EventTurnComplete:
			sawComplete = true
			if ev.Status != "success" || ev.Text != "DONE" || ev.Usage == nil || ev.Usage.CachedTokens != 15251 {
				t.Fatalf("unexpected turn complete: %+v", ev)
			}
			if ev.Usage.TotalTokens != 4456 || ev.Usage.ContextTokens != 2177+7686+18 {
				t.Fatalf("session total overwrote last step context: %+v", ev.Usage)
			}
		}
	}
	if !sawInit || !sawToolUse || !sawToolRes || !sawThink || !sawComplete {
		t.Fatalf("missing expected events: init=%v toolUse=%v toolRes=%v think=%v complete=%v",
			sawInit, sawToolUse, sawToolRes, sawThink, sawComplete)
	}
	if strings.TrimSpace(text.String()) != "DONE" {
		t.Fatalf("unexpected accumulated text: %q", text.String())
	}
}

func TestCodexJSONRPCParsingAndApproval(t *testing.T) {
	var events []Event
	var written []string
	rPipe, wPipe, err := os.Pipe()
	if err != nil {
		t.Fatal(err)
	}
	defer rPipe.Close()
	defer wPipe.Close()

	sess := &codexSession{
		cfg:              LaunchConfig{RunID: "run-codex-1", Agent: "codex"},
		emit:             func(ev Event) { events = append(events, ev) },
		stdin:            wPipe,
		procAlive:        true,
		threadID:         "01a26564-e7c6-7be3-9f20-72164ebd3f53",
		pendingRPC:       make(map[int64]chan rpcResult),
		pendingApprovals: make(map[string]codexPendingApproval),
		streamedItems:    make(map[string]bool),
		completedTurns:   make(map[string]bool),
	}

	messages := []string{
		`{"method":"turn/started","params":{"threadId":"01a26564-e7c6-7be3-9f20-72164ebd3f53","turn":{"id":"turn-1"}}}`,
		`{"method":"item/started","params":{"threadId":"01a26564-e7c6-7be3-9f20-72164ebd3f53","turnId":"turn-1","item":{"type":"commandExecution","id":"cmd-1","command":"go test ./..."}}}`,
		`{"id":99,"method":"item/commandExecution/requestApproval","params":{"threadId":"01a26564-e7c6-7be3-9f20-72164ebd3f53","turnId":"turn-1","itemId":"cmd-1","command":"go test ./..."}}`,
		`{"method":"item/commandExecution/outputDelta","params":{"threadId":"01a26564-e7c6-7be3-9f20-72164ebd3f53","turnId":"turn-1","itemId":"cmd-1","delta":"ok\n"}}`,
		`{"method":"item/completed","params":{"threadId":"01a26564-e7c6-7be3-9f20-72164ebd3f53","turnId":"turn-1","item":{"type":"commandExecution","id":"cmd-1","command":"go test ./...","aggregatedOutput":"ok\n","exitCode":0,"durationMs":420}}}`,
		`{"method":"item/reasoning/summaryTextDelta","params":{"threadId":"01a26564-e7c6-7be3-9f20-72164ebd3f53","turnId":"turn-1","itemId":"rsn-1","delta":"Tests passed."}}`,
		`{"method":"item/agentMessage/delta","params":{"threadId":"01a26564-e7c6-7be3-9f20-72164ebd3f53","turnId":"turn-1","itemId":"msg-1","delta":"PO"}}`,
		`{"method":"item/agentMessage/delta","params":{"threadId":"01a26564-e7c6-7be3-9f20-72164ebd3f53","turnId":"turn-1","itemId":"msg-1","delta":"NG"}}`,
		`{"method":"item/completed","params":{"threadId":"01a26564-e7c6-7be3-9f20-72164ebd3f53","turnId":"turn-1","item":{"type":"agentMessage","id":"msg-1","text":"PONG"}}}`,
		`{"method":"thread/tokenUsage/updated","params":{"threadId":"01a26564-e7c6-7be3-9f20-72164ebd3f53","turnId":"turn-1","tokenUsage":{"modelContextWindow":200000,"total":{"totalTokens":15788,"inputTokens":15782,"cachedInputTokens":13696,"outputTokens":6,"reasoningOutputTokens":0}}}}`,
		`{"method":"turn/completed","params":{"threadId":"01a26564-e7c6-7be3-9f20-72164ebd3f53","turn":{"id":"turn-1","status":"completed","durationMs":1200}}}`,
		`{"method":"thread/status/changed","params":{"threadId":"01a26564-e7c6-7be3-9f20-72164ebd3f53","status":{"type":"idle"}}}`,
	}

	var approvalID string
	for _, m := range messages {
		sess.handleJSONRPCMessage([]byte(m))
		for _, ev := range events {
			if ev.Type == EventApprovalRequest && approvalID == "" {
				approvalID = ev.ApprovalID
				if err := sess.RespondApproval(context.Background(), ApprovalResponse{
					ApprovalID: approvalID,
					Decision:   "accept",
				}); err != nil {
					t.Fatalf("RespondApproval failed: %v", err)
				}
			}
		}
	}

	buf := make([]byte, 512)
	n, _ := rPipe.Read(buf)
	written = append(written, strings.TrimSpace(string(buf[:n])))
	if len(written) == 0 || !strings.Contains(written[0], `"decision":"accept"`) {
		t.Fatalf("expected approval JSON-RPC reply on stdin, got %v", written)
	}

	completeCount := 0
	var deltas strings.Builder
	var sawApprovalResolved bool
	for _, ev := range events {
		if ev.Type == EventTextDelta {
			deltas.WriteString(ev.Text)
		}
		if ev.Type == EventTurnComplete {
			completeCount++
			if ev.Text != "PONG" || ev.Usage == nil || ev.Usage.ContextWindow != 200000 {
				t.Fatalf("unexpected turn complete: %+v", ev)
			}
		}
		if ev.Type == EventApprovalResolved && ev.ApprovalDecision == "accept" {
			sawApprovalResolved = true
		}
	}
	if completeCount != 1 {
		t.Fatalf("expected deduplicated turn_complete count=1, got %d", completeCount)
	}
	if deltas.String() != "PONG" {
		t.Fatalf("expected PONG without duplicate item/completed text, got %q", deltas.String())
	}
	if !sawApprovalResolved {
		t.Fatalf("expected approval_resolved event")
	}
}

type fakeDriver struct {
	name string
}

type fakeSession struct {
	emit EventSink
	cfg  LaunchConfig
	mu   sync.Mutex
	sid  string
	busy bool
}

func (f *fakeDriver) Name() string { return f.name }
func (f *fakeDriver) Open(cfg LaunchConfig, emit EventSink) (Session, error) {
	return &fakeSession{emit: emit, cfg: cfg, sid: cfg.SessionID}, nil
}
func (s *fakeSession) SendTurn(_ context.Context, opts TurnOptions) error {
	s.mu.Lock()
	if s.sid == "" {
		s.sid = "ext-sess-123"
	}
	sid := s.sid
	s.busy = true
	s.mu.Unlock()

	s.emit(Event{RunID: s.cfg.RunID, Type: EventSessionInit, ExternalSessionID: sid})
	s.emit(Event{RunID: s.cfg.RunID, Type: EventUserMessage, Text: opts.Prompt})
	s.emit(Event{RunID: s.cfg.RunID, Type: EventTurnStart})
	s.emit(Event{RunID: s.cfg.RunID, Type: EventTextDelta, Text: "Hello "})
	s.emit(Event{RunID: s.cfg.RunID, Type: EventTextDelta, Text: "world!"})
	s.emit(Event{RunID: s.cfg.RunID, Type: EventTurnComplete, Status: "success", Text: "Hello world!"})

	s.mu.Lock()
	s.busy = false
	s.mu.Unlock()
	return nil
}
func (s *fakeSession) Interrupt(_ context.Context) error                           { return nil }
func (s *fakeSession) RespondApproval(_ context.Context, _ ApprovalResponse) error { return nil }
func (s *fakeSession) UpdateConfig(_ protocol.PermMode, _ string)                  {}
func (s *fakeSession) ExternalSessionID() string                                   { return s.sid }
func (s *fakeSession) IsBusy() bool                                                { return s.busy }
func (s *fakeSession) Close() error                                                { return nil }

func TestManagerPersistenceSubscribeAndCallbacks(t *testing.T) {
	tmp := t.TempDir()
	var mu sync.Mutex
	var gotSID string
	var gotCompleted string
	var statuses []protocol.RunStatus

	mgr := NewManager(tmp, Callbacks{
		OnSessionID: func(runID, externalSessionID string) {
			mu.Lock()
			gotSID = externalSessionID
			mu.Unlock()
		},
		OnStatus: func(runID string, status protocol.RunStatus, detail string) {
			mu.Lock()
			statuses = append(statuses, status)
			mu.Unlock()
		},
		OnTurnComplete: func(ev Event, prompt string) {
			mu.Lock()
			gotCompleted = ev.Text
			mu.Unlock()
		},
	})
	mgr.RegisterDriver(&fakeDriver{name: "agy"})

	backlog, sub := mgr.Subscribe("run-1", "agy", 0)
	defer sub.Close()
	if len(backlog) != 0 {
		t.Fatalf("expected empty initial backlog, got %d", len(backlog))
	}

	cfg := LaunchConfig{RunID: "run-1", Agent: "agy", WorkDir: tmp}
	if err := mgr.SendTurn(context.Background(), cfg, TurnOptions{Prompt: "say hi"}); err != nil {
		t.Fatalf("SendTurn failed: %v", err)
	}

	var received []Event
	deadline := time.After(2 * time.Second)
	for len(received) < 6 {
		select {
		case ev := <-sub.Events():
			received = append(received, ev)
		case <-deadline:
			t.Fatalf("timed out waiting for subscribed events, got %d", len(received))
		}
	}

	mu.Lock()
	if gotSID != "ext-sess-123" {
		t.Fatalf("expected session callback ext-sess-123, got %q", gotSID)
	}
	if gotCompleted != "Hello world!" {
		t.Fatalf("expected turn complete callback Hello world!, got %q", gotCompleted)
	}
	if len(statuses) < 2 || statuses[len(statuses)-1] != protocol.StatusDone {
		t.Fatalf("unexpected status transitions: %v", statuses)
	}
	mu.Unlock()

	// Verify persistence on disk by opening a brand new Manager instance (simulates aio reload-daemon!)
	eventsPath := filepath.Join(tmp, "runs", "run-1", "events.jsonl")
	raw, err := os.ReadFile(eventsPath)
	if err != nil || len(raw) == 0 {
		t.Fatalf("expected persisted events.jsonl, err=%v", err)
	}
	var first Event
	if err := json.Unmarshal([]byte(strings.Split(strings.TrimSpace(string(raw)), "\n")[0]), &first); err != nil {
		t.Fatalf("invalid jsonl line: %v", err)
	}

	mgr2 := NewManager(tmp, Callbacks{})
	snap := mgr2.Snapshot(protocol.Run{ID: "run-1", Agent: "agy"}, 0)
	if len(snap.Events) != 6 || snap.ExternalSession != "ext-sess-123" || snap.LastSeq != 6 {
		t.Fatalf("unexpected reloaded snapshot: len=%d sid=%q seq=%d", len(snap.Events), snap.ExternalSession, snap.LastSeq)
	}
	msgs, ok := mgr2.ReadChatMessages("run-1")
	if !ok || len(msgs) != 2 || msgs[0].Role != "user" || msgs[1].Text != "Hello world!" {
		t.Fatalf("unexpected ReadChatMessages projection: ok=%v msgs=%+v", ok, msgs)
	}
}

func TestCodexTurnSendsAndResetsEffort(t *testing.T) {
	r, w := io.Pipe()
	defer r.Close()
	defer w.Close()
	driver, err := (&CodexDriver{}).Open(LaunchConfig{}, func(Event) {})
	if err != nil {
		t.Fatal(err)
	}
	s := driver.(*codexSession)
	s.stdin, s.procAlive, s.threadReady, s.threadID, s.threadModel, s.threadEffort = w, true, true, "t", "native", "medium"
	requests := json.NewDecoder(r)
	for _, turn := range []struct{ model, effort, wantModel, wantEffort string }{
		{"chosen", "high", "chosen", "high"}, {"", "", "native", "medium"},
	} {
		s.UpdateConfig("", turn.model)
		done := make(chan error, 1)
		go func() {
			done <- s.SendTurn(context.Background(), TurnOptions{Prompt: "hello", Model: turn.model, Effort: turn.effort})
		}()
		var raw struct {
			ID     int
			Method string
			Params struct{ Model, Effort string }
		}
		if err := requests.Decode(&raw); err != nil {
			t.Fatal(err)
		}
		if raw.Method != "turn/start" || raw.Params.Model != turn.wantModel || raw.Params.Effort != turn.wantEffort {
			t.Fatalf("turn parameters: %+v", raw)
		}
		response, _ := json.Marshal(map[string]any{"id": raw.ID, "result": map[string]any{"turn": map[string]string{"id": "turn-1"}}})
		s.handleJSONRPCMessage(response)
		if err := <-done; err != nil {
			t.Fatal(err)
		}
		s.handleJSONRPCMessage([]byte(`{"method":"turn/completed","params":{"threadId":"t","turn":{"id":"turn-1","status":"completed"}}}`))
	}
}
