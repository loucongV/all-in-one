package workboard

import (
	"errors"
	"os"
	"strings"
	"sync"
	"testing"
)

func TestOnlyExplicitControlsAreHandledLocally(t *testing.T) {
	for _, tc := range []struct {
		text, flow, policy, capture, scope string
	}{
		{"我们讨论一下如何修复支付异常？", "", "", "", ""},
		{"客户希望采购订单可以分批入库，这个版本先不做", "", "", "", ""},
		{"这个 Bug 暂时不修", "", "", "", ""},
		{"不要记录这个想法", "", "", "", ""},
		{"只读分析，重构登录流程", "discussion", "", "", ""},
		{"修复空指针，这次直接推送", "", "auto", "", ""},
		{"帮我实现页面，我本地测试", "", "accept", "", ""},
		{"帮我实现页面，先不提交", "", "local", "", ""},
		{"重构登录流程，仅本地提交", "", "commit", "", ""},
		{"只改本地，直接推送", "", "local", "", ""},
		{"全局默认，自动提交", "", "auto", "", "global"},
		{"这个项目以后都需要人工验收", "", "accept", "", "project"},
		{"后面的小问题直接推送", "", "auto", "", "task"},
		{"以后默认自动提交", "", "auto", "", "global"},
	} {
		got := Parse(tc.text)
		if got.Workflow != tc.flow || got.Policy != tc.policy || got.Capture != tc.capture || got.Scope != tc.scope {
			t.Errorf("%q %+v", tc.text, got)
		}
	}
	if Parse("测试通过，可以提交了吗？").Approve || !Parse("测试通过，可以提交了").Approve {
		t.Fatal("only explicit approval can deliver")
	}
}

func TestConversationalTextDoesNotSelectAWorkflow(t *testing.T) {
	for _, tc := range []struct{ text, policy string }{
		{"开发吧", ""},
		{"好的，优化一下", ""},
		{"继续完成", ""},
		{"继续完成吧！", ""},
		{"@codex 开发吧。", ""},
		{"@codex @agy 好的，优化一下吧", ""},
		{"继续开发", ""},
		{"开发吧，只改本地", "local"},
		{"优化一下，我先测试", "accept"},
		{"完善开发吧，现在不好用", ""},
		{"所有的下拉样式不统一，和我们系统不适配。这个需要优化一下", ""},
		{"这个体验不好，可以优化一下，第一是加载慢，第二是配置下拉跳来跳去", ""},
		{"@codex：麻烦你帮我优化一下这个布局，只改本地。", "local"},
		{"按刚才的方案开发吧，先不提交", "local"},
		{"好的，开始开发吧，先不提交", "local"},
		{"继续完成目录不能预览的问题吧", ""},
		{"好的，继续完善一下吧！", ""},
		{"这个下拉框需要优化一下", ""},
		{"这里优化下，样式要跟系统一致", ""},
		{"你帮我优化一下只读模式的提示文案", ""},
		{"可以的，帮忙完善一下权限配置", ""},
		{"帮我把这里的样式优化一下", ""},
		{"请继续实现上面的功能，等我验收", "accept"},
		{"现在不好用\n继续优化一下权限配置", ""},
		{"继续修改，让所有工作流继承对应 Agent 的权限，禁止自动覆盖权限，同时优化自然语言开发指令识别，只改本地。", "local"},
		{"优化一下指令识别，支持「直接推送」和「代码评审」", ""},
	} {
		got := Parse(tc.text)
		if got != (Intent{Policy: tc.policy}) {
			t.Errorf("%q: unexpected local decision %+v", tc.text, got)
		}
	}
	for _, text := range []string{
		"好的", "继续", "优化了吗？", "要继续完成吗", "能不能优化一下", "开发吧？",
		"先别开发吧", "暂时不要优化一下", "别继续完成", "只讨论，优化一下", "先记录需求，继续完成",
		"为什么说「开发吧」没生效", "优化一下是什么意思", "如果我说继续完成", "代码评审，优化一下",
		"这个需要优化一下吗", "能不能帮我优化一下这个布局", "看看哪些地方需要优化一下",
		"为什么要继续开发", "继续完成了吗", "先别继续开发", "不用优化一下了",
		"优化一下，先别动代码", "你觉得，完善开发吧，这样说合适吗",
		"我之前说的是「完善开发吧，现在不好用」", "如果我说，开发吧，会发生什么",
		"举个例子，继续完成目录预览", "不要继续修改这个配置", "不要帮我开发，只改本地",
		"只读分析，继续完成", "这句话是示例：\"请开发这个功能\"", "「继续修改」是什么意思",
		"只读，优化一下思路", "仅限只读。完善开发吧，现在不好用", "优化一下方案，不动代码",
		"先不要继续完成，只改本地", "示例：`开发吧，直接推送`", "代码示例\n```text\n继续修改\n```",
	} {
		got := Parse(text)
		if got.Continue || got.Workflow == "develop" || got.Workflow == "bugfix" || got.Workflow == "refactor" || got.Approve || got.PolicyOnly || got.Scope != "" {
			t.Errorf("%q must not authorize work: %+v", text, got)
		}
	}
}

func TestAgentIntentIsBoundToOneMessageAndCannotAuthorizeDelivery(t *testing.T) {
	for _, bad := range []string{"AIO_ROUTE_1 resume", "AIO_ROUTE_2 approve", "AIO_ROUTE_2 develop auto", "AIO_ROUTE_2 resume commit", "AIO_ROUTE_2 develop yolo", "AIO_ROUTE_2 feature local", "AIO_ROUTE_2 develop\nAIO_OK_2", "示例 AIO_ROUTE_2 develop", "AIO_ROUTE_2 develop /tmp", "AIO_OK_2",
		"AIO_ROUTE_2 operate local", "AIO_ROUTE_2 operate accept", "AIO_ROUTE_2 operate yolo", "AIO_ROUTE_2 operate /tmp"} {
		if _, ok := AgentIntent("2", bad); ok {
			t.Errorf("accepted %q", bad)
		}
	}
	for action, want := range map[string]Intent{
		"operate":       {Workflow: "operate"},
		"resume local":  {Workflow: "develop", Continue: true, Policy: "local"},
		"refactor":      {Workflow: "refactor"},
		"bugfix accept": {Workflow: "bugfix", Policy: "accept"},
		"candidate":     {Capture: "feature", Status: "candidate"},
		"knowledge":     {Capture: "knowledge", Status: "confirmed"},
		"bug":           {Capture: "bug", Status: "backlog"},
	} {
		if got, ok := AgentIntent("2", "AIO_ROUTE_2 "+action+"\n"); !ok || got != want {
			t.Errorf("action %s: %+v", action, got)
		}
	}
}

func TestCaptureDeduplicatesWithoutLosingHistory(t *testing.T) {
	b := New(t.TempDir())
	err := b.Update(func(st *State) error {
		for _, m := range []string{"a", "a", "b"} {
			text := "客户希望采购订单支持分批入库，这个版本先不做"
			intent, ok := AgentIntent(m, "AIO_ROUTE_"+m+" feature")
			if !ok {
				t.Fatal("missing feature action")
			}
			if _, err := st.Capture("room", m, text, []string{"erp"}, intent); err != nil {
				return err
			}
		}
		return nil
	})
	if err != nil {
		t.Fatal(err)
	}
	st, err := b.Read()
	if err != nil || len(st.Entries) != 1 || len(st.Entries[0].History) != 2 {
		t.Fatalf("state: %+v %v", st, err)
	}
	title := "采购订单支持分批入库"
	id := st.Match("erp", "开始实现"+title)
	if id == "" || !strings.Contains(st.Context("erp", title, id), title) || st.Context("finance", title, id) != "" {
		t.Fatal("invalid project memory scope")
	}
}
func TestTransactionalSaveConcurrentAndRecover(t *testing.T) {
	b := New(t.TempDir())
	var g sync.WaitGroup
	for n := range 12 {
		g.Go(func() {
			err := b.Update(func(st *State) error {
				st.Items = append(st.Items, Item{ID: ID("item"), Status: "building"})
				st.Profiles["global"] = Profile{Policy: "commit"}
				return nil
			})
			if err != nil {
				t.Errorf("%d: %v", n, err)
			}
		})
	}
	g.Wait()
	failed := b.Update(func(st *State) error { st.Items = nil; return errors.New("error") })
	if failed == nil {
		t.Fatal("lost error")
	}
	if err := b.Recover(); err != nil {
		t.Fatal(err)
	}
	st, err := b.Read()
	if err != nil || len(st.Items) != 12 || st.Revision != 13 {
		t.Fatal(err, st)
	}
	for _, i := range st.Items {
		if i.Status != "blocked" {
			t.Fatal("replayed on restart")
		}
	}
	if st.Policy("task", "erp") != "commit" {
		t.Fatal("global")
	}
	st.Profiles["project/erp"] = Profile{Policy: "accept"}
	if st.Policy("task", "erp") != "accept" {
		t.Fatal("project")
	}
	st.Profiles["task/task"] = Profile{Policy: "auto"}
	if st.Policy("task", "erp") != "auto" {
		t.Fatal("session")
	}
	if err := os.WriteFile(b.path, []byte("invalid"), 0600); err != nil {
		t.Fatal(err)
	}
	if err := b.Update(func(*State) error { return nil }); err == nil {
		t.Fatal("corrupt file overwritten")
	}
}
