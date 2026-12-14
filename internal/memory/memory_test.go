package memory

import (
	"strings"
	"testing"
)

func TestStoreFourLayerCRUDAndContextBlock(t *testing.T) {
	st := NewStore(t.TempDir())

	g, err := st.Save(Item{Scope: ScopeGlobal, Kind: KindRule, Title: "Go 规范", Content: "错误必须显式处理", Pinned: true})
	if err != nil || g.ID == "" {
		t.Fatalf("save global: %v", err)
	}
	p, err := st.Save(Item{Scope: ScopeProject, ProjectID: "proj-1", Kind: KindDecision, Title: "AIO 2.0", Content: "项目为核心，默认单人直达"})
	if err != nil {
		t.Fatalf("save project: %v", err)
	}
	if _, err := st.Save(Item{Scope: ScopeProject, ProjectID: "proj-other", Kind: KindFact, Title: "其他项目", Content: "不应泄露到 proj-1"}); err != nil {
		t.Fatalf("save other project: %v", err)
	}
	tk, err := st.Save(Item{Scope: ScopeTask, ProjectID: "proj-1", TaskID: "task-1", Kind: KindSummary, Title: "本轮方案", Content: "先交付 M1-M4"})
	if err != nil {
		t.Fatalf("save task: %v", err)
	}
	if _, err := st.Save(Item{Scope: ScopeMember, ProjectID: "proj-1", Role: "qa", Kind: KindRule, Title: "QA 清单", Content: "优先核对并发竞态"}); err != nil {
		t.Fatalf("save member: %v", err)
	}

	block := st.BuildContextBlock("proj-1", "task-1", "qa", 1200)
	for _, want := range []string{"AIO 2.0", "先交付 M1-M4", "QA 清单", "Go 规范"} {
		if !strings.Contains(block, want) {
			t.Fatalf("missing %q in block:\n%s", want, block)
		}
	}
	if strings.Contains(block, "不应泄露到 proj-1") {
		t.Fatalf("cross-project memory leaked:\n%s", block)
	}

	p.Content = "项目为核心，四层记忆自动注入"
	updated, err := st.Save(p)
	if err != nil || updated.Content != p.Content {
		t.Fatalf("update failed: %v", err)
	}
	if err := st.Delete(tk.ID); err != nil {
		t.Fatalf("delete failed: %v", err)
	}
	list, err := st.List(Filter{Scope: ScopeTask, TaskID: "task-1"})
	if err != nil || len(list) != 0 {
		t.Fatalf("expected deleted task memory, got %+v, %v", list, err)
	}
}
