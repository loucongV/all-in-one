package knowledge

import (
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
)

func TestKnowledgeBaseZeroPollutionMountAndDocsListing(t *testing.T) {
	tmp := t.TempDir()
	aioHome := filepath.Join(tmp, "aio")
	userHome := filepath.Join(tmp, "home")

	// Create a shared docs folder.
	kbDir := filepath.Join(tmp, "company-specs")
	if err := os.MkdirAll(filepath.Join(kbDir, "api"), 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(kbDir, "README.md"), []byte("# Company Specs"), 0o644); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(kbDir, "api", "auth.md"), []byte("# Auth Spec"), 0o644); err != nil {
		t.Fatal(err)
	}

	// Create a real Git repo as target project.
	projDir := filepath.Join(tmp, "my-service")
	if err := os.MkdirAll(projDir, 0o755); err != nil {
		t.Fatal(err)
	}
	if out, err := exec.Command("git", "init", projDir).CombinedOutput(); err != nil {
		t.Fatalf("git init failed: %v %s", err, out)
	}

	mgr := NewManager(aioHome, userHome)
	repo, err := mgr.AddLocal("Company Specs", kbDir, "团队架构与接口规范")
	if err != nil {
		t.Fatalf("AddLocal: %v", err)
	}
	if repo.DocCount != 2 {
		t.Fatalf("expected 2 docs, got %d", repo.DocCount)
	}

	// Mount onto project -> symlink exists AND `git status --porcelain` stays 100% clean!
	mounted, err := mgr.ToggleProjectMount(repo.ID, "proj-1", projDir)
	if err != nil || !mounted {
		t.Fatalf("ToggleProjectMount mount failed: mounted=%v err=%v", mounted, err)
	}
	linkPath := filepath.Join(projDir, ".aio-docs", repo.ID)
	if _, err := os.Readlink(linkPath); err != nil {
		t.Fatalf("expected symlink at %s: %v", linkPath, err)
	}
	statusOut, err := exec.Command("git", "-C", projDir, "status", "--porcelain").CombinedOutput()
	if err != nil {
		t.Fatalf("git status failed: %v", err)
	}
	if strings.TrimSpace(string(statusOut)) != "" {
		t.Fatalf("expected zero git pollution after mount, got git status:\n%s", string(statusOut))
	}

	docs := mgr.ListDocs(repo.Path)
	if len(docs) != 2 {
		t.Fatalf("expected 2 listed docs, got %d", len(docs))
	}

	// Unmount -> cleans symlink and empty .aio-docs dir
	mounted, err = mgr.ToggleProjectMount(repo.ID, "proj-1", projDir)
	if err != nil || mounted {
		t.Fatalf("ToggleProjectMount unmount failed: mounted=%v err=%v", mounted, err)
	}
	if _, err := os.Stat(filepath.Join(projDir, ".aio-docs")); !os.IsNotExist(err) {
		t.Fatalf("expected empty .aio-docs dir to be removed on unmount")
	}
}
