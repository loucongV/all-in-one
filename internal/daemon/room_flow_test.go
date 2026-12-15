package daemon

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"net/http"
	"net/http/httptest"
	"slices"
	"strings"
	"sync/atomic"
	"testing"
	"time"

	"github.com/loucongV/all-in-one/internal/agentproto"
	"github.com/loucongV/all-in-one/internal/protocol"
)

// Keep turns open until the test explicitly finishes them. This also exercises
// the real daemon status, completion and room persistence callbacks.
type conversationDriver struct {
	name    string
	session *conversationSession
}

func (d conversationDriver) Name() string { return d.name }
func (d conversationDriver) Open(cfg agentproto.LaunchConfig, emit agentproto.EventSink) (agentproto.Session, error) {
	d.session.cfg = cfg
	d.session.emit = emit
	return d.session, nil
}

type conversationSession struct {
	stubStructuredSession
	busy     atomic.Bool
	requests chan agentproto.TurnOptions
}

func (s *conversationSession) IsBusy() bool { return s.busy.Load() }
func (s *conversationSession) SendTurn(_ context.Context, opts agentproto.TurnOptions) error {
	steer := s.busy.Swap(true)
	if steer && s.cfg.Agent != "codex" {
		return errors.New("busy")
	}
	s.emit(agentproto.Event{Type: agentproto.EventUserMessage, Text: opts.Prompt})
	if !steer {
		s.emit(agentproto.Event{Type: agentproto.EventTurnStart})
	}
	s.requests <- opts
	return nil
}
func (s *conversationSession) finish(text, status string) {
	s.busy.Store(false)
	s.emit(agentproto.Event{Type: agentproto.EventTurnComplete, Status: status, Text: text})
}
func (s *conversationSession) Interrupt(context.Context) error {
	s.finish("unfinished", "interrupted")
	return nil
}
func (s *conversationSession) receive(t *testing.T, contains string) agentproto.TurnOptions {
	t.Helper()
	select {
	case opts := <-s.requests:
		if !strings.Contains(opts.Prompt, contains) {
			t.Fatalf("want %q in %q", contains, opts.Prompt)
		}
		return opts
	case <-time.After(3 * time.Second):
		t.Fatalf("no %s prompt for %q", s.cfg.Agent, contains)
	}
	return agentproto.TurnOptions{}
}

type roomFixture struct {
	t          *testing.T
	server     *Server
	mux        *http.ServeMux
	taskID     string
	codex, agy *conversationSession
}

func newRoomFixture(t *testing.T) *roomFixture {
	t.Helper()
	s, mux, task, runs := newTestRoomServer(t)
	t.Cleanup(s.Shutdown)
	s.registerStructuredRoutes(mux)
	f := &roomFixture{t: t, server: s, mux: mux, taskID: task.ID}
	task.LeadRunID = runs[0].ID
	if err := s.store.UpdateTask(task); err != nil {
		t.Fatal(err)
	}
	for i, agent := range []string{"codex", "agy"} {
		run := runs[i]
		run.Agent = agent
		run.ExecMode = "structured"
		if err := s.store.UpdateRun(run); err != nil {
			t.Fatal(err)
		}
		session := &conversationSession{requests: make(chan agentproto.TurnOptions, 16)}
		if i == 0 {
			f.codex = session
		} else {
			f.agy = session
		}
		s.proto.RegisterDriver(conversationDriver{name: agent, session: session})
	}
	return f
}

func (f *roomFixture) post(path string, req map[string]any) protocol.RoomMessage {
	f.t.Helper()
	raw, _ := json.Marshal(req)
	rec := httptest.NewRecorder()
	if !strings.HasPrefix(path, "/") {
		path = "/api/tasks/" + f.taskID + "/room/" + path
	}
	f.mux.ServeHTTP(rec, httptest.NewRequest("POST", path, bytes.NewReader(raw)))
	var response struct {
		Message  protocol.RoomMessage
		Warnings []string
	}
	if rec.Code != 200 || json.Unmarshal(rec.Body.Bytes(), &response) != nil || len(response.Warnings) > 0 {
		f.t.Fatalf("POST %s: %d %s", path, rec.Code, rec.Body.String())
	}
	return response.Message
}
func (f *roomFixture) send(text string) protocol.RoomMessage {
	return f.post("messages", map[string]any{"content": text})
}

func (f *roomFixture) setPermission(id string, mode protocol.PermMode) {
	f.t.Helper()
	run, ok := f.server.store.GetRun(id)
	if !ok {
		f.t.Fatalf("missing run %s", id)
	}
	run.PermMode = mode
	if err := f.server.store.UpdateRun(run); err != nil {
		f.t.Fatal(err)
	}
}

func (f *roomFixture) waitFor(replies, waiting, round int) {
	f.t.Helper()
	deadline := time.Now().Add(3 * time.Second)
	for {
		queue, disc := f.server.roomFlow(f.taskID).snapshot()
		f.server.roomMu.Lock()
		msgs := f.server.loadRoomMessagesLocked(f.taskID)
		f.server.roomMu.Unlock()
		n := 0
		for _, m := range msgs {
			if m.Kind == protocol.RoomMsgAgent {
				n++
			}
		}
		if replies == n && len(queue) == waiting && ((round == 0 && disc == nil) || disc["round"] == round) {
			return
		}
		if time.Now().After(deadline) {
			f.t.Fatalf("replies=%d queue=%v discussion=%v", n, queue, disc)
		}
		time.Sleep(5 * time.Millisecond)
	}
}

func TestRoomStickyGroupAndOneOffMention(t *testing.T) {
	f := newRoomFixture(t)
	// Explicit multi-mention wakes both members for that turn only.
	f.send("@codex @agy 先说说想法")
	f.codex.receive(t, "想法")
	f.agy.receive(t, "想法")
	f.agy.finish("same", "success")
	f.codex.finish("same", "success")
	f.waitFor(2, 0, 0)
	// Follow-up without @ MUST default to a SINGLE responder (never auto-broadcast to all).
	if msg := f.send("继续"); len(msg.TargetRunIDs) != 1 {
		t.Fatalf("expected single default responder to save tokens, got: %+v", msg)
	}
	f.codex.receive(t, "继续")
	f.codex.finish("same", "success")
	f.waitFor(3, 0, 0)
	// Explicit @agy switches the sticky single responder to agy.
	if msg := f.send("@agy 单独回答"); !slices.Equal(msg.TargetRunIDs, []string{"run-qa"}) {
		t.Fatal(msg)
	}
	f.agy.receive(t, "单独回答")
	f.agy.finish("same", "success")
	f.waitFor(4, 0, 0)
	// Next un-@ed message continues with agy alone.
	if msg := f.send("继续跟进"); !slices.Equal(msg.TargetRunIDs, []string{"run-qa"}) {
		t.Fatalf("expected sticky single responder run-qa, got: %+v", msg)
	}
	f.agy.receive(t, "继续跟进")
	f.agy.finish("same", "success")
	f.waitFor(5, 0, 0)
	// Explicitly passing target_run_ids still wakes multiple members on demand.
	if msg := f.post("messages", map[string]any{"content": "双人并发", "target_run_ids": []string{"run-dev", "run-qa"}}); len(msg.TargetRunIDs) != 2 {
		t.Fatalf("explicit multi target failed: %+v", msg)
	}
	f.codex.receive(t, "双人并发")
	f.agy.receive(t, "双人并发")
	f.codex.finish("ok", "success")
	f.agy.finish("ok", "success")
	f.waitFor(7, 0, 0)
}

func TestRoomSteerQueueFIFOAndCancel(t *testing.T) {
	f := newRoomFixture(t)
	both := []string{"run-dev", "run-qa"}
	f.send("@所有人 开始")
	f.agy.receive(t, "开始")
	f.codex.receive(t, "开始")
	f.post("messages", map[string]any{"content": "补充", "target_run_ids": both})
	f.codex.receive(t, "补充")
	f.post("messages", map[string]any{"content": "下一轮", "target_run_ids": both, "queue_if_busy": true, "images": []string{"image.png"}})
	remove := f.send("@agy 取消这条")
	f.waitFor(0, 4, 0)
	f.post("action", map[string]any{"action": "cancel", "run_id": "run-qa", "message_id": remove.ID})
	f.waitFor(0, 3, 0)
	f.agy.finish("first", "success")
	f.agy.receive(t, "补充")
	f.agy.finish("second", "success")
	if !slices.Equal(f.agy.receive(t, "下一轮").Images, []string{"image.png"}) {
		t.Fatal("queued image lost")
	}
	f.agy.finish("third", "success")
	f.waitFor(3, 1, 0)
	f.codex.finish("steered", "success")
	f.codex.receive(t, "下一轮")
	f.codex.finish("later", "success")
	f.waitFor(5, 0, 0)
	if len(f.agy.requests) != 0 || len(f.codex.requests) != 0 {
		t.Fatal("unexpected extra turn")
	}
}

func TestRoomForceSendAndStop(t *testing.T) {
	f := newRoomFixture(t)
	f.send("@agy first")
	f.agy.receive(t, "first")
	msg := f.send("@agy urgent")
	f.post("action", map[string]any{"action": "interrupt_and_send", "message_id": msg.ID, "run_id": "run-qa"})
	f.agy.receive(t, "urgent")
	f.send("@agy should not run")
	f.post("/api/runs/run-qa/interrupt", nil)
	f.waitFor(0, 0, 0)
	if len(f.agy.requests) != 0 || f.agy.busy.Load() {
		t.Fatal("stop reactivated the queue")
	}
}

func TestRoomDiscussionWaitsForPeersThenStops(t *testing.T) {
	f := newRoomFixture(t)
	f.setPermission("run-dev", protocol.PermYolo)
	f.setPermission("run-qa", protocol.PermAuto)
	f.send("@agy earlier")
	f.agy.receive(t, "earlier")
	f.post("messages", map[string]any{"content": "@所有人 design", "discuss": true})
	if got := f.codex.receive(t, "第 1/2 轮").PermMode; got != protocol.PermYolo {
		t.Errorf("codex first round permission = %q", got)
	}
	f.codex.finish("codex-opinion", "success")
	f.waitFor(1, 1, 1)
	// A queued delivery must use the current member setting, not the enqueue-time value.
	f.setPermission("run-qa", protocol.PermYolo)
	f.agy.finish("older answer", "success")
	if got := f.agy.receive(t, "第 1/2 轮").PermMode; got != protocol.PermYolo {
		t.Errorf("agy queued permission = %q", got)
	}
	f.waitFor(2, 0, 1)
	if len(f.codex.requests) > 0 {
		t.Fatal("old answer advanced discussion")
	}
	f.setPermission("run-dev", protocol.PermAuto)
	f.agy.finish("agy-opinion", "success")
	if msg := f.codex.receive(t, "agy-opinion"); strings.Contains(msg.Prompt, "older answer") || strings.Contains(msg.Prompt, "codex-opinion") || msg.PermMode != protocol.PermAuto {
		t.Fatalf("unexpected codex follow-up: %+v", msg)
	}
	if got := f.agy.receive(t, "codex-opinion").PermMode; got != protocol.PermYolo {
		t.Errorf("agy second round permission = %q", got)
	}
	f.waitFor(3, 0, 2)
	f.codex.finish("codex conclusion", "success")
	f.agy.finish("agy conclusion", "success")
	f.waitFor(5, 0, 0)
	if len(f.codex.requests)+len(f.agy.requests) != 0 {
		t.Fatal("unbounded discussion")
	}
}

func TestRoomDiscussionCancellationAndFailures(t *testing.T) {
	for _, stop := range []string{"error", "interrupted", agentproto.TurnIncomplete, "empty", "manual", "redirect"} {
		t.Run(stop, func(t *testing.T) {
			f := newRoomFixture(t)
			msg := f.post("messages", map[string]any{"content": "@所有人 design", "discuss": true})
			f.agy.receive(t, "design")
			f.codex.receive(t, "design")
			n := 1
			switch stop {
			case "manual":
				f.post("action", map[string]any{"action": "end_discussion", "message_id": msg.ID})
				f.agy.finish("first", "success")
				n++
			case "redirect":
				f.send("@codex change")
				f.codex.receive(t, "change")
				f.agy.finish("first", "success")
				n++
			case agentproto.TurnIncomplete:
				f.agy.emit(agentproto.Event{Type: agentproto.EventSessionInit, ExternalSessionID: "discussion-session"})
				f.agy.finish("", agentproto.TurnIncomplete)
				n++
			case "empty":
				f.agy.finish("", "success")
			default:
				f.agy.finish("partial", stop)
			}
			f.codex.finish("answer", "success")
			f.waitFor(n, 0, 0)
			if stop == agentproto.TurnIncomplete {
				f.server.roomMu.Lock()
				messages := f.server.loadRoomMessagesLocked(f.taskID)
				f.server.roomMu.Unlock()
				for _, m := range messages {
					if m.Kind == protocol.RoomMsgAgent && m.SenderAgent == "agy" && (m.CanResume || m.IncompleteReason == "") {
						t.Fatalf("incomplete discussion should remain read-only: %+v", m)
					}
				}
			}
			if len(f.agy.requests)+len(f.codex.requests) != 0 {
				t.Fatal("unexpected followup")
			}
		})
	}
}

func TestRoomQueueRecoveryRequiresConfirmation(t *testing.T) {
	f := newRoomFixture(t)
	f.send("@agy original")
	f.agy.receive(t, "original")
	msg := f.send("@agy pending")
	f.server.roomFlows.Delete(f.taskID) // force a reload from disk
	queue, _ := f.server.roomFlow(f.taskID).snapshot()
	if len(queue) != 1 || queue[0]["held"] != true {
		t.Fatal(queue)
	}
	f.agy.finish("ok", "success")
	f.waitFor(1, 1, 0)
	if len(f.agy.requests) != 0 {
		t.Fatal("replayed without confirmation")
	}
	f.post("action", map[string]any{"action": "send_now", "message_id": msg.ID, "run_id": "run-qa"})
	f.agy.receive(t, "pending")
}

func TestQueuedMessageDeferredUntilDispatchedAndOrderAligned(t *testing.T) {
	f := newRoomFixture(t)
	first := f.send("@agy first")
	f.agy.receive(t, "first")

	q1 := f.send("@agy queued-1")
	q2 := f.post("messages", map[string]any{"content": "@agy queued-2", "images": []string{"shot.png"}})
	f.waitFor(0, 2, 0)

	// While queued, neither q1 nor q2 should appear in persisted room.messages.
	f.server.roomMu.Lock()
	msgs := f.server.loadRoomMessagesLocked(f.taskID)
	f.server.roomMu.Unlock()
	if len(msgs) != 1 || msgs[0].ID != first.ID {
		t.Fatalf("queued messages leaked into room.messages: %+v", msgs)
	}

	// Queue snapshot must carry preview content & images for the queue bar UI.
	queue, _ := f.server.roomFlow(f.taskID).snapshot()
	if len(queue) != 2 || queue[0]["deferred"] != true || queue[0]["content"] != "@agy queued-1" {
		t.Fatalf("unexpected queue[0]: %+v", queue)
	}
	imgs, _ := queue[1]["images"].([]string)
	if queue[1]["deferred"] != true || queue[1]["content"] != "@agy queued-2" || !slices.Equal(imgs, []string{"shot.png"}) {
		t.Fatalf("unexpected queue[1]: %+v", queue)
	}

	// Canceling a deferred queued item leaves zero orphan bubbles or system notices.
	f.post("action", map[string]any{"action": "cancel", "run_id": "run-qa", "message_id": q2.ID})
	f.waitFor(0, 1, 0)
	f.server.roomMu.Lock()
	msgs = f.server.loadRoomMessagesLocked(f.taskID)
	f.server.roomMu.Unlock()
	if len(msgs) != 1 || msgs[0].ID != first.ID {
		t.Fatalf("cancel left unexpected room messages: %+v", msgs)
	}

	// When turn 1 finishes, reply 1 is persisted BEFORE q1 is dequeued and committed.
	f.agy.finish("first-reply", "success")
	f.agy.receive(t, "queued-1")
	f.waitFor(1, 0, 0)
	f.agy.finish("second-reply", "success")
	f.waitFor(2, 0, 0)

	f.server.roomMu.Lock()
	msgs = f.server.loadRoomMessagesLocked(f.taskID)
	f.server.roomMu.Unlock()
	if len(msgs) != 4 {
		t.Fatalf("expected 4 chronological messages, got %d: %+v", len(msgs), msgs)
	}
	if msgs[0].ID != first.ID || msgs[1].Content != "first-reply" || msgs[2].ID != q1.ID || msgs[3].Content != "second-reply" {
		t.Fatalf("misaligned timeline order: %+v", msgs)
	}
}

func TestQueuedMessageMultiTargetCommitsOnceAndPersistsAcrossReload(t *testing.T) {
	f := newRoomFixture(t)
	f.send("@所有人 start")
	f.codex.receive(t, "start")
	f.agy.receive(t, "start")

	both := []string{"run-dev", "run-qa"}
	later := f.post("messages", map[string]any{"content": "下一轮", "target_run_ids": both, "queue_if_busy": true})
	f.waitFor(0, 2, 0)

	f.server.roomMu.Lock()
	before := f.server.loadRoomMessagesLocked(f.taskID)
	f.server.roomMu.Unlock()
	for _, m := range before {
		if m.ID == later.ID {
			t.Fatalf("deferred multi-target message leaked early: %+v", m)
		}
	}

	// Simulate daemon reload from disk; held items keep preview content & deferred payload.
	f.server.roomFlows.Delete(f.taskID)
	queue, _ := f.server.roomFlow(f.taskID).snapshot()
	if len(queue) != 2 || queue[0]["held"] != true || queue[0]["content"] != "下一轮" || queue[1]["content"] != "下一轮" {
		t.Fatalf("unexpected recovered queue: %+v", queue)
	}

	f.agy.finish("agy-1", "success")
	f.waitFor(1, 2, 0)
	f.post("action", map[string]any{"action": "send_now", "message_id": later.ID, "run_id": "run-qa"})
	f.agy.receive(t, "下一轮")

	f.codex.finish("codex-1", "success")
	f.waitFor(2, 1, 0)
	f.post("action", map[string]any{"action": "send_now", "message_id": later.ID, "run_id": "run-dev"})
	f.codex.receive(t, "下一轮")

	f.agy.finish("agy-2", "success")
	f.codex.finish("codex-2", "success")
	f.waitFor(4, 0, 0)

	f.server.roomMu.Lock()
	after := f.server.loadRoomMessagesLocked(f.taskID)
	f.server.roomMu.Unlock()
	count := 0
	for _, m := range after {
		if m.ID == later.ID {
			count++
		}
	}
	if count != 1 {
		t.Fatalf("expected later message committed once, got %d in %+v", count, after)
	}
}

func TestQueuedMessageInterruptAndSendCommitsImmediately(t *testing.T) {
	f := newRoomFixture(t)
	f.send("@agy slow")
	f.agy.receive(t, "slow")

	urgent := f.send("@agy urgent")
	f.waitFor(0, 1, 0)
	f.post("action", map[string]any{"action": "interrupt_and_send", "message_id": urgent.ID, "run_id": "run-qa"})
	f.agy.receive(t, "urgent")
	f.waitFor(0, 0, 0)

	f.server.roomMu.Lock()
	msgs := f.server.loadRoomMessagesLocked(f.taskID)
	f.server.roomMu.Unlock()
	found := false
	for _, m := range msgs {
		if m.ID == urgent.ID {
			found = true
			break
		}
	}
	if !found {
		t.Fatalf("expected urgent message committed on interrupt_and_send, got %+v", msgs)
	}
}

func TestIncompleteTurnKeepsProgressWithoutAdvancingOrCompacting(t *testing.T) {
	f := newRoomFixture(t)
	f.send("@agy 验证构建")
	f.agy.receive(t, "验证构建")
	emit := f.agy.emit
	emit(agentproto.Event{Type: agentproto.EventSessionInit, ExternalSessionID: "session-to-resume"})
	emit(agentproto.Event{Type: agentproto.EventToolUse, ItemID: "first", ToolName: "read_file"})
	emit(agentproto.Event{Type: agentproto.EventToolResult, ItemID: "first", ToolName: "read_file"})
	emit(agentproto.Event{Type: agentproto.EventToolUse, ItemID: "last", ToolName: "run_command", ToolSummary: "npm run build"})
	reason := "未收到构建结果"
	f.agy.busy.Store(false)
	emit(agentproto.Event{Type: agentproto.EventTurnComplete, Text: "已完成前面的修改 [VERDICT: PASS]", Status: agentproto.TurnIncomplete, Error: reason, Usage: &agentproto.Usage{ContextTokens: 450000}})
	f.waitFor(1, 0, 0)
	s := f.server
	s.roomMu.Lock()
	msgs := s.loadRoomMessagesLocked(f.taskID)
	s.roomMu.Unlock()
	m := msgs[len(msgs)-1]
	if m.IncompleteReason != reason || m.Kind != protocol.RoomMsgAgent || !strings.Contains(m.Content, "修改") || m.Verdict != "" || len(m.Artifacts) > 0 || len(m.Tools) != 2 || m.Tools[0].IsError || !m.Tools[1].IsError || m.Tools[1].Summary != "npm run build" {
		t.Fatalf("unexpected partial reply: %+v", m)
	}
	run, _ := s.store.GetRun(m.SenderRunID)
	if run.Status != protocol.StatusError || run.SessionID != "session-to-resume" || run.StatusDetail != reason {
		t.Fatalf("session lost or incorrect status: %s %s %s", run.Status, run.StatusDetail, run.SessionID)
	}
	if !m.CanResume {
		t.Fatal("direct conversation should support resuming")
	}
	req := map[string]any{"content": "继续验证", "target_run_ids": []string{m.SenderRunID}, "resume_message_id": m.ID}
	f.post("messages", req)
	f.agy.receive(t, "继续验证")
	raw, _ := json.Marshal(req)
	rec := httptest.NewRecorder()
	f.mux.ServeHTTP(rec, httptest.NewRequest("POST", "/api/tasks/"+f.taskID+"/room/messages", bytes.NewReader(raw)))
	if rec.Code != http.StatusConflict {
		t.Fatalf("repeated resume accepted: %d", rec.Code)
	}
	f.agy.finish("验证通过", "success")
	f.waitFor(2, 0, 0)
	if len(f.agy.requests) != 0 || len(f.codex.requests) != 0 {
		t.Fatal("unexpected replay or hand-off")
	}
}
