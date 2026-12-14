package gitops

import (
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
)

func initTestRepo(t *testing.T, dir, branch string) {
	t.Helper()
	if err := os.MkdirAll(dir, 0o755); err != nil {
		t.Fatal(err)
	}
	run := func(args ...string) {
		cmd := exec.Command("git", args...)
		cmd.Dir = dir
		if out, err := cmd.CombinedOutput(); err != nil {
			t.Fatalf("git %v in %s failed: %v\n%s", args, dir, err, string(out))
		}
	}
	run("init", "-b", branch)
	run("config", "user.email", "test@aio.local")
	run("config", "user.name", "AIO Test")
}

func TestGitOpsStatusDiffStageCommit(t *testing.T) {
	dir := t.TempDir()
	initTestRepo(t, dir, "main")

	f := filepath.Join(dir, "hello.go")
	if err := os.WriteFile(f, []byte("package main\n// v1\n"), 0o644); err != nil {
		t.Fatal(err)
	}
	if err := Stage(dir, []string{"hello.go"}, ""); err != nil {
		t.Fatal(err)
	}
	if _, err := Commit(dir, "initial", ""); err != nil {
		t.Fatal(err)
	}

	if err := os.WriteFile(f, []byte("package main\n// v2\n"), 0o644); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(dir, "extra.txt"), []byte("new file\n"), 0o644); err != nil {
		t.Fatal(err)
	}

	st, err := Status(dir)
	if err != nil {
		t.Fatalf("status: %v", err)
	}
	if !st.IsRepo || st.IsMultiRepo || st.Branch != "main" || len(st.Files) != 2 {
		t.Fatalf("unexpected status: %+v", st)
	}

	diff, err := FileDiff(dir, "hello.go", false)
	if err != nil {
		t.Fatalf("file diff: %v", err)
	}
	if diff.Original != "package main\n// v1\n" || diff.Modified != "package main\n// v2\n" || diff.Language != "go" {
		t.Fatalf("unexpected diff: %+v", diff)
	}

	if err := Stage(dir, []string{"hello.go"}, ""); err != nil {
		t.Fatalf("stage: %v", err)
	}
	if _, err := Commit(dir, "update hello", ""); err != nil {
		t.Fatalf("commit: %v", err)
	}

	stAfter, err := Status(dir)
	if err != nil {
		t.Fatalf("status after commit: %v", err)
	}
	if len(stAfter.Files) != 1 || stAfter.Files[0].Path != "extra.txt" {
		t.Fatalf("expected only extra.txt remaining, got %+v", stAfter.Files)
	}

	if err := Discard(dir, "extra.txt"); err != nil {
		t.Fatalf("discard untracked: %v", err)
	}
	stClean, _ := Status(dir)
	if len(stClean.Files) != 0 {
		t.Fatalf("expected clean tree, got %+v", stClean.Files)
	}
}

func TestGitOpsIDEAStyleMultiRepoWorkspace(t *testing.T) {
	ws := t.TempDir()
	apiDir := filepath.Join(ws, "service-api")
	webDir := filepath.Join(ws, "apps", "web-ui")
	initTestRepo(t, apiDir, "feat/api")
	initTestRepo(t, webDir, "main")

	// Initial commits in both nested repos
	if err := os.WriteFile(filepath.Join(apiDir, "main.go"), []byte("v1\n"), 0o644); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(webDir, "index.ts"), []byte("const a = 1\n"), 0o644); err != nil {
		t.Fatal(err)
	}
	if err := Stage(ws, nil, ""); err != nil {
		t.Fatalf("multi stage all: %v", err)
	}
	if _, err := Commit(ws, "init multi", ""); err != nil {
		t.Fatalf("multi commit all: %v", err)
	}

	// Modify files inside both nested repos
	if err := os.WriteFile(filepath.Join(apiDir, "main.go"), []byte("v2\n"), 0o644); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(webDir, "index.ts"), []byte("const a = 2\n"), 0o644); err != nil {
		t.Fatal(err)
	}

	st, err := Status(ws)
	if err != nil {
		t.Fatalf("multi status: %v", err)
	}
	if !st.IsRepo || !st.IsMultiRepo || len(st.Repos) != 2 || len(st.Files) != 2 {
		t.Fatalf("unexpected multi status: %+v", st)
	}

	// Verify Diff routing for nested sub-repo path
	diff, err := FileDiff(ws, "apps/web-ui/index.ts", false)
	if err != nil {
		t.Fatalf("nested file diff: %v", err)
	}
	if diff.Original != "const a = 1\n" || diff.Modified != "const a = 2\n" || diff.Language != "typescript" {
		t.Fatalf("unexpected nested diff: %+v", diff)
	}

	// Stage only service-api/main.go and commit across workspace (should commit only service-api)
	if err := Stage(ws, []string{"service-api/main.go"}, ""); err != nil {
		t.Fatalf("stage nested file: %v", err)
	}
	out, err := Commit(ws, "bump api", "")
	if err != nil {
		t.Fatalf("commit nested: %v", err)
	}
	if !strings.Contains(out, "[service-api]") || strings.Contains(out, "[apps/web-ui]") {
		t.Fatalf("expected commit only in service-api, got: %q", out)
	}

	stAfter, err := Status(ws)
	if err != nil {
		t.Fatal(err)
	}
	if len(stAfter.Files) != 1 || stAfter.Files[0].Path != "apps/web-ui/index.ts" {
		t.Fatalf("expected only apps/web-ui/index.ts remaining, got %+v", stAfter.Files)
	}

	// Discard nested tracked file
	if err := Discard(ws, "apps/web-ui/index.ts"); err != nil {
		t.Fatalf("discard nested file: %v", err)
	}
	stFinal, _ := Status(ws)
	if len(stFinal.Files) != 0 {
		t.Fatalf("expected clean multi-repo workspace, got %+v", stFinal.Files)
	}
}
