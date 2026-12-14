package daemon

import (
	"strings"
	"testing"

	"github.com/loucongV/all-in-one/internal/protocol"
	"github.com/loucongV/all-in-one/internal/store"
)

func TestDistillRoomMessageForSyncStripsCodeAndKeepsConclusionAndArtifact(t *testing.T) {
	heavyCode := strings.Repeat("func foo() { fmt.Println(\"hello world line\") }\n", 30)
	longMsg := protocol.RoomMessage{
		ID:          "m-1",
		Kind:        protocol.RoomMsgAgent,
		SenderLabel: "架构 · agy",
		Artifacts:   []string{"round-1-lead-1024.md"},
		Content: "## 架构评估\n\n我们检查了整个支付链路，发现了并发重入隐患。\n\n```go\n" +
			heavyCode +
			"```\n\n| 字段 | 类型 | 说明 |\n|---|---|---|\n| a | int | 1 |\n| b | int | 2 |\n| c | int | 3 |\n| d | int | 4 |\n\n## 最终结论\n\n建议由 @开发 为 OrderService 加上分布式锁并补充幂等单测。",
	}

	distilled := distillRoomMessageForSync(longMsg, "/tmp/artifacts")
	if strings.Contains(distilled, "func foo()") {
		t.Fatalf("expected fenced code block to be stripped, got: %s", distilled)
	}
	if !strings.Contains(distilled, "架构评估") || !strings.Contains(distilled, "最终结论") {
		t.Fatalf("expected headings to be preserved, got: %s", distilled)
	}
	if !strings.Contains(distilled, "分布式锁") {
		t.Fatalf("expected closing conclusion to be preserved, got: %s", distilled)
	}
	if !strings.Contains(distilled, "/tmp/artifacts/round-1-lead-1024.md") {
		t.Fatalf("expected artifact pointer to be included, got: %s", distilled)
	}
	if len([]rune(distilled)) > 420 {
		t.Fatalf("expected compact distilled summary, got %d runes: %s", len([]rune(distilled)), distilled)
	}
}

func TestRosterInjectedOnlyOnChange(t *testing.T) {
	st, err := store.Open(t.TempDir())
	if err != nil {
		t.Fatalf("init store: %v", err)
	}
	s := &Server{store: st}
	task := protocol.Task{ID: "t1", Title: "Demo", LeadRunID: "r1"}
	runs := []protocol.Run{
		{ID: "r1", Agent: "agy", Role: "产品", RoleDesc: "需求与方案"},
		{ID: "r2", Agent: "codex", Role: "开发", RoleDesc: "编码实现"},
	}
	relay := protocol.TaskRelayConfig{Round: 1}

	p1 := s.formatDispatchPrompt(task, runs[0], "你", "第一轮问题", nil, relay, runs, "")
	if !strings.Contains(p1, "[群成员与职责分工]") {
		t.Fatalf("expected roster on first turn, got: %s", p1)
	}

	p2 := s.formatDispatchPrompt(task, runs[0], "你", "第二轮追问", nil, relay, runs, "")
	if strings.Contains(p2, "[群成员与职责分工]") {
		t.Fatalf("expected unchanged roster to be omitted on second turn, got: %s", p2)
	}

	// Modify a role description -> roster should be re-injected once.
	runs[1].RoleDesc = "核心后端与单测"
	p3 := s.formatDispatchPrompt(task, runs[0], "你", "第三轮", nil, relay, runs, "")
	if !strings.Contains(p3, "[群成员与职责分工]") || !strings.Contains(p3, "核心后端与单测") {
		t.Fatalf("expected updated roster to be re-injected after role change, got: %s", p3)
	}
}
