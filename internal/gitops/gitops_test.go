package gitops

import (
	"os"
	"os/exec"
	"path/filepath"
	"testing"
)

func initTestRepo(t *testing.T, dir, branch string) {
	t.Helper()
	if err := os.MkdirAll(dir, 0o755); err != nil {
		t.Fatal(err)
	}
	runGitCmd(t, dir, "init", "-b", branch)
	runGitCmd(t, dir, "config", "user.email", "test@aio.local")
	runGitCmd(t, dir, "config", "user.name", "AIO Test")
}

func runGitCmd(t *testing.T, dir string, args ...string) {
	t.Helper()
	cmd := exec.Command("git", args...)
	cmd.Dir = dir
	if out, err := cmd.CombinedOutput(); err != nil {
		t.Fatalf("git %v in %s failed: %v\n%s", args, dir, err, string(out))
	}
}

func TestGitOpsStatusAndDiff(t *testing.T) {
	dir := t.TempDir()
	initTestRepo(t, dir, "main")

	f := filepath.Join(dir, "hello.go")
	if err := os.WriteFile(f, []byte("package main\n// v1\n"), 0o644); err != nil {
		t.Fatal(err)
	}
	runGitCmd(t, dir, "add", "hello.go")
	runGitCmd(t, dir, "commit", "-m", "initial")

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
}

func TestGitOpsIDEAStyleMultiRepoWorkspace(t *testing.T) {
	ws := t.TempDir()
	apiDir := filepath.Join(ws, "service-api")
	webDir := filepath.Join(ws, "apps", "web-ui")
	initTestRepo(t, apiDir, "feat/api")
	initTestRepo(t, webDir, "main")

	if err := os.WriteFile(filepath.Join(apiDir, "main.go"), []byte("v1\n"), 0o644); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(webDir, "index.ts"), []byte("const a = 1\n"), 0o644); err != nil {
		t.Fatal(err)
	}
	runGitCmd(t, apiDir, "add", "-A")
	runGitCmd(t, apiDir, "commit", "-m", "init api")
	runGitCmd(t, webDir, "add", "-A")
	runGitCmd(t, webDir, "commit", "-m", "init web")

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

	diff, err := FileDiff(ws, "apps/web-ui/index.ts", false)
	if err != nil {
		t.Fatalf("nested file diff: %v", err)
	}
	if diff.Original != "const a = 1\n" || diff.Modified != "const a = 2\n" || diff.Language != "typescript" {
		t.Fatalf("unexpected nested diff: %+v", diff)
	}
}
