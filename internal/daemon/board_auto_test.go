package daemon

import (
	"slices"
	"strings"
	"testing"
	"time"

	"github.com/loucongV/all-in-one/internal/agentproto"
	"github.com/loucongV/all-in-one/internal/protocol"
	wb "github.com/loucongV/all-in-one/internal/workboard"
)

func (f *roomFixture) waitForNotice(fragment string) {
	f.t.Helper()
	until := time.Now().Add(3 * time.Second)
	for {
		f.server.roomMu.Lock()
		messages := f.server.loadRoomMessagesLocked(f.taskID)
		f.server.roomMu.Unlock()
		for _, m := range messages {
			if m.Kind == protocol.RoomMsgSystem && strings.Contains(m.Content, fragment) {
				return
			}
		}
		if time.Now().After(until) {
			f.t.Fatalf("missing notice %q: %+v", fragment, messages)
		}
		time.Sleep(5 * time.Millisecond)
	}
}

func (f *roomFixture) assertNoWork() {
	f.t.Helper()
	state, err := f.server.board.Read()
	if err != nil || len(state.Items)+len(state.Entries)+len(f.codex.requests)+len(f.agy.requests) != 0 {
		f.t.Fatalf("unexpected action: %+v, %v", state, err)
	}
}

func TestAutoUsesConversationForSameWordsAndPersistsOnlyUserFacingReplies(t *testing.T) {
	f := newRoomFixture(t)
	f.setPermission("run-dev", protocol.PermYolo)
	run, _ := f.server.store.GetRun("run-dev")
	run.Model = "test-model"
	if err := f.server.store.UpdateRun(run); err != nil {
		t.Fatal(err)
	}
	// An explicit choice of delivery does not turn a question into a work order.
	first := f.post("messages", map[string]any{"content": "就这么来", "workflow": "auto_route", "policy": "local"})
	f.codex.receive(t, "[AIO 自动 "+first.ID+"]")
	f.codex.finish("先把列表和详情合并，确认后我来实现。", "success")
	f.waitFor(1, 0, 0)
	f.assertNoWork()

	m := f.post("messages", map[string]any{"content": "就这么来", "workflow": "auto_route", "images": []string{"mock.png"}})
	turn := f.codex.receive(t, "先把列表和详情合并")
	if !strings.Contains(turn.Prompt, "AIO_ROUTE_"+m.ID) || turn.PermMode != protocol.PermYolo {
		t.Fatal(turn)
	}
	f.codex.finish("AIO_ROUTE_"+m.ID+" refactor local", "success")
	work := f.codex.receive(t, "[AIO 工作项 "+m.ID+"] refactor · local")
	if !strings.Contains(work.Prompt, "就这么来") || strings.Contains(work.Prompt, "AIO_ROUTE_") || work.PermMode != protocol.PermYolo || work.Model != run.Model || !slices.Equal(work.Images, []string{"mock.png"}) {
		t.Fatal(work)
	}
	f.codex.finish("已验证\nAIO_OK_"+m.ID, "success")
	f.waitFor(2, 0, 0)
	item := waitItem(t, f.server, "local")
	if item.Message != m.ID || item.Run != run.ID || item.Title != "就这么来" {
		t.Fatal(item)
	}
	f.server.roomMu.Lock()
	msgs := f.server.loadRoomMessagesLocked(f.taskID)
	f.server.roomMu.Unlock()
	users := 0
	for _, msg := range msgs {
		if msg.Kind == protocol.RoomMsgUser {
			users++
		}
		if strings.Contains(msg.Content, "AIO_ROUTE_") {
			t.Fatal("routing marker leaked into room history")
		}
	}
	if users != 2 {
		t.Fatal("synthetic user message persisted")
	}
}

func TestAutoRejectsInvalidOrInterruptedActions(t *testing.T) {
	for _, step := range []struct{ name, reply, status string }{
		{"wrong ID", "AIO_ROUTE_msg-0 develop", "success"},
		{"permission override", "AIO_ROUTE_%s develop yolo", "success"},
		{"approve", "AIO_ROUTE_%s approve", "success"},
		{"failed", "AIO_ROUTE_%s develop", "error"},
		{"interrupted", "AIO_ROUTE_%s develop", "interrupted"},
		{"double action", "AIO_ROUTE_%s develop\nAIO_ROUTE_%s feature", "success"},
	} {
		t.Run(step.name, func(t *testing.T) {
			f := newRoomFixture(t)
			m := f.post("messages", map[string]any{"content": "照这个做", "workflow": "auto_route"})
			f.codex.receive(t, m.ID)
			f.codex.finish(strings.ReplaceAll(step.reply, "%s", m.ID), step.status)
			f.waitForNotice("无法确认")
			f.assertNoWork()
		})
	}
}

func TestAutoRejectsChangedStateAndUnauthorizedWriters(t *testing.T) {
	for _, name := range []string{"plan", "qa", "free chat", "workspace changed", "item appeared", "missing item"} {
		t.Run(name, func(t *testing.T) {
			f := newRoomFixture(t)
			task, _ := f.server.store.GetTask(f.taskID)
			r, _ := f.server.store.GetRun("run-dev")
			notice, action := "可开发的主责成员", "develop"
			if name == "qa" {
				r.Role = "qa"
			}
			if name == "free chat" {
				task.FreeChat = true
				notice = "项目会话"
				if err := f.server.store.UpdateTask(task); err != nil {
					t.Fatal(err)
				}
			}
			if err := f.server.store.UpdateRun(r); err != nil {
				t.Fatal(err)
			}
			m := f.post("messages", map[string]any{"content": "可以", "workflow": "auto_route"})
			f.codex.receive(t, m.ID)
			switch name {
			case "plan":
				f.setPermission(r.ID, protocol.PermPlan)
			case "workspace changed":
				r.WorktreePath = t.TempDir()
				if err := f.server.store.UpdateRun(r); err != nil {
					t.Fatal(err)
				}
				notice = "工作区已变更"
			case "item appeared":
				if err := f.server.board.Update(func(st *wb.State) error {
					st.Items = []wb.Item{{ID: "other", Task: task.ID, Root: r.WorktreePath, Status: "local"}}
					return nil
				}); err != nil {
					t.Fatal(err)
				}
				notice = "工作项或交付策略已更新"
			case "missing item":
				action, notice = "resume", "没有可继续"
			}
			f.codex.finish("AIO_ROUTE_"+m.ID+" "+action, "success")
			f.waitForNotice(notice)
			if name == "item appeared" {
				item := waitItem(t, f.server, "local")
				if item.ID != "other" || item.Message != "" {
					t.Fatal(item)
				}
				return
			}
			f.assertNoWork()
		})
	}
}

func TestAutoOnlyPrimaryCanStartWorkAndQueueResumesAfterWork(t *testing.T) {
	f := newRoomFixture(t)
	m := f.post("messages", map[string]any{"content": "@所有人 按这个方案做", "workflow": "auto_route"})
	f.codex.receive(t, "AIO_ROUTE_"+m.ID)
	peer := f.agy.receive(t, "[AIO 只读协作]")
	if strings.Contains(peer.Prompt, "AIO_ROUTE_") {
		t.Fatal("two members armed")
	}
	f.agy.finish("另一位成员负责实现", "success")
	f.waitFor(1, 0, 0)
	later := f.post("messages", map[string]any{"target_run_ids": []string{"run-dev"}, "content": "第二个问题", "workflow": "auto_route", "queue_if_busy": true})
	f.codex.finish("AIO_ROUTE_"+m.ID+" develop", "success")
	f.codex.receive(t, "[AIO 工作项 "+m.ID+"]")
	f.waitFor(1, 1, 0)
	f.codex.finish("完成\nAIO_OK_"+m.ID, "success")
	pending := f.codex.receive(t, "AIO_ROUTE_"+later.ID)
	if !strings.Contains(pending.Prompt, "当前工作项") {
		t.Fatal("stale queue snapshot")
	}
	f.codex.finish("没有进一步修改", "success")
	f.waitFor(3, 0, 0)
	item := waitItem(t, f.server, "local")
	if item.Message != m.ID || item.Run != "run-dev" {
		t.Fatal(item)
	}
}

func TestAutoAgentRestrictionCannotElevateOrAuthorizeDelivery(t *testing.T) {
	f, _, _ := setupBoard(t)
	m := f.post("messages", map[string]any{"content": "照此实现", "workflow": "auto_route", "policy": "local"})
	f.route(m, "develop accept")
	f.codex.receive(t, "develop · local")
	item := waitItem(t, f.server, "building")
	if item.Policy != "local" {
		t.Fatal(item)
	}
}

func TestAutoHandlesAgyAsSoleWriter(t *testing.T) {
	f := newRoomFixture(t)
	r, _ := f.server.store.GetRun("run-qa")
	r.Role = "frontend"
	r.PermMode = protocol.PermAuto
	if err := f.server.store.UpdateRun(r); err != nil {
		t.Fatal(err)
	}
	m := f.post("messages", map[string]any{"content": "@agy 帮忙修一下", "workflow": "auto_route"})
	f.agy.receive(t, "AIO_ROUTE_"+m.ID)
	f.agy.finish("AIO_ROUTE_"+m.ID+" bugfix", "success")
	if got := f.agy.receive(t, "[AIO 工作项 "+m.ID+"] bugfix"); got.PermMode != r.PermMode {
		t.Fatal(got)
	}
	f.agy.finish("已完成\nAIO_OK_"+m.ID, "success")
	item := waitItem(t, f.server, "local")
	if item.Run != r.ID || len(f.codex.requests) != 0 {
		t.Fatal(item)
	}
}

func TestAutoIgnoresSupersededAndDuplicateCallbacks(t *testing.T) {
	f := newRoomFixture(t)
	original := f.post("messages", map[string]any{"content": "就按这个来", "workflow": "auto_route"})
	old := f.codex.receive(t, original.ID)
	latest := f.post("messages", map[string]any{"content": "等一下，先解释为什么", "workflow": "auto_route"})
	f.codex.receive(t, latest.ID)
	replay := func() {
		f.server.onStructuredTurnFinished(agentproto.Event{RunID: "run-dev", Type: agentproto.EventTurnComplete, Status: "success", Text: "AIO_ROUTE_" + original.ID + " develop"}, old.Prompt)
	}
	replay()
	f.codex.finish("解释清楚后再处理", "success")
	f.waitFor(1, 0, 0)
	replay()
	f.assertNoWork()
}

func TestAutoDoesNotInterceptQuotedControlsOrReadOnlyTurns(t *testing.T) {
	f := newRoomFixture(t)
	for n, step := range []struct{ prompt, input, workflow string }{
		{"[AIO 自动 ", "为什么「查看待办」和「问一下 Finance」不工作？", "auto_route"},
		{"[AIO discussion]", "只读分析，评估这次重构", ""},
		{"[AIO review]", "照这个开始做", "review"},
		{"[AIO chat]", "验收通过并推送", "chat"},
	} {
		m := f.post("messages", map[string]any{"content": step.input, "workflow": step.workflow})
		f.codex.receive(t, step.prompt)
		reply := "我只回答问题"
		if step.workflow != "" && step.workflow != "auto_route" {
			reply = "AIO_ROUTE_" + m.ID + " develop"
		}
		f.codex.finish(reply, "success")
		f.waitFor(n+1, 0, 0)
		f.assertNoWork()
	}
}
