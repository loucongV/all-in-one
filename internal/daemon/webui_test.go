package daemon

import (
	"bytes"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"

	"github.com/loucongV/all-in-one/internal/adapter"
	"github.com/loucongV/all-in-one/internal/store"
)

func TestWebUICookieAuthAndQuickNotesAPI(t *testing.T) {
	home := t.TempDir()
	st, err := store.Open(home)
	if err != nil {
		t.Fatalf("open store: %v", err)
	}
	srv := NewServer(st, adapter.DefaultRegistry(), home+"/daemon.sock", "")
	srv.SetTCPListen("127.0.0.1:0", "super-secret-token-1234567890abcdef")

	mux := http.NewServeMux()
	mux.HandleFunc("GET /api/health", srv.handleHealth)
	srv.registerDesktopRoutes(mux)
	handler := srv.wrapTCPHandler(mux)

	// 1. Unauthenticated /api/quick-notes must return 401.
	reqUnauth := httptest.NewRequest(http.MethodGet, "/api/quick-notes", nil)
	recUnauth := httptest.NewRecorder()
	handler.ServeHTTP(recUnauth, reqUnauth)
	if recUnauth.Code != http.StatusUnauthorized {
		t.Fatalf("expected 401 for unauthenticated /api/quick-notes, got %d", recUnauth.Code)
	}

	// 2. Opening "/" with ?token= sets HttpOnly aio_token cookie and serves static Web UI (or 503 if unbuilt).
	reqRoot := httptest.NewRequest(http.MethodGet, "/?token=super-secret-token-1234567890abcdef", nil)
	recRoot := httptest.NewRecorder()
	handler.ServeHTTP(recRoot, reqRoot)
	var authCookie *http.Cookie
	for _, c := range recRoot.Result().Cookies() {
		if c.Name == "aio_token" {
			authCookie = c
			break
		}
	}
	if authCookie == nil || !authCookie.HttpOnly || authCookie.Value != "super-secret-token-1234567890abcdef" {
		t.Fatalf("expected HttpOnly aio_token cookie to be set, got %#v", authCookie)
	}

	// 3. Subsequent PUT + GET /api/quick-notes using only the cookie succeeds and persists sorted notes.
	body := `{"items":[{"id":"n1","title":"Build","content":"make build-web","pinned":true,"updated_at":100},{"id":"n2","title":"Logs","content":"tail -f app.log","updated_at":200}],"scratchpad":"temp scratch"}`
	reqPut := httptest.NewRequest(http.MethodPut, "/api/quick-notes", strings.NewReader(body))
	reqPut.AddCookie(authCookie)
	recPut := httptest.NewRecorder()
	handler.ServeHTTP(recPut, reqPut)
	if recPut.Code != http.StatusOK {
		t.Fatalf("PUT /api/quick-notes failed: %d %s", recPut.Code, recPut.Body.String())
	}

	reqGet := httptest.NewRequest(http.MethodGet, "/api/quick-notes", nil)
	reqGet.AddCookie(authCookie)
	recGet := httptest.NewRecorder()
	handler.ServeHTTP(recGet, reqGet)
	if recGet.Code != http.StatusOK {
		t.Fatalf("GET /api/quick-notes failed: %d %s", recGet.Code, recGet.Body.String())
	}
	var got quickNotesPayload
	if err := json.NewDecoder(bytes.NewReader(recGet.Body.Bytes())).Decode(&got); err != nil {
		t.Fatalf("decode response: %v", err)
	}
	if len(got.Items) != 2 || got.Items[0].ID != "n1" || got.Scratchpad != "temp scratch" {
		t.Fatalf("unexpected quick notes payload: %+v", got)
	}
}
