package daemon

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"net/http"
	"os"
	"os/exec"
	"path/filepath"
	"slices"
	"sort"
	"strings"
	"sync"
	"time"

	"github.com/charmbracelet/x/ansi"
	"github.com/loucongV/all-in-one/internal/adapter"
)

type modelCatalog struct {
	Models   []string            `json:"models"`
	Labels   map[string]string   `json:"labels"`
	Efforts  map[string][]string `json:"efforts,omitempty"`
	Defaults map[string]string   `json:"default_efforts,omitempty"`
	Stale    bool                `json:"stale,omitempty"`
}

func (c *modelCatalog) add(id, label string) {
	id = strings.TrimSpace(id)
	if _, seen := c.Labels[id]; seen || id == "" {
		return
	}
	label = strings.TrimSpace(label)
	if label == "" {
		label = id
	}
	c.Models = append(c.Models, id)
	c.Labels[id] = label
}

type cachedModelCatalog struct {
	mu       sync.Mutex
	checked  time.Time
	catalog  modelCatalog
	err      error
	inFlight chan struct{}
}

const modelCatalogTTL = 5 * time.Minute
const modelCatalogRetry = 30 * time.Second

func (s *Server) handleAgentModels(w http.ResponseWriter, r *http.Request) {
	agent := strings.ToLower(r.PathValue("agent"))
	adp, err := s.registry.Get(agent)
	if err != nil {
		writeErr(w, http.StatusNotFound, err)
		return
	}
	catalog, err := s.agentModelCatalog(r.Context(), adp, r.URL.Query().Get("refresh") == "1")
	if err != nil {
		writeErr(w, http.StatusServiceUnavailable, err)
		return
	}
	writeJSON(w, http.StatusOK, catalog)
}

func (s *Server) validateModelEffort(ctx context.Context, agent, model, effort string) error {
	if effort == "" {
		return nil
	}
	adp, err := s.registry.Get(agent)
	if err != nil {
		return err
	}
	catalog, err := s.agentModelCatalog(ctx, adp, false)
	if err != nil {
		return err
	}
	if catalog.Stale && !slices.Contains(catalog.Efforts[model], effort) {
		catalog, err = s.agentModelCatalog(ctx, adp, true)
		if err != nil {
			return err
		}
	}
	if !slices.Contains(catalog.Efforts[model], effort) {
		return fmt.Errorf("模型 %s 不支持推理强度 %s", model, effort)
	}
	return nil
}

func (s *Server) agentModelCatalog(ctx context.Context, adp adapter.Adapter, waitForRefresh bool) (modelCatalog, error) {
	entry, _ := s.modelCatalogs.LoadOrStore(adp.Name(), &cachedModelCatalog{})
	cache := entry.(*cachedModelCatalog)
	cache.mu.Lock()
	ttl := modelCatalogTTL
	if cache.err != nil || len(cache.catalog.Models) == 0 {
		ttl = modelCatalogRetry
	}
	if time.Since(cache.checked) < ttl {
		catalog, err := cache.result()
		cache.mu.Unlock()
		return catalog, err
	}
	if cache.inFlight == nil {
		cache.inFlight = make(chan struct{})
		go s.refreshModelCatalog(adp, cache)
	}
	pending := cache.inFlight
	catalog := cache.catalog
	cache.mu.Unlock()
	if !waitForRefresh && len(catalog.Models) > 0 {
		catalog.Stale = true
		return catalog, nil
	}
	select {
	case <-pending:
		cache.mu.Lock()
		defer cache.mu.Unlock()
		return cache.result()
	case <-ctx.Done():
		return modelCatalog{}, ctx.Err()
	}
}

func (cache *cachedModelCatalog) result() (modelCatalog, error) {
	catalog := cache.catalog
	if cache.err != nil && len(catalog.Models) > 0 {
		catalog.Stale = true
		return catalog, nil
	}
	return catalog, cache.err
}

func (s *Server) refreshModelCatalog(adp adapter.Adapter, cache *cachedModelCatalog) {
	ctx, cancel := context.WithTimeout(context.Background(), 20*time.Second)
	defer cancel()
	catalog, err := s.readAgentModels(ctx, adp)
	cache.mu.Lock()
	defer cache.mu.Unlock()
	if err == nil {
		cache.catalog = catalog
	}
	cache.err = err
	cache.checked = time.Now()
	close(cache.inFlight)
	cache.inFlight = nil
}

func (s *Server) readAgentModels(ctx context.Context, adp adapter.Adapter) (modelCatalog, error) {
	catalog := modelCatalog{Models: []string{}, Labels: make(map[string]string), Efforts: make(map[string][]string), Defaults: make(map[string]string)}
	agent := adp.Name()
	bin, ok := adp.ResolveBinary()
	if !ok {
		return catalog, errors.New("未检测到该 Agent 的 CLI")
	}
	command := func(input string, args ...string) ([]byte, error) {
		cmd := exec.CommandContext(ctx, bin, args...)
		cmd.WaitDelay = time.Second
		cmd.Env = os.Environ()
		for _, override := range ProxyEnvOverridesForAgent(agent, s.store.Config().Proxy) {
			if key, unset := strings.CutPrefix(override, "-"); unset {
				// A blank value disables this proxy for the child process.
				override = key + "="
			}
			cmd.Env = append(cmd.Env, override)
		}
		cmd.Stdin = strings.NewReader(input)
		if agent == "agy" { // Some versions print the table to stderr.
			return cmd.CombinedOutput()
		}
		return cmd.Output()
	}

	var err error
	switch agent {
	case "codex":
		b, cmdErr := command("", "debug", "models")
		err = parseCodexCatalog(b, &catalog)
		if cmdErr != nil || err != nil {
			home := os.Getenv("CODEX_HOME")
			if home == "" {
				h, _ := os.UserHomeDir()
				home = filepath.Join(h, ".codex")
			}
			b, err = os.ReadFile(filepath.Join(home, "models_cache.json"))
			if err == nil {
				err = parseCodexCatalog(b, &catalog)
			}
		}
	case "agy", "cursor", "opencode":
		var b []byte
		b, err = command("", "models")
		if err == nil {
			for _, line := range strings.Split(ansi.Strip(string(b)), "\n") {
				line = strings.TrimSpace(line)
				var id, label string
				var valid bool
				switch agent {
				case "agy":
					id, label, valid = strings.Cut(line, "\t")
				case "cursor":
					id, label, valid = strings.Cut(line, " - ")
				case "opencode":
					id, valid = line, strings.Contains(line, "/")
				}
				if valid && len(strings.Fields(id)) == 1 {
					catalog.add(id, label)
				}
			}
		}
	case "kimi":
		var b []byte
		b, err = command("", "provider", "list", "--json")
		if err == nil {
			var data struct{ Models map[string]json.RawMessage }
			err = json.Unmarshal(b, &data)
			if err == nil && data.Models != nil {
				// Kimi accepts the configured alias as its --model argument.
				for alias := range data.Models {
					catalog.add(alias, alias)
				}
				sort.Strings(catalog.Models)
				return catalog, nil // An unconfigured installation has an empty catalog.
			}
		}
	case "claude":
		// The SDK initialize handshake returns the account's selector without a chat turn.
		const initRequest = `{"type":"control_request","request_id":"catalog","request":{"subtype":"initialize"}}`
		var b []byte
		b, err = command(initRequest+"\n", "-p", "--no-session-persistence", "--verbose", "--input-format", "stream-json", "--output-format", "stream-json")
		if err == nil {
			for _, line := range bytes.Split(b, []byte("\n")) {
				var msg struct {
					Response struct {
						RequestID string `json:"request_id"`
						Response  struct {
							Models []struct {
								Value, DisplayName    string
								SupportsEffort        bool
								SupportedEffortLevels []string
							}
						}
					}
				}
				if json.Unmarshal(line, &msg) == nil && msg.Response.RequestID == "catalog" {
					for _, m := range msg.Response.Response.Models {
						catalog.add(m.Value, m.DisplayName)
						if m.SupportsEffort && len(m.SupportedEffortLevels) > 0 {
							catalog.Efforts[m.Value] = m.SupportedEffortLevels
						}
					}
				}
			}
		}
	}
	if err != nil || len(catalog.Models) == 0 {
		// CLI output can contain account and provider credentials. Only return a status.
		return catalog, errors.New("暂时无法读取该 Agent 的模型列表")
	}
	return catalog, nil
}

func parseCodexCatalog(b []byte, catalog *modelCatalog) error {
	var data struct {
		Models []struct {
			Slug, Visibility string
			Default          string                    `json:"default_reasoning_level"`
			Levels           []struct{ Effort string } `json:"supported_reasoning_levels"`
			DisplayName      string                    `json:"display_name"`
		}
	}
	if err := json.Unmarshal(b, &data); err != nil {
		return err
	}
	for _, m := range data.Models {
		if m.Visibility != "hide" {
			catalog.add(m.Slug, m.DisplayName)
			for _, level := range m.Levels {
				if level.Effort != "" {
					catalog.Efforts[m.Slug] = append(catalog.Efforts[m.Slug], level.Effort)
				}
			}
			if slices.Contains(catalog.Efforts[m.Slug], m.Default) {
				catalog.Defaults[m.Slug] = m.Default
			}
		}
	}
	if len(catalog.Models) == 0 {
		return errors.New("empty Codex model catalog")
	}
	return nil
}
