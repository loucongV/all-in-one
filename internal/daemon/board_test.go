package daemon

import (
	"bytes"
	"context"
	"encoding/json"
	"net/http/httptest"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/loucongV/all-in-one/internal/protocol"
	wb "github.com/loucongV/all-in-one/internal/workboard"
)

func boardGit(t *testing.T, root string, args ...string) string {
	t.Helper()
	out, err := exec.Command("git", append([]string{"-C", root}, args...)...).CombinedOutput()
	if err != nil {
		t.Fatalf("git %v: %s: %v", args, out, err)
	}
	return strings.TrimSpace(string(out))
}
func setupBoard(t *testing.T) (*roomFixture, string, string) {
	t.Helper()
	f := newRoomFixture(t)
	s := f.server
	s.registerBoardRoutes(f.mux)
	run, _ := s.store.GetRun("run-dev")
	dir := run.WorktreePath
	remote := t.TempDir()
	boardGit(t, remote, "init", "--bare", "-b", "main")
	boardGit(t, dir, "init", "-b", "main")
	boardGit(t, dir, "config", "user.email", "tester@example.invalid")
	boardGit(t, dir, "config", "user.name", "Test")
	boardGit(t, dir, "commit", "--allow-empty", "-m", "base")
	boardGit(t, dir, "remote", "add", "origin", remote)
	boardGit(t, dir, "push", "origin", "main")
	run.Branch = "aio/work"
	boardGit(t, dir, "checkout", "-b", run.Branch)
	task, _ := s.store.GetTask(f.taskID)
	task.Branch = run.Branch
	task.WorkMode = "shared"
	task.WorktreePath = dir
	if err := s.store.UpdateTask(task); err != nil {
		t.Fatal(err)
	}
	if err := s.store.UpdateRun(run); err != nil {
		t.Fatal(err)
	}
	if err := s.board.Update(func(st *wb.State) error {
		st.Profiles["project/proj-1"] = wb.Profile{Check: "test -s app.txt"}
		return nil
	}); err != nil {
		t.Fatal(err)
	}
	return f, dir, remote
}
func waitBoard(t *testing.T, s *Server, ready func(wb.State) bool) wb.State {
	t.Helper()
	until := time.Now().Add(8 * time.Second)
	for {
		st, err := s.board.Read()
		if err != nil {
			t.Fatal(err)
		}
		if ready(st) {
			return st
		}
		if time.Now().After(until) {
			t.Fatalf("board timeout: %+v", st)
		}
		time.Sleep(10 * time.Millisecond)
	}
}
func waitItem(t *testing.T, s *Server, status string) wb.Item {
	t.Helper()
	return waitBoard(t, s, func(st wb.State) bool { return len(st.Items) > 0 && st.Items[0].Status == status }).Items[0]
}
func (f *roomFixture) route(m protocol.RoomMessage, action string) {
	f.t.Helper()
	f.codex.receive(f.t, "[AIO 自动 "+m.ID+"]")
	f.codex.finish("AIO_ROUTE_"+m.ID+" "+action, "success")
}

func develop(t *testing.T, f *roomFixture, dir, instruction, action, content string) {
	t.Helper()
	m := f.post("messages", map[string]any{"content": instruction, "workflow": "auto_route", "target_run_ids": []string{"run-dev"}})
	f.route(m, action)
	f.codex.receive(t, "AIO 工作项 "+m.ID)
	if err := os.WriteFile(filepath.Join(dir, "app.txt"), []byte(content), 0600); err != nil {
		t.Fatal(err)
	}
	f.codex.finish("tests passed\nAIO_OK_"+m.ID, "success")
}
func action(t *testing.T, f *roomFixture, a boardAction, code int) {
	t.Helper()
	st, err := f.server.board.Read()
	if err != nil {
		t.Fatal(err)
	}
	a.Revision = st.Revision
	data, _ := json.Marshal(a)
	rec := httptest.NewRecorder()
	f.mux.ServeHTTP(rec, httptest.NewRequest("POST", "/api/workboard", bytes.NewReader(data)))
	if rec.Code != code {
		t.Fatalf("wanted %d, got %d %s", code, rec.Code, rec.Body.String())
	}
}

func TestBoardDevelopmentPermissions(t *testing.T) {
	for _, tc := range []struct {
		workflow    string
		saved, want protocol.PermMode
	}{
		{"develop", protocol.PermYolo, protocol.PermYolo},
		{"standard", protocol.PermYolo, protocol.PermYolo},
		{"bugfix", protocol.PermAuto, protocol.PermAuto},
		{"refactor", protocol.PermDefault, protocol.PermDefault},
		{"develop", "", protocol.PermDefault},
	} {
		t.Run(tc.workflow+"-"+string(tc.saved), func(t *testing.T) {
			f := newRoomFixture(t)
			f.setPermission("run-dev", tc.saved)
			f.setPermission("run-qa", protocol.PermAuto)
			f.post("messages", map[string]any{"content": "看一下方案", "workflow": "review", "target_run_ids": []string{"run-dev"}})
			if got := f.codex.receive(t, "[AIO review]").PermMode; got != tc.want {
				t.Fatalf("review permission = %q", got)
			}
			if f.codex.cfg.PermMode != tc.want {
				t.Fatalf("initial session permission = %q, want %q", f.codex.cfg.PermMode, tc.want)
			}
			f.codex.finish("reviewed", "success")
			f.waitFor(1, 0, 0)

			msg := f.post("messages", map[string]any{
				"content": "实现上面的方案", "workflow": tc.workflow,
				"target_run_ids": []string{"run-qa", "run-dev"},
			})
			if got := f.codex.receive(t, "[AIO 工作项 "+msg.ID+"]").PermMode; got != tc.want {
				t.Errorf("writer permission = %q, want %q", got, tc.want)
			}
			if got := f.agy.receive(t, "[AIO 只读协作]").PermMode; got != protocol.PermAuto {
				t.Errorf("collaborator permission = %q", got)
			}
			writer, _ := f.server.store.GetRun("run-dev")
			other, _ := f.server.store.GetRun("run-qa")
			if writer.PermMode != tc.saved || other.PermMode != protocol.PermAuto {
				t.Fatal("workflow changed saved member settings")
			}
		})
	}
}

func TestDevelopmentCannotPromotePlanOrQA(t *testing.T) {
	f := newRoomFixture(t)
	f.setPermission("run-dev", protocol.PermPlan)
	f.setPermission("run-qa", protocol.PermYolo)
	for _, id := range []string{"run-dev", "run-qa"} {
		body, _ := json.Marshal(map[string]any{"content": "完善开发吧，现在不好用", "workflow": "develop", "target_run_ids": []string{id}})
		rec := httptest.NewRecorder()
		f.mux.ServeHTTP(rec, httptest.NewRequest("POST", "/api/tasks/"+f.taskID+"/room/messages", bytes.NewReader(body)))
		if rec.Code != 409 || !strings.Contains(rec.Body.String(), "请选择可开发的主责成员") {
			t.Errorf("%s: expected writer rejection, got %d %s", id, rec.Code, rec.Body.String())
		}
	}
	st, err := f.server.board.Read()
	if err != nil || len(st.Items) != 0 || len(f.codex.requests)+len(f.agy.requests) != 0 {
		t.Fatalf("unexpected work after rejecting writer: %+v, %v", st.Items, err)
	}
}

func TestBoardReadOnlyInstructionsKeepMemberPermissions(t *testing.T) {
	f := newRoomFixture(t)
	task, _ := f.server.store.GetTask(f.taskID)
	task.WorkMode = "local"
	if err := f.server.store.UpdateTask(task); err != nil {
		t.Fatal(err)
	}
	f.setPermission("run-dev", protocol.PermYolo)
	f.setPermission("run-qa", protocol.PermPlan)
	for i, step := range []struct{ workflow, prompt string }{
		{"readonly", "[AIO 只读模式]"},
		{"chat", "[AIO chat]"},
		{"discussion", "[AIO discussion]"},
		{"plan", "[AIO plan]"},
		{"review", "[AIO review]"},
		{"collect", "[AIO 需求讨论 "},
	} {
		f.post("messages", map[string]any{
			"workflow": step.workflow, "content": "同步当前进度",
			"target_run_ids": []string{"run-dev", "run-qa"},
		})
		if got := f.codex.receive(t, step.prompt).PermMode; got != protocol.PermYolo {
			t.Errorf("%s: codex permission = %q", step.prompt, got)
		}
		peerPrompt := step.prompt
		if got := f.agy.receive(t, peerPrompt).PermMode; got != protocol.PermPlan {
			t.Errorf("%s: agy permission = %q", step.prompt, got)
		}
		f.codex.finish("第一份意见", "success")
		f.agy.finish("第二份意见", "success")
		f.waitFor((i+1)*2, 0, 0)
	}
	st, err := f.server.board.Read()
	if err != nil || len(st.Items) != 0 || len(st.Entries) != 1 {
		t.Fatalf("read-only turns started work or lost the entry: %+v, %v", st, err)
	}
}

func TestBoardShortCommandsResumeSameItem(t *testing.T) {
	f := newRoomFixture(t)
	f.setPermission("run-dev", protocol.PermYolo)
	f.post("messages", map[string]any{"content": "我们讨论一下侧边栏", "workflow": "auto_route"})
	if got := f.codex.receive(t, "[AIO 自动 ").PermMode; got != protocol.PermYolo {
		t.Fatalf("discussion permission = %q", got)
	}
	f.codex.finish("建议精简入口", "success")
	f.waitFor(1, 0, 0)

	var id string
	for _, step := range []struct{ text, workflow string }{
		{"开发吧", "auto_route"}, {"好的，优化一下", "auto_route"}, {"继续完成", "auto_route"}, {"优化一下", "develop"},
		{"完善开发吧，现在不好用", "auto_route"}, {"所有的下拉样式不统一，和我们系统不适配。这个需要优化一下", "auto_route"},
		{"继续完成目录不能预览的问题吧", "auto_route"}, {"可以的继续重构，不然每次都是累加这样永远加不完的", "auto_route"},
	} {
		msg := f.post("messages", map[string]any{"content": step.text, "workflow": step.workflow})
		if step.workflow == "auto_route" {
			kind := "resume"
			if id == "" {
				kind = "develop"
			}
			f.route(msg, kind)
		}
		if got := f.codex.receive(t, "[AIO 工作项 "+msg.ID+"]").PermMode; got != protocol.PermYolo {
			t.Fatalf("%s permission = %q", step.text, got)
		}
		f.codex.finish("AIO_OK_"+msg.ID, "success")
		item := waitItem(t, f.server, "local")
		if item.Policy != "local" || item.Message != msg.ID || id != "" && item.ID != id {
			t.Fatalf("unexpected work item after %q: %+v", step.text, item)
		}
		id = item.ID
	}
	f.server.roomMu.Lock()
	history := f.server.loadRoomMessagesLocked(f.taskID)
	f.server.roomMu.Unlock()
	for _, m := range history {
		if m.Kind == protocol.RoomMsgSystem && m.SenderLabel == "工作台" {
			t.Fatalf("ordinary local work inserted a notice: %q", m.Content)
		}
	}
	f.post("messages", map[string]any{"content": "目前进度", "workflow": "auto_route"})
	if got := f.codex.receive(t, "当前工作项").PermMode; got != protocol.PermYolo {
		t.Fatalf("pending item permission = %q", got)
	}
	f.codex.finish("已完成", "success")
	f.post("messages", map[string]any{"content": "优化了吗？", "workflow": "auto_route"})
	if got := f.codex.receive(t, "[AIO 自动 ").PermMode; got != protocol.PermYolo {
		t.Fatalf("status query permission = %q", got)
	}
}

func TestDirectDirectoryWarnsWhenRequestedDeliveryIsUnavailable(t *testing.T) {
	for _, workflow := range []string{"auto_route", "develop"} {
		t.Run("workflow="+workflow, func(t *testing.T) {
			f := newRoomFixture(t)
			m := f.post("messages", map[string]any{
				"content": "实现这项修改", "workflow": workflow, "policy": "auto",
			})
			if workflow == "auto_route" {
				f.route(m, "develop")
			}
			f.codex.receive(t, "[AIO 工作项 "+m.ID+"] develop · local")
			f.waitForNotice("直连目录")
			if item := waitItem(t, f.server, "building"); item.Policy != "local" {
				t.Fatalf("unexpected policy: %s", item.Policy)
			}
		})
	}
}

func TestBoardAcceptanceDriftThenNextAutomaticPush(t *testing.T) {
	f, dir, remote := setupBoard(t)
	base := boardGit(t, dir, "rev-parse", "HEAD")
	develop(t, f, dir, "帮我实现分批入库，我本地测试", "develop", "first")
	item := waitItem(t, f.server, "acceptance")
	if boardGit(t, dir, "rev-parse", "HEAD") != base || boardGit(t, dir, "diff", "--cached", "--name-only") != "" {
		t.Fatal("committed or staged before acceptance")
	}
	if err := os.WriteFile(filepath.Join(dir, "app.txt"), []byte("after"), 0600); err != nil {
		t.Fatal(err)
	}
	action(t, f, boardAction{Action: "approve", ID: item.ID, Text: item.Message}, 200)
	waitItem(t, f.server, "blocked")
	if boardGit(t, dir, "rev-parse", "HEAD") != base {
		t.Fatal("committed drifted changes")
	}
	develop(t, f, dir, "继续修改数量", "resume", "accepted")
	updated := waitItem(t, f.server, "acceptance")
	if updated.ID != item.ID {
		t.Fatal("lost pending item")
	}
	action(t, f, boardAction{Action: "approve", ID: item.ID, Text: item.Message}, 409)
	f.send("测试通过，提交吧")
	waitItem(t, f.server, "delivered")
	if boardGit(t, remote, "show", "aio/work:app.txt") != "accepted" {
		t.Fatal("missing approved change")
	}
	develop(t, f, dir, "修复空指针，直接推送", "bugfix", "fixed")
	latest := waitItem(t, f.server, "delivered")
	if latest.ID == item.ID || latest.Policy != "auto" || boardGit(t, remote, "show", "aio/work:app.txt") != "fixed" {
		t.Fatal("automatic bugfix failed")
	}
	if boardGit(t, remote, "rev-parse", "main") != base {
		t.Fatal("modified main")
	}
}
func TestBoardIndependentReviewFailureAndPushRetry(t *testing.T) {
	f, dir, remote := setupBoard(t)
	f.server.jobs.ask = func(context.Context, string, string, string) (string, error) { return "BUG\nmissing case", nil }
	m := f.post("messages", map[string]any{"content": "支持退货", "workflow": "standard", "target_run_ids": []string{"run-dev"}})
	f.codex.receive(t, "AIO 工作项")
	if err := os.WriteFile(filepath.Join(dir, "app.txt"), []byte("test"), 0600); err != nil {
		t.Fatal(err)
	}
	f.codex.finish("AIO_OK_"+m.ID, "success")
	blocked := waitItem(t, f.server, "blocked")
	if !strings.Contains(blocked.Result, "BUG") {
		t.Fatal(blocked.Result)
	}
	f.server.jobs.ask = func(context.Context, string, string, string) (string, error) { return "PASS", nil }
	hook := filepath.Join(remote, "hooks", "pre-receive")
	if err := os.WriteFile(hook, []byte("#!/bin/sh\nexit 1\n"), 0700); err != nil {
		t.Fatal(err)
	}
	action(t, f, boardAction{Action: "check", ID: blocked.ID}, 200)
	failed := waitItem(t, f.server, "blocked")
	if failed.Repos[0].Commit == "" || failed.Repos[0].Pushed {
		t.Fatal(failed)
	}
	if err := os.Remove(hook); err != nil {
		t.Fatal(err)
	}
	action(t, f, boardAction{Action: "check", ID: blocked.ID}, 200)
	pushed := waitItem(t, f.server, "delivered")
	if pushed.Repos[0].Commit != failed.Repos[0].Commit {
		t.Fatal("duplicate commit on retry")
	}
}
func TestBoardCaptureAndCrossProject(t *testing.T) {
	f := newRoomFixture(t)
	s := f.server
	s.registerBoardRoutes(f.mux)
	p, err := s.store.AddProject(protocol.Project{ID: "proj-other", Name: "Finance", RepoPath: t.TempDir()})
	if err != nil {
		t.Fatal(err)
	}
	s.jobs.ask = func(_ context.Context, dir, agent, prompt string) (string, error) {
		if !strings.Contains(prompt, "仅限只读") {
			t.Error("missing readonly instruction")
		}
		return agent + " in " + dir, nil
	}
	msg := f.post("messages", map[string]any{"content": "客户希望 Finance 支持冲销，这个版本先不做", "workflow": "auto_route"})
	f.route(msg, "feature")
	f.codex.receive(t, "AIO 需求讨论")
	f.codex.finish("建议先确认退款场景", "success")
	f.waitFor(1, 0, 0)
	st, err := s.board.Read()
	if err != nil || len(st.Entries) != 1 || len(st.Items) != 0 || len(st.Entries[0].Projects) != 2 || st.Entries[0].History[0].Message != msg.ID || len(st.Entries[0].History) < 2 {
		t.Fatal(st, err)
	}
	f.send("问一下 Finance 如何处理冲销")
	st = waitBoard(t, s, func(st wb.State) bool { return len(st.Inquiries) == 1 && st.Inquiries[0].Status == "answered" })
	if !strings.Contains(st.Inquiries[0].Replies[0].Text, p.RepoPath) {
		t.Fatal("wrong project")
	}
	action(t, f, boardAction{Action: "ask", Projects: []string{"proj-1", p.ID}, Mode: "discuss", Text: "接口职责"}, 200)
	waitBoard(t, s, func(st wb.State) bool { return len(st.Inquiries[0].Replies) == 4 })
	if err = s.store.DeleteTask(f.taskID); err != nil {
		t.Fatal(err)
	}
	stored, err := wb.New(s.store.HomeDir()).Read()
	if err != nil || len(stored.Entries) != 1 {
		t.Fatal(err)
	}
}

func TestBoardChangePolicyMidTurnAndCancel(t *testing.T) {
	f, dir, _ := setupBoard(t)
	m := f.post("messages", map[string]any{"content": "修复日期显示，直接推送", "workflow": "auto_route", "target_run_ids": []string{"run-dev"}})
	f.route(m, "bugfix")
	f.codex.receive(t, m.ID)
	f.send("等我验收")
	if err := os.WriteFile(filepath.Join(dir, "app.txt"), []byte("test"), 0600); err != nil {
		t.Fatal(err)
	}
	f.codex.finish("AIO_OK_"+m.ID, "success")
	i := waitItem(t, f.server, "acceptance")
	if i.Policy != "accept" {
		t.Fatal(i)
	}
	f.send("暂不提交")
	waitItem(t, f.server, "local")
	if boardGit(t, dir, "rev-list", "--count", "HEAD") != "1" {
		t.Fatal("unexpected commit")
	}
	action(t, f, boardAction{Action: "close", ID: i.ID}, 200)
	if _, err := wb.Begin(t.Context(), []string{dir}, "aio/work"); err == nil {
		t.Fatal("accepted preexisting change")
	}
	if _, err := wb.Inspect(t.Context(), dir, "main"); err == nil {
		t.Fatal("allowed main")
	}
	if _, err := wb.Inspect(t.Context(), dir, "aio/wrong"); err == nil {
		t.Fatal("ignored branch drift")
	}
}

func TestBoardCheckoutRetainedOnDelete(t *testing.T) {
	f, dir, _ := setupBoard(t)
	f.mux.HandleFunc("DELETE /api/tasks/{id}", f.server.handleDeleteTask)
	path := filepath.Join(dir, "untracked.txt")
	if err := os.WriteFile(path, []byte("personal work"), 0600); err != nil {
		t.Fatal(err)
	}
	r := httptest.NewRecorder()
	f.mux.ServeHTTP(r, httptest.NewRequest("DELETE", "/api/tasks/"+f.taskID, nil))
	if r.Code != 200 {
		t.Fatal(r.Body.String())
	}
	data, err := os.ReadFile(path)
	if err != nil || string(data) != "personal work" {
		t.Fatal("working file lost")
	}
}

func TestBoardLocalPreviewAndLog(t *testing.T) {
	f, dir, _ := setupBoard(t)
	s := f.server
	if err := s.board.Update(func(st *wb.State) error {
		st.Profiles["project/proj-1"] = wb.Profile{Start: "echo {port}; exec sleep 30"}
		st.Items = []wb.Item{{ID: "work-preview", Task: f.taskID, Project: "proj-1", Root: dir, Status: "local"}}
		return nil
	}); err != nil {
		t.Fatal(err)
	}
	action(t, f, boardAction{Action: "start", ID: "work-preview"}, 200)
	action(t, f, boardAction{Action: "start", ID: "work-preview"}, 409)
	s.jobs.mu.Lock()
	port := strings.TrimPrefix(s.jobs.services["work-preview"].URL, "http://127.0.0.1:")
	s.jobs.mu.Unlock()
	for range 100 {
		rec := httptest.NewRecorder()
		f.mux.ServeHTTP(rec, httptest.NewRequest("GET", "/api/workboard/items/work-preview?view=log", nil))
		if rec.Code == 200 && port != "" && strings.Contains(rec.Body.String(), port) {
			action(t, f, boardAction{Action: "stop", ID: "work-preview"}, 200)
			return
		}
		time.Sleep(10 * time.Millisecond)
	}
	t.Fatal("no preview logs")
}

func TestBoardCrossProjectRequiresAllDeliveries(t *testing.T) {
	st := wb.State{Entries: []wb.Entry{{ID: "e", Projects: []string{"erp", "finance"}}}, Items: []wb.Item{{Project: "erp", Entry: "e", Status: "delivered"}, {Project: "finance", Entry: "e", Status: "acceptance"}}}
	updateProgress(&st, &st.Items[0])
	if st.Entries[0].Status != "acceptance" {
		t.Fatal(st)
	}
	st.Items[1].Status = "delivered"
	updateProgress(&st, &st.Items[1])
	if st.Entries[0].Status != "delivered" {
		t.Fatal(st)
	}
}
