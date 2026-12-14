package handoff

import (
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"

	"github.com/loucongV/all-in-one/internal/protocol"
)

func TestCollectAndBuildHandoffBrief(t *testing.T) {
	dir := t.TempDir()
	runGit := func(args ...string) {
		cmd := exec.Command("git", append([]string{"-C", dir}, args...)...)
		cmd.Env = append(os.Environ(),
			"GIT_AUTHOR_NAME=tester", "GIT_AUTHOR_EMAIL=test@example.com",
			"GIT_COMMITTER_NAME=tester", "GIT_COMMITTER_EMAIL=test@example.com",
		)
		if out, err := cmd.CombinedOutput(); err != nil {
			t.Fatalf("git %v failed: %v %s", args, err, out)
		}
	}
	runGit("init")
	if err := os.WriteFile(filepath.Join(dir, "main.go"), []byte("package main\nfunc main(){}\n"), 0o644); err != nil {
		t.Fatal(err)
	}
	runGit("add", ".")
	runGit("commit", "-m", "init")
	if err := os.WriteFile(filepath.Join(dir, "main.go"), []byte("package main\nimport \"fmt\"\nfunc main(){fmt.Println(1)}\n"), 0o644); err != nil {
		t.Fatal(err)
	}

	sum := CollectAndBuild(ContextInput{
		ProjectName:  "demo-app",
		TaskTitle:    "add-logging",
		SourceAgent:  "claude",
		TargetAgent:  "codex",
		Branch:       "aio/add-logging",
		WorktreePath: dir,
		ScreenTail:   "\x1b[32mPASS\x1b[0m all tests green\nReady for review.",
		Preset:       Presets()[1], // Review
		ExtraNote:    "重点检查并发安全",
	})

	if sum.ChangedFiles != 1 {
		t.Fatalf("expected 1 changed file, got %d", sum.ChangedFiles)
	}
	if !strings.Contains(sum.Brief, "claude -> codex") ||
		!strings.Contains(sum.Brief, "main.go") ||
		!strings.Contains(sum.Brief, "PASS all tests green") ||
		!strings.Contains(sum.Brief, "重点检查并发安全") {
		t.Fatalf("unexpected handoff brief:\n%s", sum.Brief)
	}

	got := PickDefaultTargetAgent("claude", []protocol.AgentInfo{
		{Name: "claude", Available: true},
		{Name: "codex", Available: true},
	})
	if got != "codex" {
		t.Fatalf("PickDefaultTargetAgent = %q, want codex", got)
	}
}
