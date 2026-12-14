package daemon

import (
	"context"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"testing"
	"time"

	"github.com/loucongV/all-in-one/internal/store"
)

type modelCatalogTestAdapter struct {
	mockShellAdapter
	path string
}

func (a *modelCatalogTestAdapter) ResolveBinary() (string, bool) { return a.path, true }

func TestNativeModelCatalogs(t *testing.T) {
	st, err := store.Open(t.TempDir())
	if err != nil {
		t.Fatal(err)
	}
	s := NewServer(st, nil, "", "")
	defer s.Shutdown()
	mux := http.NewServeMux()
	s.registerStructuredRoutes(mux)
	for _, tc := range []struct {
		agent, output, wantID, wantLabel string
	}{
		{"codex", `{"models":[{"slug":"hidden","visibility":"hide"},{"slug":"sol","display_name":"Sol","visibility":"list","default_reasoning_level":"low","supported_reasoning_levels":[{"effort":"low"},{"effort":"high"}]}]}`, "sol", "Sol"},
		{"agy", "Fetching models...\ngemini-high\tGemini (High)\ngemini-high\tGemini (High)", "gemini-high", "Gemini (High)"},
		{"cursor", "Available models\nauto - Auto (default)", "auto", "Auto (default)"},
		{"opencode", "provider/model", "provider/model", "provider/model"},
		{"kimi", `{"providers":{"p":{"key":"private-provider-detail"}},"models":{"alias":{"provider":"p"}}}`, "alias", "alias"},
		{"claude", `{"type":"control_response","response":{"request_id":"catalog","response":{"models":[{"value":"opus","displayName":"Configured Opus","supportsEffort":true,"supportedEffortLevels":["medium","high"]}]}}}`, "opus", "Configured Opus"},
	} {
		t.Run(tc.agent, func(t *testing.T) {
			path := filepath.Join(t.TempDir(), tc.agent)
			if err := os.WriteFile(path, []byte("#!/bin/sh\ncat <<'EOF_CATALOG'\n"+tc.output+"\nEOF_CATALOG\n"), 0700); err != nil {
				t.Fatal(err)
			}
			s.registry.Register(&modelCatalogTestAdapter{mockShellAdapter{name: tc.agent}, path})
			fetch := func() (int, modelCatalog) {
				rec := httptest.NewRecorder()
				mux.ServeHTTP(rec, httptest.NewRequest("GET", "/api/agents/"+tc.agent+"/models", nil))
				if strings.Contains(rec.Body.String(), "private-provider-detail") {
					t.Fatal("raw CLI output in catalog response")
				}
				var cat modelCatalog
				if err := json.Unmarshal(rec.Body.Bytes(), &cat); err != nil {
					t.Fatal(err)
				}
				return rec.Code, cat
			}
			status, got := fetch()
			if status != 200 || !slices.Equal(got.Models, []string{tc.wantID}) || got.Labels[tc.wantID] != tc.wantLabel || got.Stale {
				t.Fatalf("catalog: %d %#v", status, got)
			}
			if tc.agent == "codex" || tc.agent == "claude" {
				if err := s.validateModelEffort(context.Background(), tc.agent, tc.wantID, "high"); err != nil {
					t.Fatal(err)
				}
				if err := s.validateModelEffort(context.Background(), tc.agent, tc.wantID, "ultra"); err == nil {
					t.Fatal("accepted unsupported effort")
				}
			}
			if tc.agent == "agy" {
				if err := os.Remove(path); err != nil {
					t.Fatal(err)
				}
				entry, _ := s.modelCatalogs.Load(tc.agent)
				cache := entry.(*cachedModelCatalog)
				cache.mu.Lock()
				cache.checked = time.Time{}
				cache.mu.Unlock()
				if status, fallback := fetch(); status != 200 || !fallback.Stale || !slices.Equal(fallback.Models, got.Models) {
					t.Fatalf("lost last catalog after a temporary CLI failure: %d %#v", status, fallback)
				}
				if fallback, err := s.agentModelCatalog(context.Background(), &modelCatalogTestAdapter{mockShellAdapter{name: tc.agent}, path}, true); err != nil || !fallback.Stale {
					t.Fatalf("refresh lost fallback: %#v %v", fallback, err)
				}
			}
		})
	}
}

func TestAgentModelCatalogReturnsCachedModelsDuringRefresh(t *testing.T) {
	st, err := store.Open(t.TempDir())
	if err != nil {
		t.Fatal(err)
	}
	server := NewServer(st, nil, "", "")
	defer server.Shutdown()
	dir := t.TempDir()
	path := filepath.Join(dir, "agy")
	if err := os.WriteFile(path, []byte(`#!/bin/sh
cd "$(dirname "$0")" || exit 1
printf 'probe\n' >> calls
if [ -f pending ]; then
  touch started
  while [ -f pending ]; do sleep 0.02; done
  printf 'new\tUpdated\n'
else
  printf 'old\tCached\n'
fi
`), 0700); err != nil {
		t.Fatal(err)
	}
	agent := &modelCatalogTestAdapter{mockShellAdapter{name: "agy"}, path}
	if catalog, err := server.agentModelCatalog(context.Background(), agent, false); err != nil || !slices.Equal(catalog.Models, []string{"old"}) {
		t.Fatalf("initial catalog: %#v %v", catalog, err)
	}
	gate := filepath.Join(dir, "pending")
	if err := os.WriteFile(gate, nil, 0600); err != nil {
		t.Fatal(err)
	}
	defer os.Remove(gate)
	entry, _ := server.modelCatalogs.Load(agent.Name())
	cache := entry.(*cachedModelCatalog)
	cache.mu.Lock()
	cache.checked = time.Time{}
	cache.mu.Unlock()

	ctx, cancel := context.WithTimeout(context.Background(), 2*time.Second)
	defer cancel()
	for range 3 {
		catalog, err := server.agentModelCatalog(ctx, agent, false)
		if err != nil || !catalog.Stale || !slices.Equal(catalog.Models, []string{"old"}) {
			t.Fatalf("cached catalog while refresh is blocked: %#v %v", catalog, err)
		}
	}
	for {
		if _, err := os.Stat(filepath.Join(dir, "started")); err == nil {
			break
		}
		select {
		case <-ctx.Done():
			t.Fatal("refresh did not start")
		case <-time.After(10 * time.Millisecond):
		}
	}
	if err := os.Remove(gate); err != nil {
		t.Fatal(err)
	}
	catalog, err := server.agentModelCatalog(ctx, agent, true)
	if err != nil || catalog.Stale || !slices.Equal(catalog.Models, []string{"new"}) {
		t.Fatalf("refreshed catalog: %#v %v", catalog, err)
	}
	if calls, err := os.ReadFile(filepath.Join(dir, "calls")); err != nil || strings.Count(string(calls), "probe") != 2 {
		t.Fatalf("expected exactly one refresh, got %q %v", calls, err)
	}
}
