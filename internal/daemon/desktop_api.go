package daemon

import (
	"bufio"
	"context"
	"crypto/rand"
	"crypto/subtle"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"net"
	"net/http"
	"net/url"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"sort"
	"strconv"
	"strings"
	"time"

	"github.com/loucongV/all-in-one/internal/adapter"
	"github.com/loucongV/all-in-one/internal/fsapi"
	"github.com/loucongV/all-in-one/internal/gitops"
	"github.com/loucongV/all-in-one/internal/protocol"
	"github.com/loucongV/all-in-one/internal/webui"
)

// SetTCPListen enables an additional loopback HTTP/WebSocket listener for Desktop/Web
// clients and Remote SSH Gateway tunnels. If addr is non-empty and token is empty,
// Start auto-generates a cryptographically random bearer token.
func (s *Server) SetTCPListen(addr, token string) {
	s.tcpAddr = strings.TrimSpace(addr)
	s.tcpToken = strings.TrimSpace(token)
}

// SetPrintEndpoint controls whether Start writes a one-line JSON readiness marker
// (AIO_ENDPOINT_JSON={...}) to stdout after binding the TCP listener.
func (s *Server) SetPrintEndpoint(v bool) {
	s.printEndpoint = v
}

// TCPAddr returns the actual bound TCP address (e.g. "127.0.0.1:19876"), or "" if disabled.
func (s *Server) TCPAddr() string {
	s.tcpMu.RLock()
	defer s.tcpMu.RUnlock()
	return s.boundTCPAddr
}

// TCPToken returns the active bearer token for the TCP listener.
func (s *Server) TCPToken() string {
	s.tcpMu.RLock()
	defer s.tcpMu.RUnlock()
	return s.tcpToken
}

func (s *Server) registerDesktopRoutes(mux *http.ServeMux) {
	mux.HandleFunc("GET /api/terminals", s.handleListTerminals)
	mux.HandleFunc("POST /api/terminals", s.handleCreateTerminal)
	mux.HandleFunc("PATCH /api/terminals/{id}", s.handleRenameTerminal)
	mux.HandleFunc("DELETE /api/terminals/{id}", s.handleDeleteTerminal)
	mux.HandleFunc("GET /api/ssh/hosts", s.handleListSSHHosts)

	// Workspace File System API (Lightweight Editor Mode)
	mux.HandleFunc("GET /api/fs/dirs", s.handleFSDirs)
	mux.HandleFunc("GET /api/fs/tree", s.handleFSTree)
	mux.HandleFunc("GET /api/fs/file", s.handleFSReadFile)
	mux.HandleFunc("PUT /api/fs/file", s.handleFSWriteFile)
	mux.HandleFunc("POST /api/fs/ops", s.handleFSOps)
	mux.HandleFunc("GET /api/fs/search", s.handleFSSearch)

	// Workspace Git Operations API (Editor & Task Diff Review)
	mux.HandleFunc("GET /api/git/status", s.handleGitStatus)
	mux.HandleFunc("GET /api/git/file-diff", s.handleGitFileDiff)
	mux.HandleFunc("POST /api/git/stage", s.handleGitStage)
	mux.HandleFunc("POST /api/git/unstage", s.handleGitUnstage)
	mux.HandleFunc("POST /api/git/discard", s.handleGitDiscard)
	mux.HandleFunc("POST /api/git/commit", s.handleGitCommit)
	mux.HandleFunc("GET /api/git/branches", s.handleGitBranches)

	s.registerEcosystemRoutes(mux)
	s.registerIDERoutes(mux)
	s.registerTerminalEnhancementRoutes(mux)
	s.registerPipelineRoutes(mux)
	s.registerRoomRoutes(mux)
	mux.HandleFunc("GET /api/quick-notes", s.handleGetQuickNotes)
	mux.HandleFunc("PUT /api/quick-notes", s.handleSaveQuickNotes)

	// Serve embedded AIO Web Cockpit SPA on "/" (static assets + SPA fallback).
	mux.Handle("/", webui.Handler())
}

func (s *Server) startTCPListener(mux http.Handler) error {
	if s.tcpAddr == "" {
		return nil
	}
	if s.tcpToken == "" {
		s.tcpToken = s.loadOrCreateStableToken()
	}
	ln, err := net.Listen("tcp", s.tcpAddr)
	if err != nil && s.tcpAddr == "127.0.0.1:18900" {
		// Preferred stable PWA port occupied; gracefully fall back to an ephemeral loopback port.
		ln, err = net.Listen("tcp", "127.0.0.1:0")
	}
	if err != nil {
		return fmt.Errorf("listen tcp %s: %w", s.tcpAddr, err)
	}
	actualAddr := ln.Addr().String()
	s.tcpMu.Lock()
	s.tcpListener = ln
	s.boundTCPAddr = actualAddr
	s.tcpHTTPSrv = &http.Server{Handler: s.wrapTCPHandler(mux)}
	s.tcpMu.Unlock()

	s.writeDesktopEndpointFile(actualAddr, s.tcpToken)
	if s.printEndpoint {
		if raw, err := json.Marshal(protocol.DesktopEndpointInfo{
			URL:       "http://" + actualAddr,
			Token:     s.tcpToken,
			PID:       os.Getpid(),
			StartedAt: time.Now(),
		}); err == nil {
			fmt.Printf("AIO_ENDPOINT_JSON=%s\n", raw)
		}
	}

	go func() {
		_ = s.tcpHTTPSrv.Serve(ln)
	}()
	return nil
}

func (s *Server) shutdownTCPListener() {
	s.tcpMu.Lock()
	srv := s.tcpHTTPSrv
	ln := s.tcpListener
	endpointPath := s.desktopEndpointPath
	s.tcpMu.Unlock()

	if srv != nil {
		ctx, cancel := context.WithTimeout(context.Background(), 2*time.Second)
		defer cancel()
		_ = srv.Shutdown(ctx)
	}
	if ln != nil {
		_ = ln.Close()
	}
	if endpointPath != "" {
		// Remove endpoint discovery file only if it still belongs to our PID.
		if raw, err := os.ReadFile(endpointPath); err == nil {
			var info protocol.DesktopEndpointInfo
			if json.Unmarshal(raw, &info) == nil && info.PID == os.Getpid() {
				_ = os.Remove(endpointPath)
			}
		}
	}
}

func (s *Server) loadOrCreateStableToken() string {
	home := s.store.HomeDir()
	if home != "" {
		tokPath := filepath.Join(home, "web-token")
		if raw, err := os.ReadFile(tokPath); err == nil {
			if tok := strings.TrimSpace(string(raw)); len(tok) >= 32 {
				return tok
			}
		}
		var b [24]byte
		if _, err := rand.Read(b[:]); err == nil {
			tok := hex.EncodeToString(b[:])
			_ = os.WriteFile(tokPath, []byte(tok+"\n"), 0o600)
			return tok
		}
	}
	var b [24]byte
	if _, err := rand.Read(b[:]); err == nil {
		return hex.EncodeToString(b[:])
	}
	return ""
}

func (s *Server) writeDesktopEndpointFile(addr, token string) {
	home := s.store.HomeDir()
	if home == "" {
		return
	}
	path := filepath.Join(home, "desktop-endpoint.json")
	info := protocol.DesktopEndpointInfo{
		URL:       "http://" + addr,
		Token:     token,
		PID:       os.Getpid(),
		StartedAt: time.Now(),
	}
	data, err := json.MarshalIndent(info, "", "  ")
	if err != nil {
		return
	}
	if err := os.WriteFile(path, data, 0o600); err == nil {
		s.tcpMu.Lock()
		s.desktopEndpointPath = path
		s.tcpMu.Unlock()
	}
}

func (s *Server) wrapTCPHandler(next http.Handler) http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		origin := r.Header.Get("Origin")
		if origin != "" && isAllowedDesktopOrigin(origin) {
			w.Header().Set("Access-Control-Allow-Origin", origin)
			w.Header().Set("Vary", "Origin")
			w.Header().Set("Access-Control-Allow-Headers", "Authorization, Content-Type")
			w.Header().Set("Access-Control-Allow-Methods", "GET, POST, PUT, PATCH, DELETE, OPTIONS")
		}
		if r.Method == http.MethodOptions {
			w.WriteHeader(http.StatusNoContent)
			return
		}
		// Keep /api/health open on loopback for readiness probes, let /ide/* pass through
		// (openvscode-server enforces the same daemon token via --connection-token), and
		// serve the embedded Web UI static shell without auth while keeping every /api/*
		// and /ws/* endpoint strictly token-protected.
		isProtectedPath := (strings.HasPrefix(r.URL.Path, "/api/") && r.URL.Path != "/api/health") ||
			strings.HasPrefix(r.URL.Path, "/ws/")
		if !isProtectedPath && s.tcpToken != "" {
			if tok := strings.TrimSpace(r.URL.Query().Get("token")); len(tok) == len(s.tcpToken) &&
				subtle.ConstantTimeCompare([]byte(tok), []byte(s.tcpToken)) == 1 {
				http.SetCookie(w, &http.Cookie{
					Name:     "aio_token",
					Value:    s.tcpToken,
					Path:     "/",
					HttpOnly: true,
					SameSite: http.SameSiteLaxMode,
				})
			}
		}
		if isProtectedPath && s.tcpToken != "" {
			if !s.validTCPAuth(r) {
				writeErr(w, http.StatusUnauthorized, errors.New("unauthorized: missing or invalid bearer token"))
				return
			}
		}
		next.ServeHTTP(w, r)
	})
}

func (s *Server) validTCPAuth(r *http.Request) bool {
	expected := s.tcpToken
	if expected == "" {
		return true
	}
	candidate := ""
	if auth := strings.TrimSpace(r.Header.Get("Authorization")); strings.HasPrefix(strings.ToLower(auth), "bearer ") {
		candidate = strings.TrimSpace(auth[7:])
	}
	if candidate == "" {
		candidate = strings.TrimSpace(r.URL.Query().Get("token"))
	}
	if candidate == "" {
		if c, err := r.Cookie("aio_token"); err == nil {
			candidate = strings.TrimSpace(c.Value)
		}
	}
	if len(candidate) != len(expected) {
		return false
	}
	return subtle.ConstantTimeCompare([]byte(candidate), []byte(expected)) == 1
}

func isAllowedDesktopOrigin(origin string) bool {
	if origin == "null" || strings.HasPrefix(origin, "file://") || strings.HasPrefix(origin, "app://") {
		return true
	}
	u, err := url.Parse(origin)
	if err != nil {
		return false
	}
	host := strings.ToLower(u.Hostname())
	return host == "localhost" || host == "127.0.0.1" || host == "::1"
}

// --- Standalone Persistent Terminals (iTerm2-style Terminal Mode) ---

func (s *Server) handleListTerminals(w http.ResponseWriter, r *http.Request) {
	s.termMu.Lock()
	list := make([]protocol.TerminalSession, 0, len(s.terminals))
	for id, meta := range s.terminals {
		sess, ok := s.pty.Get(id)
		meta.Alive = ok && !sess.IsClosed()
		list = append(list, *meta)
	}
	s.termMu.Unlock()

	sort.Slice(list, func(i, j int) bool {
		return list[i].CreatedAt.Before(list[j].CreatedAt)
	})
	writeJSON(w, http.StatusOK, map[string]any{
		"terminals": list,
	})
}

// buildPlainShellSpec launches a fast, clean standard shell without heavy Oh-My-Zsh/Powerlevel10k plugins
// so browser terminals open instantaneously, type with zero lag, and render zero broken NerdFont boxes.
func buildPlainShellSpec(dir, reqShell string, extraEnv []string) (adapter.CommandSpec, string) {
	shBin := strings.TrimSpace(reqShell)
	var args []string
	if shBin == "" {
		if runtime.GOOS == "windows" {
			if p, err := exec.LookPath("pwsh.exe"); err == nil {
				shBin = p
				args = []string{"-NoLogo", "-NoProfile"}
			} else if p, err := exec.LookPath("powershell.exe"); err == nil {
				shBin = p
				args = []string{"-NoLogo", "-NoProfile"}
			} else {
				shBin = "cmd.exe"
			}
		} else {
			if p, err := exec.LookPath("bash"); err == nil {
				shBin = p
				args = []string{"--noprofile", "--norc"}
			} else {
				shBin = "/bin/sh"
			}
		}
	}
	env := append([]string{}, extraEnv...)
	if runtime.GOOS != "windows" {
		env = append(env,
			"TERM=xterm-256color",
			"COLORTERM=truecolor",
			"CLICOLOR=1",
			`PS1=\[\e[1;34m\]\w\[\e[0m\] \$ `,
		)
	}
	return adapter.CommandSpec{
		Binary: shBin,
		Args:   args,
		Dir:    dir,
		Env:    env,
	}, filepath.Base(shBin)
}

func (s *Server) handleCreateTerminal(w http.ResponseWriter, r *http.Request) {
	var req protocol.CreateTerminalRequest
	if r.Body != nil {
		_ = json.NewDecoder(r.Body).Decode(&req)
	}
	if req.Cols > 0 && req.Rows > 0 {
		s.pty.SetDefaultSize(req.Cols, req.Rows)
	}

	dir := cleanAbs(req.Dir)
	if dir == "" {
		dir, _ = os.UserHomeDir()
	}
	if fi, err := os.Stat(dir); err != nil || !fi.IsDir() {
		writeErr(w, http.StatusBadRequest, fmt.Errorf("working directory not found: %s", dir))
		return
	}

	var spec adapter.CommandSpec
	var shellLabel, defaultTitle string
	sshHost := strings.TrimSpace(req.SSHHost)
	if sshHost != "" {
		sshBin, err := exec.LookPath("ssh")
		if err != nil {
			writeErr(w, http.StatusBadRequest, errors.New("ssh binary not found in PATH"))
			return
		}
		spec = adapter.CommandSpec{
			Binary: sshBin,
			Args:   []string{sshHost},
			Dir:    dir,
			Env:    ProxyEnvOverridesForAgent("", s.store.Config().Proxy),
		}
		shellLabel = "ssh"
		defaultTitle = "ssh " + sshHost
	} else {
		spec, shellLabel = buildPlainShellSpec(dir, req.Shell, ProxyEnvOverridesForAgent("", s.store.Config().Proxy))
		defaultTitle = filepath.Base(dir)
		if defaultTitle == "" || defaultTitle == "." || defaultTitle == string(os.PathSeparator) {
			defaultTitle = shellLabel
		}
	}

	title := strings.TrimSpace(req.Title)
	if title == "" {
		title = defaultTitle
	}

	var idBytes [4]byte
	_, _ = rand.Read(idBytes[:])
	termID := "term-" + hex.EncodeToString(idBytes[:])

	sess, err := s.pty.Start(termID, spec)
	if err != nil {
		writeErr(w, http.StatusInternalServerError, fmt.Errorf("start terminal: %w", err))
		return
	}
	if req.Cols > 0 && req.Rows > 0 {
		_ = sess.Resize(req.Cols, req.Rows)
	}

	meta := &protocol.TerminalSession{
		ID:        termID,
		ContextID: strings.TrimSpace(req.ContextID),
		Title:     title,
		Dir:       dir,
		Shell:     shellLabel,
		SSHHost:   sshHost,
		Alive:     true,
		Cols:      req.Cols,
		Rows:      req.Rows,
		CreatedAt: time.Now(),
	}
	s.termMu.Lock()
	s.terminals[termID] = meta
	s.termMu.Unlock()
	s.saveTerminalsMeta()

	go func(id string, done <-chan struct{}) {
		<-done
		s.termMu.Lock()
		if m, ok := s.terminals[id]; ok {
			m.Alive = false
		}
		s.termMu.Unlock()
		s.saveTerminalsMeta()
		s.broadcast(protocol.DaemonEvent{Type: "terminals_changed", RunID: id, At: time.Now()})
	}(termID, sess.Done())

	s.broadcast(protocol.DaemonEvent{Type: "terminals_changed", RunID: termID, At: time.Now()})
	writeJSON(w, http.StatusCreated, meta)
}

func (s *Server) handleRenameTerminal(w http.ResponseWriter, r *http.Request) {
	id := r.PathValue("id")
	var req protocol.RenameTerminalRequest
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	title := strings.TrimSpace(req.Title)
	if title == "" {
		writeErr(w, http.StatusBadRequest, errors.New("title is required"))
		return
	}
	s.termMu.Lock()
	meta, ok := s.terminals[id]
	if ok {
		meta.Title = title
	}
	s.termMu.Unlock()
	if !ok {
		writeErr(w, http.StatusNotFound, errors.New("terminal not found"))
		return
	}
	s.saveTerminalsMeta()
	s.broadcast(protocol.DaemonEvent{Type: "terminals_changed", RunID: id, At: time.Now()})
	writeJSON(w, http.StatusOK, meta)
}

func (s *Server) handleDeleteTerminal(w http.ResponseWriter, r *http.Request) {
	id := r.PathValue("id")
	s.termMu.Lock()
	_, ok := s.terminals[id]
	delete(s.terminals, id)
	s.termMu.Unlock()

	if sess, exists := s.pty.Get(id); exists {
		_ = sess.Stop()
	} else if !ok {
		writeErr(w, http.StatusNotFound, errors.New("terminal not found"))
		return
	}
	s.saveTerminalsMeta()
	s.broadcast(protocol.DaemonEvent{Type: "terminals_changed", RunID: id, At: time.Now()})
	writeJSON(w, http.StatusOK, map[string]any{"ok": true, "id": id})
}

// --- SSH Config Discovery (~/.ssh/config + Includes) ---

func (s *Server) handleListSSHHosts(w http.ResponseWriter, r *http.Request) {
	home, err := os.UserHomeDir()
	if err != nil || home == "" {
		writeJSON(w, http.StatusOK, map[string]any{"hosts": []protocol.SSHHostConfig{}})
		return
	}
	hosts := parseSSHConfigFile(filepath.Join(home, ".ssh", "config"), filepath.Join(home, ".ssh"), map[string]bool{})
	writeJSON(w, http.StatusOK, map[string]any{"hosts": hosts})
}

func parseSSHConfigFile(path, sshDir string, visited map[string]bool) []protocol.SSHHostConfig {
	abs, err := filepath.Abs(path)
	if err != nil || visited[abs] {
		return nil
	}
	visited[abs] = true

	f, err := os.Open(abs)
	if err != nil {
		return nil
	}
	defer f.Close()

	var hosts []protocol.SSHHostConfig
	var activeIdx []int

	scanner := bufio.NewScanner(f)
	for scanner.Scan() {
		line := strings.TrimSpace(scanner.Text())
		if line == "" || strings.HasPrefix(line, "#") {
			continue
		}
		// Strip inline comments outside quotes.
		if idx := strings.Index(line, " #"); idx >= 0 {
			line = strings.TrimSpace(line[:idx])
		}
		key, val := splitSSHDirective(line)
		if key == "" || val == "" {
			continue
		}
		switch strings.ToLower(key) {
		case "include":
			for _, pat := range strings.Fields(val) {
				if strings.HasPrefix(pat, "~/") {
					if home, err := os.UserHomeDir(); err == nil {
						pat = filepath.Join(home, pat[2:])
					}
				} else if !filepath.IsAbs(pat) {
					pat = filepath.Join(sshDir, pat)
				}
				matches, _ := filepath.Glob(pat)
				sort.Strings(matches)
				for _, m := range matches {
					hosts = append(hosts, parseSSHConfigFile(m, sshDir, visited)...)
				}
			}
		case "host":
			activeIdx = activeIdx[:0]
			for _, alias := range strings.Fields(val) {
				if strings.ContainsAny(alias, "*?!") {
					continue
				}
				hosts = append(hosts, protocol.SSHHostConfig{Alias: alias})
				activeIdx = append(activeIdx, len(hosts)-1)
			}
		case "hostname":
			for _, idx := range activeIdx {
				if hosts[idx].HostName == "" {
					hosts[idx].HostName = val
				}
			}
		case "user":
			for _, idx := range activeIdx {
				if hosts[idx].User == "" {
					hosts[idx].User = val
				}
			}
		case "port":
			for _, idx := range activeIdx {
				if hosts[idx].Port == "" {
					hosts[idx].Port = val
				}
			}
		case "identityfile":
			for _, idx := range activeIdx {
				if hosts[idx].IdentityFile == "" {
					hosts[idx].IdentityFile = val
				}
			}
		case "proxyjump":
			for _, idx := range activeIdx {
				if hosts[idx].ProxyJump == "" {
					hosts[idx].ProxyJump = val
				}
			}
		}
	}

	// Deduplicate by alias preserving first occurrence.
	seen := make(map[string]bool, len(hosts))
	dedup := make([]protocol.SSHHostConfig, 0, len(hosts))
	for _, h := range hosts {
		if seen[h.Alias] {
			continue
		}
		seen[h.Alias] = true
		dedup = append(dedup, h)
	}
	return dedup
}

func splitSSHDirective(line string) (string, string) {
	for i := 0; i < len(line); i++ {
		if line[i] == ' ' || line[i] == '\t' || line[i] == '=' {
			k := strings.TrimSpace(line[:i])
			v := strings.TrimSpace(strings.TrimLeft(line[i:], " \t="))
			return k, strings.Trim(v, `"`)
		}
	}
	return "", ""
}

// --- Workspace Filesystem Handlers ---

type dirListEntry struct {
	Name      string `json:"name"`
	Path      string `json:"path"`
	IsGitRepo bool   `json:"is_git_repo,omitempty"`
}

func (s *Server) handleFSDirs(w http.ResponseWriter, r *http.Request) {
	home, _ := os.UserHomeDir()
	raw := strings.TrimSpace(r.URL.Query().Get("path"))
	showHidden := r.URL.Query().Get("hidden") == "1"

	if raw == "" || raw == "~" {
		// Default to parent of most recent project, or ~/project if it exists, else $HOME.
		if raw == "" {
			if projs := s.store.Snapshot(nil).Projects; len(projs) > 0 && projs[0].RepoPath != "" {
				cand := filepath.Dir(projs[0].RepoPath)
				if info, err := os.Stat(cand); err == nil && info.IsDir() {
					raw = cand
				}
			}
			if raw == "" && home != "" {
				for _, sub := range []string{"project", "projects", "workspace", "code"} {
					cand := filepath.Join(home, sub)
					if info, err := os.Stat(cand); err == nil && info.IsDir() {
						raw = cand
						break
					}
				}
			}
		}
		if raw == "" || raw == "~" {
			raw = home
		}
	} else if strings.HasPrefix(raw, "~/") && home != "" {
		raw = filepath.Join(home, raw[2:])
	}

	abs, err := filepath.Abs(raw)
	if err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	info, err := os.Stat(abs)
	if err != nil || !info.IsDir() {
		writeErr(w, http.StatusBadRequest, fmt.Errorf("目录不存在：%s", abs))
		return
	}

	entries, err := os.ReadDir(abs)
	if err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}

	dirs := make([]dirListEntry, 0, len(entries))
	for _, e := range entries {
		name := e.Name()
		if !showHidden && strings.HasPrefix(name, ".") {
			continue
		}
		isDir := e.IsDir()
		if !isDir && e.Type()&os.ModeSymlink != 0 {
			if st, err := os.Stat(filepath.Join(abs, name)); err == nil && st.IsDir() {
				isDir = true
			}
		}
		if !isDir {
			continue
		}
		full := filepath.Join(abs, name)
		_, gitErr := os.Stat(filepath.Join(full, ".git"))
		dirs = append(dirs, dirListEntry{
			Name:      name,
			Path:      full,
			IsGitRepo: gitErr == nil,
		})
	}
	sort.Slice(dirs, func(i, j int) bool {
		return strings.ToLower(dirs[i].Name) < strings.ToLower(dirs[j].Name)
	})

	parent := filepath.Dir(abs)
	if parent == abs {
		parent = ""
	}
	_, selfGitErr := os.Stat(filepath.Join(abs, ".git"))
	writeJSON(w, http.StatusOK, map[string]any{
		"path":        abs,
		"parent":      parent,
		"home":        home,
		"is_git_repo": selfGitErr == nil,
		"dirs":        dirs,
	})
}

func (s *Server) handleFSTree(w http.ResponseWriter, r *http.Request) {
	root := r.URL.Query().Get("root")
	rel := r.URL.Query().Get("path")
	depth, _ := strconv.Atoi(r.URL.Query().Get("depth"))
	if depth <= 0 {
		depth = 1
	}
	showHidden := r.URL.Query().Get("hidden") == "1"
	entries, err := fsapi.ListTree(root, rel, depth, showHidden)
	if err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{"entries": entries})
}

func (s *Server) handleFSReadFile(w http.ResponseWriter, r *http.Request) {
	root := r.URL.Query().Get("root")
	rel := r.URL.Query().Get("path")
	file, err := fsapi.ReadFile(root, rel)
	if err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	writeJSON(w, http.StatusOK, file)
}

func (s *Server) handleFSWriteFile(w http.ResponseWriter, r *http.Request) {
	var req struct {
		Root    string `json:"root"`
		Path    string `json:"path"`
		Content string `json:"content"`
	}
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	if err := fsapi.WriteFile(req.Root, req.Path, req.Content); err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{"ok": true, "path": req.Path})
}

func (s *Server) handleFSOps(w http.ResponseWriter, r *http.Request) {
	var req struct {
		Root    string `json:"root"`
		Op      string `json:"op"`
		Path    string `json:"path"`
		NewPath string `json:"new_path"`
	}
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	if err := fsapi.ApplyOp(req.Root, req.Op, req.Path, req.NewPath); err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{"ok": true})
}

func (s *Server) handleFSSearch(w http.ResponseWriter, r *http.Request) {
	root := r.URL.Query().Get("root")
	q := r.URL.Query().Get("q")
	matches, err := fsapi.Search(root, q)
	if err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{"matches": matches})
}

// --- Workspace Git Handlers ---

func (s *Server) handleGitStatus(w http.ResponseWriter, r *http.Request) {
	root := r.URL.Query().Get("root")
	st, err := gitops.Status(root)
	if err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	writeJSON(w, http.StatusOK, st)
}

func (s *Server) handleGitFileDiff(w http.ResponseWriter, r *http.Request) {
	root := r.URL.Query().Get("root")
	rel := r.URL.Query().Get("path")
	staged := r.URL.Query().Get("staged") == "1"
	diff, err := gitops.FileDiff(root, rel, staged)
	if err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	writeJSON(w, http.StatusOK, diff)
}

func (s *Server) handleGitStage(w http.ResponseWriter, r *http.Request) {
	var req struct {
		Root    string   `json:"root"`
		Paths   []string `json:"paths"`
		RepoRel string   `json:"repo_rel"`
	}
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	if err := gitops.Stage(req.Root, req.Paths, req.RepoRel); err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{"ok": true})
}

func (s *Server) handleGitUnstage(w http.ResponseWriter, r *http.Request) {
	var req struct {
		Root    string   `json:"root"`
		Paths   []string `json:"paths"`
		RepoRel string   `json:"repo_rel"`
	}
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	if err := gitops.Unstage(req.Root, req.Paths, req.RepoRel); err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{"ok": true})
}

func (s *Server) handleGitDiscard(w http.ResponseWriter, r *http.Request) {
	var req struct {
		Root string `json:"root"`
		Path string `json:"path"`
	}
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	if err := gitops.Discard(req.Root, req.Path); err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{"ok": true})
}

func (s *Server) handleGitCommit(w http.ResponseWriter, r *http.Request) {
	var req struct {
		Root    string `json:"root"`
		Message string `json:"message"`
		RepoRel string `json:"repo_rel"`
	}
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	out, err := gitops.Commit(req.Root, req.Message, req.RepoRel)
	if err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{"ok": true, "output": out})
}

func (s *Server) handleGitBranches(w http.ResponseWriter, r *http.Request) {
	root := r.URL.Query().Get("root")
	repoRel := r.URL.Query().Get("repo_rel")
	list, err := gitops.Branches(root, repoRel)
	if err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{"branches": list})
}
