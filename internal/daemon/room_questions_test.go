package daemon

import (
	"net/http/httptest"
	"strings"
	"testing"

	"github.com/loucongV/all-in-one/internal/agentproto"
	"github.com/loucongV/all-in-one/internal/protocol"
)

func TestRoomQuestionReplyIsTargetedOnce(t *testing.T) {
	f := newRoomFixture(t)
	f.send("@codex @agy 一起处理")
	f.codex.receive(t, "处理")
	f.agy.receive(t, "处理")
	f.codex.emit(agentproto.Event{Type: agentproto.EventQuestion, Questions: []protocol.InputQuestion{{ID: "q0", Question: "如何处理？"}}})
	history := f.server.loadRoomMessagesLocked(f.taskID)
	q := history[len(history)-1]
	if len(q.Questions) != 1 || q.SenderRunID != f.codex.cfg.RunID {
		t.Fatal("lost question")
	}
	submit := func(body string) int {
		rec := httptest.NewRecorder()
		f.mux.ServeHTTP(rec, httptest.NewRequest("POST", "/api/tasks/"+f.taskID+"/room/questions/"+q.ID+"/answer", strings.NewReader(body)))
		return rec.Code
	}
	if submit(`{"answers":{"bad":"answer"}}`) != 400 {
		t.Fatal("invalid question id accepted")
	}
	body := `{"answers":{"q0":"请只改本地 @agy"}}`
	if submit(body) != 200 || submit(body) != 409 {
		t.Fatal("expected one successful submission")
	}
	f.codex.receive(t, "请只改本地 @agy")
	if len(f.agy.requests)+len(f.codex.requests) != 0 {
		t.Fatal("answer sent more than once")
	}
	history = f.server.loadRoomMessagesLocked(f.taskID)
	reply := history[len(history)-1]
	if reply.ReplyTo != q.ID || len(reply.ContinueRunIDs) != 1 || len(reply.TargetRunIDs) != 1 || reply.TargetRunIDs[0] != q.SenderRunID {
		t.Fatalf("unexpected room state: %+v", reply)
	}
}
