package daemon

import (
	"slices"
	"strings"
	"testing"

	"github.com/loucongV/all-in-one/internal/protocol"
	wb "github.com/loucongV/all-in-one/internal/workboard"
)

func TestFreeChatLocalOperationStaysWithMember(t *testing.T) {
	for _, tc := range []struct {
		name, workflow string
		projects       int
		mode           protocol.PermMode
	}{
		{"no project", "auto_route", 0, protocol.PermYolo},
		{"only project", "auto_route", 1, protocol.PermDefault},
		{"multiple projects", "auto_route", 2, protocol.PermYolo},
		{"manual", "operate", 2, protocol.PermAuto},
	} {
		t.Run(tc.name, func(t *testing.T) {
			f := newRoomFixture(t)
			makeFreeRoom(t, f)
			switch tc.projects {
			case 0:
				if err := f.server.store.DeleteProject("proj-1"); err != nil {
					t.Fatal(err)
				}
			case 2:
				if _, err := f.server.store.AddProject(protocol.Project{ID: "two", Name: "second", RepoPath: t.TempDir()}); err != nil {
					t.Fatal(err)
				}
			}
			r, _ := f.server.store.GetRun("run-dev")
			r.PermMode, r.Model = tc.mode, "test-model"
			if err := f.server.store.UpdateRun(r); err != nil {
				t.Fatal(err)
			}
			m := f.post("messages", map[string]any{
				"content": "我是让你临时操作系统，配置我的电脑，跟项目没关系", "workflow": tc.workflow, "images": []string{"example.png"},
			})
			if tc.workflow == "auto_route" {
				first := f.codex.receive(t, "AIO_ROUTE_"+m.ID)
				for _, hint := range []string{"请指明要开发的项目", "请先添加要开发的项目", "开发请求将自动转入项目", "仅在工作项中执行修改"} {
					if strings.Contains(first.Prompt, hint) {
						t.Fatalf("project selected before intent was known: %s", first.Prompt)
					}
				}
				if !strings.Contains(first.Prompt, "operate") || first.PermMode != tc.mode {
					t.Fatal(first)
				}
				f.codex.finish("AIO_ROUTE_"+m.ID+" operate", "success")
			}
			turn := f.codex.receive(t, "[AIO 本机操作")
			if turn.PermMode != tc.mode || turn.Model != r.Model || f.codex.cfg.WorkDir != r.WorktreePath ||
				!slices.Equal(turn.Images, m.Images) || !strings.Contains(turn.Prompt, m.Content) ||
				strings.Contains(turn.Prompt, "AIO_ROUTE_") || strings.Contains(turn.Prompt, "AIO_OK_") {
				t.Fatal(turn)
			}
			f.codex.finish("环境已配置", "success")
			f.waitFor(1, 0, 0)
			f.assertNoWork()
			f.server.roomMu.Lock()
			history := f.server.loadRoomMessagesLocked(f.taskID)
			f.server.roomMu.Unlock()
			if len(history) != 2 || history[1].Content != "环境已配置" || len(f.server.store.Snapshot(nil).Tasks) != 1 {
				t.Fatal("unexpected routing message or project conversation", history)
			}
		})
	}
}

func TestOperationDoesNotResumePendingDevelopment(t *testing.T) {
	f := newRoomFixture(t)
	first := f.post("messages", map[string]any{"content": "改项目代码", "workflow": "auto_route"})
	f.route(first, "develop")
	f.codex.receive(t, "[AIO 工作项 ")
	f.codex.finish("完成\nAIO_OK_"+first.ID, "success")
	pending := waitItem(t, f.server, "local")
	r, _ := f.server.store.GetRun("run-qa")
	r.Role, r.PermMode = "frontend", protocol.PermAuto
	if err := f.server.store.UpdateRun(r); err != nil {
		t.Fatal(err)
	}
	m := f.post("messages", map[string]any{"content": "@agy 帮我在电脑上安装工具，和刚才的改动无关", "workflow": "auto_route"})
	f.agy.receive(t, "AIO_ROUTE_"+m.ID)
	f.agy.finish("AIO_ROUTE_"+m.ID+" operate", "success")
	if turn := f.agy.receive(t, "[AIO 本机操作"); turn.PermMode != r.PermMode {
		t.Fatal(turn)
	}
	f.agy.finish("安装完成", "success")
	f.waitFor(2, 0, 0)
	st, err := f.server.board.Read()
	if err != nil || len(st.Items) != 1 || st.Items[0].Message != pending.Message || !st.Items[0].Updated.Equal(pending.Updated) || len(f.codex.requests) != 0 {
		t.Fatalf("operation disturbed project work: %+v, %v", st, err)
	}
}

func TestOperationRechecksTargetAndPermissions(t *testing.T) {
	for _, name := range []string{"qa", "plan", "workspace changed", "interrupted", "wrong id"} {
		t.Run(name, func(t *testing.T) {
			f := newRoomFixture(t)
			makeFreeRoom(t, f)
			m := f.post("messages", map[string]any{"content": "配置我的电脑", "workflow": "auto_route"})
			f.codex.receive(t, "AIO_ROUTE_"+m.ID)
			r, _ := f.server.store.GetRun("run-dev")
			reply, status, notice := "AIO_ROUTE_"+m.ID+" operate", "success", "本机操作"
			switch name {
			case "qa":
				r.Role = "qa"
			case "plan":
				r.PermMode = protocol.PermPlan
			case "workspace changed":
				r.WorktreePath = t.TempDir()
				notice = "工作区已变更"
			case "interrupted":
				status = "interrupted"
				notice = "无法确认"
			case "wrong id":
				reply = "AIO_ROUTE_msg-0 operate"
				notice = "无法确认"
			}
			if err := f.server.store.UpdateRun(r); err != nil {
				t.Fatal(err)
			}
			f.codex.finish(reply, status)
			f.waitForNotice(notice)
			f.assertNoWork()
		})
	}
}

func TestOperationOnlyPrimaryExecutes(t *testing.T) {
	for _, workflow := range []string{"auto_route", "operate"} {
		t.Run("workflow="+workflow, func(t *testing.T) {
			f := newRoomFixture(t)
			makeFreeRoom(t, f)
			f.setPermission("run-dev", protocol.PermYolo)
			m := f.post("messages", map[string]any{"content": "@所有人 安装命令行工具", "workflow": workflow})
			peer := f.agy.receive(t, "[AIO 只读协作]")
			if strings.Contains(peer.Prompt, "[AIO 本机操作") || strings.Contains(peer.Prompt, "AIO_ROUTE_") {
				t.Fatal(peer)
			}
			f.agy.finish("主责执行", "success")
			if workflow == "auto_route" {
				f.route(m, "operate")
			}
			if got := f.codex.receive(t, "[AIO 本机操作"); got.PermMode != protocol.PermYolo {
				t.Fatal(got)
			}
			f.codex.finish("验证完成", "success")
			f.waitFor(2, 0, 0)
			f.assertNoWork()
		})
	}
}

func TestQueuedOperationRespectsLatestPermission(t *testing.T) {
	f := newRoomFixture(t)
	makeFreeRoom(t, f)
	f.setPermission("run-dev", protocol.PermYolo)
	f.post("messages", map[string]any{"content": "先解释原理", "workflow": "auto_route"})
	f.codex.receive(t, "[AIO 自动 ")
	f.post("messages", map[string]any{"content": "配置终端", "workflow": "operate"})
	f.waitFor(0, 1, 0)
	f.setPermission("run-dev", protocol.PermPlan)
	f.codex.finish("解释完毕", "success")
	f.waitForNotice("当前成员只读")
	f.waitFor(1, 1, 0)
	f.assertNoWork()
}

func TestFreeChatDevelopmentRechecksDestination(t *testing.T) {
	for _, change := range []string{"project", "policy"} {
		t.Run(change, func(t *testing.T) {
			f := newRoomFixture(t)
			makeFreeRoom(t, f)
			m := f.post("messages", map[string]any{"content": "修改 demo 的登录页面", "workflow": "auto_route"})
			f.codex.receive(t, "AIO_ROUTE_"+m.ID)
			notice := "目标项目已变更"
			if change == "policy" {
				if err := f.server.board.Update(func(st *wb.State) error {
					st.Profiles["project/proj-1"] = wb.Profile{Policy: "local"}
					return nil
				}); err != nil {
					t.Fatal(err)
				}
				notice = "交付策略已更新"
			} else {
				p, _ := f.server.store.GetProject("proj-1")
				p.RepoPath = t.TempDir()
				if err := f.server.store.UpdateProject(p); err != nil {
					t.Fatal(err)
				}
			}
			f.codex.finish("AIO_ROUTE_"+m.ID+" develop", "success")
			f.waitForNotice(notice)
			f.assertNoWork()
			if len(f.server.store.Snapshot(nil).Tasks) != 1 {
				t.Fatal("unexpected project transfer")
			}
		})
	}
}

func TestOperationAfterQueueRecoveryRequiresExplicitSend(t *testing.T) {
	f := newRoomFixture(t)
	makeFreeRoom(t, f)
	f.post("messages", map[string]any{"content": "解释安装过程", "workflow": "auto_route"})
	f.codex.receive(t, "[AIO 自动 ")
	pending := f.post("messages", map[string]any{"content": "安装这个工具", "workflow": "operate"})
	f.server.roomFlows.Delete(f.taskID)
	queue, _ := f.server.roomFlow(f.taskID).snapshot()
	if len(queue) != 1 || queue[0]["held"] != true {
		t.Fatal(queue)
	}
	f.codex.finish("解释完毕", "success")
	f.waitFor(1, 1, 0)
	f.assertNoWork()
	f.setPermission("run-dev", protocol.PermAuto)
	f.post("action", map[string]any{"action": "send_now", "message_id": pending.ID, "run_id": "run-dev"})
	if turn := f.codex.receive(t, "[AIO 本机操作"); turn.PermMode != protocol.PermAuto || !strings.Contains(turn.Prompt, pending.Content) {
		t.Fatal(turn)
	}
	f.codex.finish("完成", "success")
	f.waitFor(2, 0, 0)
	f.assertNoWork()
}

func TestOperationDoesNotOverrideReadOnly(t *testing.T) {
	f := newRoomFixture(t)
	makeFreeRoom(t, f)
	f.setPermission("run-dev", protocol.PermYolo)
	for i, tc := range []struct{ workflow, message, prefix string }{
		{"chat", "帮我安装编译器", "[AIO chat]"},
		{"operate", "只读分析，怎么安装编译器", "[AIO discussion]"},
	} {
		m := f.post("messages", map[string]any{"content": tc.message, "workflow": tc.workflow})
		turn := f.codex.receive(t, tc.prefix)
		if turn.PermMode != protocol.PermYolo || strings.Contains(turn.Prompt, "[AIO 本机操作") {
			t.Fatal(turn)
		}
		f.codex.finish("AIO_ROUTE_"+m.ID+" operate", "success")
		f.waitFor(i+1, 0, 0)
		f.assertNoWork()
	}
}
