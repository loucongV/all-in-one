package daemon

import (
	"encoding/json"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/loucongV/all-in-one/internal/protocol"
	"github.com/loucongV/all-in-one/internal/store"
)

func TestTaskGroupLifecycle(t *testing.T) {
	s, mux, before, _ := newTestRoomServer(t)
	mux.HandleFunc("PATCH /api/tasks/{id}", s.handleRenameTask)
	mux.HandleFunc("POST /api/task-groups", s.handleTaskGroup)
	mux.HandleFunc("PATCH /api/task-groups/{id}", s.handleTaskGroup)
	mux.HandleFunc("DELETE /api/task-groups/{id}", s.handleTaskGroup)
	call := func(method, path, body string, want int) string {
		t.Helper()
		rec := httptest.NewRecorder()
		mux.ServeHTTP(rec, httptest.NewRequest(method, "/api/"+path, strings.NewReader(body)))
		if rec.Code != want {
			t.Fatalf("%s %s: %d %s", method, path, rec.Code, rec.Body)
		}
		return rec.Body.String()
	}

	call("POST", "task-groups", `{"name":"   "}`, 400)
	call("POST", "task-groups", `{"name":"test","task_id":"unknown"}`, 404)
	raw := call("POST", "task-groups", `{"name":" Test ","task_id":"task-1"}`, 201)
	var g protocol.TaskGroup
	if err := json.Unmarshal([]byte(raw), &g); err != nil || g.Name != "Test" || g.ID == "" {
		t.Fatalf("bad group: %v, %v", g, err)
	}
	call("POST", "task-groups", `{"name":"test"}`, 409)
	call("PATCH", "tasks/task-1", `{"pinned":true}`, 200)
	task, _ := s.store.GetTask(before.ID)
	if task.GroupID != g.ID || task.PinnedAt == 0 {
		t.Fatalf("missing group or pin: %+v", task)
	}
	call("PATCH", "tasks/task-1", `{"pinned":false,"group_id":"missing"}`, 404)
	call("PATCH", "tasks/task-1", `{"lead_run_id":"missing","group_id":""}`, 400)
	before.Stage = protocol.StageReview
	if err := s.store.UpdateTask(before); err != nil {
		t.Fatal(err)
	}
	call("PATCH", "task-groups/"+g.ID, `{"name":"迭代"}`, 200)
	call("PATCH", "tasks/task-1", `{"title":"test","lead_run_id":"run-dev","pinned":true}`, 200)
	other := protocol.Task{ID: "chat", FreeChat: true, GroupID: g.ID}
	if err := s.store.AddTask(other, nil); err != nil {
		t.Fatal(err)
	}
	reopened, err := store.Open(s.store.HomeDir())
	if err != nil {
		t.Fatal(err)
	}
	snap := reopened.Snapshot(nil)
	if len(snap.TaskGroups) != 1 || snap.TaskGroups[0].Name != "迭代" || len(snap.Tasks) != 2 {
		t.Fatalf("unexpected state: %+v", snap)
	}
	if v := snap.Tasks[0]; v.GroupID != g.ID || v.PinnedAt != task.PinnedAt || v.Title != "test" || v.LeadRunID != "run-dev" || v.Stage != before.Stage {
		t.Fatalf("racing edits lost: %+v", v)
	}
	call("PATCH", "tasks/chat", `{"group_id":""}`, 200)
	call("PATCH", "tasks/chat", `{"group_id":"`+g.ID+`"}`, 200)
	tmp := filepath.Join(s.store.HomeDir(), "state.json.tmp")
	if err := os.Mkdir(tmp, 0700); err != nil {
		t.Fatal(err)
	}
	call("DELETE", "task-groups/"+g.ID, "", 500)
	call("PATCH", "tasks/task-1", `{"pinned":false}`, 500)
	if v, _ := s.store.GetTask(before.ID); v.GroupID != g.ID || v.PinnedAt != task.PinnedAt {
		t.Fatal("lost membership after save failure")
	}
	if err := os.Remove(tmp); err != nil {
		t.Fatal(err)
	}
	call("DELETE", "task-groups/"+g.ID, "", 200)
	snap = s.store.Snapshot(nil)
	if len(snap.TaskGroups) != 0 || len(snap.Tasks) != 2 || snap.Tasks[0].GroupID != "" || snap.Tasks[1].GroupID != "" || snap.Tasks[0].PinnedAt == 0 || len(snap.Runs) != 2 {
		t.Fatalf("unexpected state after group deletion: %+v", snap)
	}
	call("PATCH", "tasks/task-1", `{"pinned":false}`, 200)
	if v, _ := s.store.GetTask(before.ID); v.PinnedAt != 0 {
		t.Fatal("still pinned")
	}
}
