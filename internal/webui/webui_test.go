package webui

import (
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

func TestHandlerHotReloadOverride(t *testing.T) {
	dir := t.TempDir()
	if err := os.WriteFile(filepath.Join(dir, "index.html"), []byte("<html><body>hot-v1</body></html>"), 0o644); err != nil {
		t.Fatal(err)
	}
	t.Setenv("AIO_WEB_DIR", dir)

	h := Handler()
	rec := httptest.NewRecorder()
	h.ServeHTTP(rec, httptest.NewRequest(http.MethodGet, "/", nil))
	if rec.Code != http.StatusOK || !strings.Contains(rec.Body.String(), "hot-v1") {
		t.Fatalf("expected hot-v1, got %d %q", rec.Code, rec.Body.String())
	}

	// Update index.html on disk without restarting handler -> immediately serves hot-v2.
	if err := os.WriteFile(filepath.Join(dir, "index.html"), []byte("<html><body>hot-v2</body></html>"), 0o644); err != nil {
		t.Fatal(err)
	}
	rec2 := httptest.NewRecorder()
	h.ServeHTTP(rec2, httptest.NewRequest(http.MethodGet, "/", nil))
	if rec2.Code != http.StatusOK || !strings.Contains(rec2.Body.String(), "hot-v2") {
		t.Fatalf("expected hot-v2 on hot reload, got %d %q", rec2.Code, rec2.Body.String())
	}
}
