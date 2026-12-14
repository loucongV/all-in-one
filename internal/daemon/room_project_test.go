package daemon

import (
	"path/filepath"
	"slices"
	"strings"
	"testing"

	"github.com/loucongV/all-in-one/internal/protocol"
)

func makeFreeRoom(t *testing.T, f *roomFixture) {
	t.Helper()
	task, _ := f.server.store.GetTask(f.taskID)
	task.FreeChat, task.ProjectID, task.WorktreePath = true, "", t.TempDir()
	if err := f.server.store.UpdateTask(task); err != nil {
		t.Fatal(err)
	}
	for _, run := range f.server.store.RunsByTask(f.taskID) {
		run.ProjectID, run.WorktreePath = "", task.WorktreePath
		if err := f.server.store.UpdateRun(run); err != nil {
			t.Fatal(err)
		}
	}
}

func TestFreeChatStartsProjectWorkWithPriorPlanAndMemberPermissions(t *testing.T) {
	for _, workflow := range []string{"auto_route", "develop"} {
		t.Run("workflow="+workflow, func(t *testing.T) {
			f, repo, _ := setupBoard(t)
			makeFreeRoom(t, f)
			f.setPermission("run-dev", protocol.PermYolo)
			f.send("看看 demo 的输入框和滚动")
			f.codex.receive(t, "看看 demo 的输入框和滚动")
			f.codex.finish("输入框下拉合并到底部，发送后跟随回答。", "success")
			f.waitFor(1, 0, 0)
			m := f.post("messages", map[string]any{"content": "好的，两个需求优化一下", "workflow": workflow, "policy": "local", "images": []string{"example.png"}})
			if workflow == "auto_route" {
				f.route(m, "develop")
			}
			work := f.codex.receive(t, "[AIO 工作项 ")
			if work.PermMode != protocol.PermYolo || !slices.Equal(work.Images, []string{"example.png"}) ||
				!strings.Contains(work.Prompt, "输入框下拉合并到底部") || !strings.Contains(work.Prompt, m.Content) {
				t.Fatal(work)
			}
			item := waitItem(t, f.server, "building")
			if item.Task == f.taskID || item.Project != "proj-1" || item.Policy != "local" || len(item.Repos) != 1 ||
				item.Root == repo || item.Root != f.codex.cfg.WorkDir || filepath.Base(item.Root) == "scratch" {
				t.Fatal(item)
			}
			f.server.roomMu.Lock()
			history := f.server.loadRoomMessagesLocked(f.taskID)
			f.server.roomMu.Unlock()
			if !slices.ContainsFunc(history, func(msg protocol.RoomMessage) bool { return msg.ReplyTo == m.ID && msg.WorkTaskID == item.Task }) {
				t.Fatal("source missing correlated project conversation")
			}
			f.codex.finish("已完成", "success")
			waitItem(t, f.server, "blocked")
		})
	}
}

func TestFreeChatAmbiguousProjectDoesNotStartWork(t *testing.T) {
	f := newRoomFixture(t)
	makeFreeRoom(t, f)
	_, err := f.server.store.AddProject(protocol.Project{ID: "two", Name: "second", RepoPath: t.TempDir()})
	if err != nil {
		t.Fatal(err)
	}
	m := f.post("messages", map[string]any{"content": "直接修改代码", "workflow": "auto_route"})
	f.route(m, "develop")
	f.waitForNotice("请指明要开发的项目")
	if len(f.server.store.Snapshot(nil).Tasks) != 1 {
		t.Fatal("created a project workspace without a target")
	}
	f.assertNoWork()
}

func TestEnablingYOLODuringCodexTurnKeepsTheTurn(t *testing.T) {
	f := newRoomFixture(t)
	f.mux.HandleFunc("POST /api/runs/{id}/restart", f.server.handleRestartRun)
	m := f.post("messages", map[string]any{"content": "开始处理", "workflow": "auto_route"})
	f.codex.receive(t, m.ID)
	f.post("/api/runs/run-dev/restart", map[string]any{"mode": "auto", "perm_mode": "yolo"})
	r, _ := f.server.store.GetRun("run-dev")
	if r.PermMode != protocol.PermYolo || r.Status != protocol.StatusRunning {
		t.Fatal(r)
	}
	f.codex.finish("AIO_ROUTE_"+m.ID+" develop", "success")
	if turn := f.codex.receive(t, "[AIO 工作项 "); turn.PermMode != protocol.PermYolo {
		t.Fatal(turn)
	}
	f.codex.finish("已验证\nAIO_OK_"+m.ID, "success")
	waitItem(t, f.server, "local")
}
