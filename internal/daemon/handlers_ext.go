package daemon

import (
	"encoding/json"
	"errors"
	"fmt"
	"net/http"
	"os"
	"strings"
	"time"

	"github.com/loucongV/all-in-one/internal/adapter"
	"github.com/loucongV/all-in-one/internal/protocol"
)

func (s *Server) handleGetProxyConfig(w http.ResponseWriter, r *http.Request) {
	writeJSON(w, http.StatusOK, s.store.Config().Proxy)
}

func (s *Server) handleUpdateProxyConfig(w http.ResponseWriter, r *http.Request) {
	var req protocol.ProxyConfig
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	saved, err := s.store.UpdateProxyConfig(req)
	if err != nil {
		writeErr(w, http.StatusInternalServerError, err)
		return
	}
	s.applyConfiguredProxy(saved)
	s.broadcast(protocol.DaemonEvent{Type: "state_changed", At: time.Now()})
	writeJSON(w, http.StatusOK, saved)
}

func (s *Server) applyConfiguredProxy(cfg protocol.ProxyConfig) {
	switch cfg.Mode {
	case protocol.ProxyModeManual:
		raw := map[string]string{
			"HTTP_PROXY":  cfg.HTTPProxy,
			"HTTPS_PROXY": cfg.HTTPSProxy,
			"ALL_PROXY":   cfg.AllProxy,
			"NO_PROXY":    cfg.NoProxy,
		}
		if strings.TrimSpace(raw["HTTPS_PROXY"]) == "" && strings.TrimSpace(raw["HTTP_PROXY"]) != "" {
			raw["HTTPS_PROXY"] = raw["HTTP_PROXY"]
		}
		if norm := ApplyProxyEnv(raw); len(norm) > 0 {
			SaveProxyEnv(s.store.HomeDir(), norm)
		}
	case protocol.ProxyModeDirect:
		// Keep daemon env untouched or rely on per-process unset overrides; no dead cache write.
	}
}

func (s *Server) handleSetAgentBinary(w http.ResponseWriter, r *http.Request) {
	var req protocol.SetAgentBinaryRequest
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	name := strings.TrimSpace(req.Name)
	if name == "" {
		writeErr(w, http.StatusBadRequest, errors.New("tool name is required"))
		return
	}
	if _, err := s.registry.Get(name); err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	binPath := strings.TrimSpace(req.Path)
	if binPath != "" {
		// Validate path exists before persisting so typos are caught immediately.
		expanded := binPath
		if strings.HasPrefix(expanded, "~/") {
			if home, err := os.UserHomeDir(); err == nil {
				expanded = home + expanded[1:]
			}
		}
		fi, err := os.Stat(expanded)
		if err != nil {
			writeErr(w, http.StatusBadRequest, fmt.Errorf("路径不存在: %s", binPath))
			return
		}
		if !fi.IsDir() && fi.Mode()&0o111 == 0 {
			writeErr(w, http.StatusBadRequest, fmt.Errorf("文件没有可执行权限: %s", binPath))
			return
		}
	}
	if err := s.store.SetAgentBinary(name, binPath); err != nil {
		writeErr(w, http.StatusInternalServerError, err)
		return
	}
	adapter.SetBinaryOverride(name, binPath)
	s.broadcast(protocol.DaemonEvent{Type: "state_changed", At: time.Now()})
	writeJSON(w, http.StatusOK, map[string]any{
		"ok":     true,
		"agents": s.registry.ListInfo(),
	})
}

func wantsCleanSession(r *http.Request) bool {
	v := strings.ToLower(strings.TrimSpace(r.URL.Query().Get("clean_session")))
	return v == "1" || v == "true" || v == "yes"
}

// prepareRunCommandSpec wraps a CommandSpec with per-agent proxy env overrides.
func (s *Server) prepareRunCommandSpec(agentName string, spec adapter.CommandSpec) adapter.CommandSpec {
	if proxyEnv := ProxyEnvOverridesForAgent(agentName, s.store.Config().Proxy); len(proxyEnv) > 0 {
		spec.Env = append(spec.Env, proxyEnv...)
	}
	return spec
}
