package daemon

import (
	"encoding/json"
	"fmt"
	"net/http"
	"net/url"
	"strings"

	"github.com/loucongV/all-in-one/internal/ide"
	"github.com/loucongV/all-in-one/internal/protocol"
)

func (s *Server) registerIDERoutes(mux *http.ServeMux) {
	mux.HandleFunc("GET /api/ide/status", s.handleIDEStatus)
	mux.HandleFunc("GET /api/ide/open-url", s.handleIDEOpenURL)
	mux.HandleFunc("POST /api/ide/install", s.handleIDEInstall)
	mux.HandleFunc("DELETE /api/ide/install", s.handleIDEUninstall)
	mux.HandleFunc("POST /api/ide/start", s.handleIDEStart)
	mux.HandleFunc("POST /api/ide/stop", s.handleIDEStop)
	mux.HandleFunc("POST /api/ide/extensions/install", s.handleIDEInstallExtensions)

	// Reverse proxy HTTP & WebSocket traffic to the managed loopback openvscode-server.
	mux.HandleFunc(ide.BasePath, s.handleIDEProxy)
	mux.HandleFunc(ide.BasePath+"/", s.handleIDEProxy)
}

func (s *Server) handleIDEOpenURL(w http.ResponseWriter, r *http.Request) {
	folder := strings.TrimSpace(r.URL.Query().Get("folder"))
	theme := strings.TrimSpace(r.URL.Query().Get("theme"))
	if theme == "" {
		theme = "linear"
	}
	st := s.ideMgr.Status()
	info := protocol.OpenIDEInfo{
		Supported:    st.Supported,
		Installed:    st.Installed,
		Installing:   st.Installing,
		InstallStage: st.InstallStage,
		InstallPct:   st.InstallPct,
		Running:      st.Running,
		Starting:     st.Starting,
		Version:      st.Version,
		Folder:       folder,
		LastError:    st.LastError,
	}
	if tcpAddr := s.TCPAddr(); tcpAddr != "" {
		q := url.Values{}
		if tok := s.TCPToken(); tok != "" {
			q.Set("tkn", tok)
		}
		if folder != "" {
			q.Set("folder", folder)
		}
		q.Set("aio_theme", theme)
		info.URL = fmt.Sprintf("http://%s%s/?%s", tcpAddr, ide.BasePath, q.Encode())
		if idx := strings.LastIndex(tcpAddr, ":"); idx > 0 {
			port := tcpAddr[idx+1:]
			info.SSHForwardCmd = fmt.Sprintf("ssh -N -L %s:127.0.0.1:%s <your-ssh-host>", port, port)
		}
	}
	writeJSON(w, http.StatusOK, info)
}

func (s *Server) handleIDEStatus(w http.ResponseWriter, r *http.Request) {
	writeJSON(w, http.StatusOK, map[string]any{
		"status":  s.ideMgr.Status(),
		"presets": s.ideMgr.Presets(),
	})
}

func (s *Server) handleIDEInstall(w http.ResponseWriter, r *http.Request) {
	var req struct {
		AutoStart *bool `json:"auto_start"`
	}
	_ = json.NewDecoder(r.Body).Decode(&req)
	autoStart := true
	if req.AutoStart != nil {
		autoStart = *req.AutoStart
	}
	if err := s.ideMgr.InstallAsync(autoStart, s.TCPToken()); err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	writeJSON(w, http.StatusAccepted, map[string]any{
		"started": true,
		"status":  s.ideMgr.Status(),
	})
}

func (s *Server) handleIDEUninstall(w http.ResponseWriter, r *http.Request) {
	if err := s.ideMgr.Uninstall(); err != nil {
		writeErr(w, http.StatusInternalServerError, err)
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{
		"uninstalled": true,
		"status":      s.ideMgr.Status(),
	})
}

func (s *Server) handleIDEStart(w http.ResponseWriter, r *http.Request) {
	if err := s.ideMgr.EnsureStarted(s.TCPToken()); err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{
		"status": s.ideMgr.Status(),
	})
}

func (s *Server) handleIDEStop(w http.ResponseWriter, r *http.Request) {
	s.ideMgr.Stop()
	writeJSON(w, http.StatusOK, map[string]any{
		"status": s.ideMgr.Status(),
	})
}

func (s *Server) handleIDEInstallExtensions(w http.ResponseWriter, r *http.Request) {
	var req struct {
		Extensions []string `json:"extensions"`
	}
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	if err := s.ideMgr.InstallExtensionsAsync(req.Extensions); err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	writeJSON(w, http.StatusAccepted, map[string]any{
		"started": true,
		"status":  s.ideMgr.Status(),
		"presets": s.ideMgr.Presets(),
	})
}

func (s *Server) handleIDEProxy(w http.ResponseWriter, r *http.Request) {
	if r.URL.Path == ide.BasePath {
		target := ide.BasePath + "/"
		if r.URL.RawQuery != "" {
			target += "?" + r.URL.RawQuery
		}
		http.Redirect(w, r, target, http.StatusTemporaryRedirect)
		return
	}
	s.ideMgr.ServeProxy(w, r)
}
