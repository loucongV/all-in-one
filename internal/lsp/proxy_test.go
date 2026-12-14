package lsp

import (
	"bufio"
	"bytes"
	"os"
	"path/filepath"
	"testing"
)

func TestLSPFrameRoundTrip(t *testing.T) {
	var buf bytes.Buffer
	msg := []byte(`{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}`)
	if err := WriteLSPFrame(&buf, msg); err != nil {
		t.Fatalf("write frame: %v", err)
	}
	got, err := ReadLSPFrame(bufio.NewReader(&buf))
	if err != nil {
		t.Fatalf("read frame: %v", err)
	}
	if !bytes.Equal(got, msg) {
		t.Fatalf("frame mismatch: got %q want %q", got, msg)
	}
}

func TestDetectAvailableReturnsKnownSpecs(t *testing.T) {
	list := DetectAvailable()
	if len(list) < 4 {
		t.Fatalf("expected at least 4 LSP specs, got %d", len(list))
	}
}

func TestManagerResolvesIsolatedBinaryAndMultiRepoRoot(t *testing.T) {
	home := t.TempDir()
	mgr := NewManager(home)

	// Fake isolated gopls binary under <home>/lsp/go/bin/gopls
	fakeBin := filepath.Join(home, "lsp", "go", "bin", "gopls")
	if err := os.MkdirAll(filepath.Dir(fakeBin), 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(fakeBin, []byte("#!/bin/sh\n"), 0o755); err != nil {
		t.Fatal(err)
	}

	gotBin, _, markers, err := mgr.LookupForLanguage("go")
	if err != nil || gotBin != fakeBin {
		t.Fatalf("expected managed gopls %q, got %q err=%v", fakeBin, gotBin, err)
	}

	// Verify multi-repo project root detection (e.g. erp/sample-testing/cmd/main.go -> erp/sample-testing)
	ws := t.TempDir()
	subMod := filepath.Join(ws, "sample-testing")
	filePath := filepath.Join(subMod, "cmd", "main.go")
	if err := os.MkdirAll(filepath.Dir(filePath), 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(subMod, "go.mod"), []byte("module test\n"), 0o644); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filePath, []byte("package main\n"), 0o644); err != nil {
		t.Fatal(err)
	}

	resolved := FindProjectRoot(ws, "sample-testing/cmd/main.go", markers)
	if resolved != subMod {
		t.Fatalf("expected sub-repo root %q, got %q", subMod, resolved)
	}

	// Verify multi-module Maven climbs to parent pom.xml without crossing into erp/ workspace root
	mavenParent := filepath.Join(ws, "sample-backend")
	mavenChild := filepath.Join(mavenParent, "module-core", "src", "main", "java", "App.java")
	_ = os.MkdirAll(filepath.Dir(mavenChild), 0o755)
	_ = os.WriteFile(filepath.Join(mavenParent, "pom.xml"), []byte("<project/>"), 0o644)
	_ = os.WriteFile(filepath.Join(mavenParent, "module-core", "pom.xml"), []byte("<project/>"), 0o644)
	_ = os.WriteFile(mavenChild, []byte("class App {}"), 0o644)

	gotMaven := FindProjectRoot(ws, "sample-backend/module-core/src/main/java/App.java", []string{"pom.xml"})
	if gotMaven != mavenParent {
		t.Fatalf("expected multi-module Maven parent %q, got %q", mavenParent, gotMaven)
	}
}
