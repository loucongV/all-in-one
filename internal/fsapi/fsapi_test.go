package fsapi

import (
	"os"
	"path/filepath"
	"strings"
	"testing"
)

func TestResolveSafePathRejectsTraversal(t *testing.T) {
	root := t.TempDir()
	if _, _, _, err := ResolveSafePath(root, "../etc/passwd"); err == nil {
		t.Fatalf("expected error on path traversal")
	}
	if _, _, _, err := ResolveSafePath(root, "/etc/passwd"); err == nil {
		t.Fatalf("expected error on absolute path")
	}
	_, target, rel, err := ResolveSafePath(root, "src/main.go")
	if err != nil {
		t.Fatalf("unexpected error: %v", err)
	}
	if rel != "src/main.go" || !strings.HasSuffix(target, filepath.Join("src", "main.go")) {
		t.Fatalf("unexpected resolved path: rel=%q target=%q", rel, target)
	}
}

func TestFSReadWriteTreeOpsAndSearch(t *testing.T) {
	root := t.TempDir()
	if err := WriteFile(root, "src/app.go", "package main\nfunc HelloAIO() {}\n"); err != nil {
		t.Fatalf("write file: %v", err)
	}
	if err := ApplyOp(root, "mkdir", "docs", ""); err != nil {
		t.Fatalf("mkdir: %v", err)
	}
	if err := ApplyOp(root, "create", "docs/notes.md", ""); err != nil {
		t.Fatalf("create: %v", err)
	}
	if err := ApplyOp(root, "rename", "docs/notes.md", "docs/readme.md"); err != nil {
		t.Fatalf("rename: %v", err)
	}

	tree, err := ListTree(root, "", 2, false)
	if err != nil {
		t.Fatalf("list tree: %v", err)
	}
	if len(tree) != 2 || !tree[0].IsDir || tree[0].Name != "docs" || tree[1].Name != "src" {
		t.Fatalf("unexpected tree: %+v", tree)
	}

	fc, err := ReadFile(root, "src/app.go")
	if err != nil {
		t.Fatalf("read file: %v", err)
	}
	if fc.Language != "go" || !strings.Contains(fc.Content, "HelloAIO") {
		t.Fatalf("unexpected file content: %+v", fc)
	}

	matches, err := Search(root, "HelloAIO")
	if err != nil {
		t.Fatalf("search: %v", err)
	}
	if len(matches) != 1 || matches[0].Path != "src/app.go" || matches[0].Line != 2 {
		t.Fatalf("unexpected search matches: %+v", matches)
	}

	// Binary detection
	if err := os.WriteFile(filepath.Join(root, "bin.dat"), []byte{0x00, 0xff, 0x01}, 0o644); err != nil {
		t.Fatal(err)
	}
	binFile, err := ReadFile(root, "bin.dat")
	if err != nil || !binFile.Binary {
		t.Fatalf("expected binary file detection, got %+v err=%v", binFile, err)
	}

	// Valid UTF-8 text file whose multi-byte Chinese rune crosses the 8192-byte sample cut must NOT be flagged as binary.
	bigSQL := strings.Repeat("-- 中文注释 SQL 语句测试\n", 400)
	if err := os.WriteFile(filepath.Join(root, "v1.6.0.sql"), []byte(bigSQL), 0o644); err != nil {
		t.Fatal(err)
	}
	sqlFile, err := ReadFile(root, "v1.6.0.sql")
	if err != nil || sqlFile.Binary {
		t.Fatalf("expected UTF-8 SQL file not to be flagged as binary, got binary=%v err=%v", sqlFile.Binary, err)
	}
}

func TestReadExternalFile(t *testing.T) {
	dir := t.TempDir()
	javaPath := filepath.Join(dir, "SpringApplication.java")
	if err := os.WriteFile(javaPath, []byte("package org.springframework.boot;\npublic class SpringApplication {}\n"), 0o644); err != nil {
		t.Fatal(err)
	}
	fc, err := ReadExternalFile(javaPath)
	if err != nil {
		t.Fatalf("ReadExternalFile failed: %v", err)
	}
	if fc.Language != "java" || !strings.Contains(fc.Content, "SpringApplication") {
		t.Fatalf("unexpected external file content: %+v", fc)
	}

	if _, err := ReadExternalFile("relative/path.java"); err == nil {
		t.Fatalf("expected error for relative path")
	}
	envPath := filepath.Join(dir, ".env.local")
	if err := os.WriteFile(envPath, []byte("SECRET=1\n"), 0o600); err != nil {
		t.Fatal(err)
	}
	if _, err := ReadExternalFile(envPath); err == nil {
		t.Fatalf("expected error for .env file")
	}
	sshDir := filepath.Join(dir, ".ssh")
	if err := os.MkdirAll(sshDir, 0o700); err != nil {
		t.Fatal(err)
	}
	keyPath := filepath.Join(sshDir, "config")
	if err := os.WriteFile(keyPath, []byte("Host foo\n"), 0o600); err != nil {
		t.Fatal(err)
	}
	if _, err := ReadExternalFile(keyPath); err == nil {
		t.Fatalf("expected error for .ssh path")
	}
}

func TestListTreeAndListAllFilesFollowDirectorySymlinks(t *testing.T) {
	ext := t.TempDir()
	root := t.TempDir()

	// Real sub-directory inside root
	if err := os.MkdirAll(filepath.Join(root, "repo-a"), 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(root, "repo-a", "main.go"), []byte("package main\n"), 0o644); err != nil {
		t.Fatal(err)
	}

	// External directories & file symlinked into root (mirrors multi-repo worktree layout)
	docsDir := filepath.Join(ext, "docs")
	toolsDir := filepath.Join(ext, ".tools")
	roadmapFile := filepath.Join(ext, "ROADMAP.md")
	if err := os.MkdirAll(docsDir, 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(docsDir, "guide.md"), []byte("# Guide\n"), 0o644); err != nil {
		t.Fatal(err)
	}
	if err := os.MkdirAll(toolsDir, 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(toolsDir, "lint.sh"), []byte("#!/bin/sh\n"), 0o644); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(roadmapFile, []byte("# Roadmap\n"), 0o644); err != nil {
		t.Fatal(err)
	}

	if err := os.Symlink(docsDir, filepath.Join(root, "docs")); err != nil {
		t.Fatal(err)
	}
	if err := os.Symlink(toolsDir, filepath.Join(root, ".tools")); err != nil {
		t.Fatal(err)
	}
	if err := os.Symlink(roadmapFile, filepath.Join(root, "ROADMAP.md")); err != nil {
		t.Fatal(err)
	}
	// Broken symlink & cyclic symlink must be handled safely.
	if err := os.Symlink(filepath.Join(ext, "missing"), filepath.Join(root, "broken")); err != nil {
		t.Fatal(err)
	}
	if err := os.Symlink(root, filepath.Join(docsDir, "loop")); err != nil {
		t.Fatal(err)
	}

	tree, err := ListTree(root, "", 2, false)
	if err != nil {
		t.Fatalf("ListTree failed: %v", err)
	}
	byName := make(map[string]TreeEntry, len(tree))
	for _, entry := range tree {
		byName[entry.Name] = entry
	}
	if _, exists := byName[".tools"]; exists {
		t.Fatalf("expected hidden symlinked directory .tools to be hidden when showHidden=false")
	}
	if _, exists := byName["broken"]; exists {
		t.Fatalf("expected broken symlink to be omitted")
	}
	docsEntry, ok := byName["docs"]
	if !ok || !docsEntry.IsDir {
		t.Fatalf("expected symlinked directory docs to have IsDir=true, got %+v", docsEntry)
	}
	if !docsEntry.HasChildren || len(docsEntry.Children) == 0 {
		t.Fatalf("expected symlinked directory docs to load children, got %+v", docsEntry)
	}
	roadmapEntry, ok := byName["ROADMAP.md"]
	if !ok || roadmapEntry.IsDir || roadmapEntry.Size != int64(len("# Roadmap\n")) {
		t.Fatalf("expected symlinked file ROADMAP.md to have IsDir=false and target size, got %+v", roadmapEntry)
	}

	// Expanding inside a symlinked directory directly
	subTree, err := ListTree(root, "docs", 1, false)
	if err != nil {
		t.Fatalf("ListTree docs failed: %v", err)
	}
	foundGuide := false
	for _, entry := range subTree {
		if entry.Path == "docs/guide.md" && !entry.IsDir {
			foundGuide = true
		}
	}
	if !foundGuide {
		t.Fatalf("expected docs/guide.md in subTree, got %+v", subTree)
	}

	// Quick Open file listing should traverse symlinked directories and not list directories as files.
	files, err := ListAllFiles(root, 100)
	if err != nil {
		t.Fatalf("ListAllFiles failed: %v", err)
	}
	fileSet := make(map[string]bool, len(files))
	for _, f := range files {
		fileSet[f] = true
	}
	if fileSet["docs"] || fileSet[".tools"] || fileSet["broken"] {
		t.Fatalf("expected directories/broken symlinks not to appear as files: %+v", files)
	}
	if !fileSet["docs/guide.md"] || !fileSet["ROADMAP.md"] || !fileSet["repo-a/main.go"] {
		t.Fatalf("expected files inside symlinked dirs and root to be listed, got %+v", files)
	}
}
