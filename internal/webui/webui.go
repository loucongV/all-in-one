package webui

import (
	"embed"
	"io/fs"
	"net/http"
	"os"
	"path"
	"path/filepath"
	"strings"
)

//go:embed all:dist
var embeddedFS embed.FS

// HasBundle reports whether either an external hot-reload web-dist directory
// or the compiled frontend dist/index.html is available.
func HasBundle() bool {
	if _, ok := resolveExternalDir(); ok {
		return true
	}
	_, err := fs.Stat(embeddedFS, "dist/index.html")
	return err == nil
}

// resolveExternalDir returns an external frontend directory if configured via
// AIO_WEB_DIR or present at ~/.aio/web-dist (containing index.html).
// This enables instant Web UI hot-reload without restarting the daemon or
// killing active Agent sessions.
func resolveExternalDir() (string, bool) {
	if envDir := strings.TrimSpace(os.Getenv("AIO_WEB_DIR")); envDir != "" {
		if fi, err := os.Stat(filepath.Join(envDir, "index.html")); err == nil && !fi.IsDir() {
			return envDir, true
		}
	}
	if home, err := os.UserHomeDir(); err == nil && home != "" {
		cand := filepath.Join(home, ".aio", "web-dist")
		if fi, statErr := os.Stat(filepath.Join(cand, "index.html")); statErr == nil && !fi.IsDir() {
			return cand, true
		}
	}
	return "", false
}

func activeRootFS() (fs.FS, error) {
	if dir, ok := resolveExternalDir(); ok {
		return os.DirFS(dir), nil
	}
	return fs.Sub(embeddedFS, "dist")
}

// Handler serves the AIO Web Cockpit SPA, preferring an external hot-reload
// directory (~/.aio/web-dist or AIO_WEB_DIR) when present and seamlessly
// falling back to the embedded single-binary bundle.
func Handler() http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.Method != http.MethodGet && r.Method != http.MethodHead {
			http.NotFound(w, r)
			return
		}
		cleanPath := path.Clean("/" + r.URL.Path)
		if strings.HasPrefix(cleanPath, "/api/") || strings.HasPrefix(cleanPath, "/ws/") || cleanPath == "/ide" || strings.HasPrefix(cleanPath, "/ide/") {
			http.NotFound(w, r)
			return
		}

		root, err := activeRootFS()
		if err != nil {
			http.Error(w, "web UI unavailable", http.StatusServiceUnavailable)
			return
		}
		if _, statErr := fs.Stat(root, "index.html"); statErr != nil {
			w.Header().Set("Content-Type", "text/html; charset=utf-8")
			w.WriteHeader(http.StatusServiceUnavailable)
			_, _ = w.Write([]byte(`<!doctype html><html><body style="font-family:system-ui;background:#0a0b0d;color:#f2f3f5;padding:32px"><h2>AIO Web Cockpit 尚未构建静态资源</h2><p>请运行 <code>make build-web</code> 或 <code>make web-hot</code> 构建前端。</p></body></html>`))
			return
		}

		rel := strings.TrimPrefix(cleanPath, "/")
		if rel != "" {
			if fi, statErr := fs.Stat(root, rel); statErr == nil && !fi.IsDir() {
				if strings.HasPrefix(rel, "assets/") {
					w.Header().Set("Cache-Control", "public, max-age=31536000, immutable")
				} else {
					w.Header().Set("Cache-Control", "no-cache")
				}
				http.FileServer(http.FS(root)).ServeHTTP(w, r)
				return
			}
		}

		// SPA fallback to index.html (always no-cache so hot-reloads pick up new hashed assets immediately).
		indexBytes, readErr := fs.ReadFile(root, "index.html")
		if readErr != nil {
			http.NotFound(w, r)
			return
		}
		w.Header().Set("Content-Type", "text/html; charset=utf-8")
		w.Header().Set("Cache-Control", "no-cache")
		_, _ = w.Write(indexBytes)
	})
}
