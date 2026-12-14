package agentproto

import (
	"bytes"
	"context"
	"encoding/json"
	"strings"
	"testing"
)

type inputRecorder struct{ bytes.Buffer }

func (*inputRecorder) Close() error { return nil }

func TestCodexQuestionLifecycle(t *testing.T) {
	var events []Event
	out := &inputRecorder{}
	s := &codexSession{procAlive: true, stdin: out, emit: func(ev Event) { events = append(events, ev) },
		pendingApprovals: map[string]codexPendingApproval{}, completedTurns: map[string]bool{}}
	request := []byte(`{"id":"ask","method":"item/tool/requestUserInput","params":{"turnId":"t","itemId":"i","isBlocking":true,"questions":[{"id":"scope","question":"Which?","options":[{"label":"Local","description":"Only here"}]},{"id":"other","isSecret":true,"question":"Secret?"}]}}`)
	s.handleJSONRPCMessage(request)
	if len(events) != 1 || events[0].ApprovalKind != "user_input" || events[0].NonBlocking || len(events[0].Questions) != 2 || !events[0].Questions[1].IsSecret {
		t.Fatalf("unexpected request: %+v", events)
	}
	id := events[0].ApprovalID
	send := func(resp ApprovalResponse) error {
		resp.ApprovalID = id
		return s.RespondApproval(context.Background(), resp)
	}
	if send(ApprovalResponse{Decision: "accept"}) == nil || send(ApprovalResponse{Answers: map[string]string{"scope": "Local", "bad": "invalid"}}) == nil || out.Len() != 0 {
		t.Fatal("invalid response consumed the request")
	}
	resp := ApprovalResponse{Answers: map[string]string{"scope": "Local", "other": "secret-value "}}
	s.procAlive = false
	if send(resp) == nil {
		t.Fatal("expected write failure")
	}
	s.procAlive = true
	if err := send(resp); err != nil {
		t.Fatal(err)
	}
	if send(resp) == nil {
		t.Fatal("duplicate reply accepted")
	}
	var wire struct {
		ID     string
		Result struct {
			Answers map[string]struct{ Answers []string }
		}
	}
	if json.Unmarshal(out.Bytes(), &wire) != nil || wire.ID != "ask" || wire.Result.Answers["other"].Answers[0] != "secret-value " {
		t.Fatal("invalid native response")
	}
	data, _ := json.Marshal(events)
	if bytes.Contains(data, []byte("secret-value")) || events[len(events)-1].Type != EventApprovalResolved {
		t.Fatal("unexpected resolution event")
	}
	s.handleJSONRPCMessage(request)
	id = events[len(events)-1].ApprovalID
	s.handleNotification("serverRequest/resolved", json.RawMessage(`{"requestId":"ask"}`))
	if send(resp) == nil || events[len(events)-1].ApprovalID != id || events[len(events)-1].Type != EventApprovalResolved {
		t.Fatal("stale request remained active")
	}
	s.handleJSONRPCMessage(request)
	id = events[len(events)-1].ApprovalID
	s.handleNotification("turn/completed", json.RawMessage(`{"turn":{"id":"t","status":"interrupted"}}`))
	if send(resp) == nil {
		t.Fatal("interrupted request remained active")
	}
}

func TestAsyncCodexQuestionSeparatedFromResponse(t *testing.T) {
	var text strings.Builder
	var final string
	asked := 0
	s := &codexSession{streamedItems: map[string]bool{}, completedTurns: map[string]bool{}, emit: func(ev Event) {
		switch ev.Type {
		case EventQuestion:
			asked++
			if len(ev.Questions) != 1 || len(ev.Questions[0].Options) != 2 || ev.Questions[0].Options[1].Label != "B" {
				t.Fatal("missing options")
			}
		case EventTextDelta:
			text.WriteString(ev.Text)
		case EventTurnComplete:
			final = ev.Text
		}
	}}
	s.handleNotification("turn/started", json.RawMessage(`{"turn":{"id":"t"}}`))
	s.handleNotification("item/completed", json.RawMessage(`{"turnId":"t","item":{"type":"agentMessage","id":"a","text":"intro"}}`))
	s.handleNotification("item/started", json.RawMessage(`{"turnId":"t","item":{"type":"agentMessage","id":"q","delivery":"async","questions":null}}`))
	s.handleNotification("item/agentMessage/delta", json.RawMessage(`{"turnId":"t","itemId":"q","delta":"What? - A - B"}`))
	q := json.RawMessage(`{"turnId":"t","item":{"type":"agentMessage","id":"q","delivery":"async","questions":[{"title":"What?","options":["A","B"]}],"text":"What? - A - B"}}`)
	s.handleNotification("item/completed", q)
	s.handleNotification("item/completed", q)
	s.handleNotification("item/agentMessage/delta", json.RawMessage(`{"turnId":"t","itemId":"b","delta":"an"}`))
	s.handleNotification("item/agentMessage/delta", json.RawMessage(`{"turnId":"t","itemId":"b","delta":"swer"}`))
	s.handleNotification("turn/completed", json.RawMessage(`{"turn":{"id":"t","status":"completed"}}`))
	if asked != 1 || text.String() != "intro\n\nanswer" || final != text.String() {
		t.Fatalf("questions=%d live=%q final=%q", asked, text.String(), final)
	}
}
