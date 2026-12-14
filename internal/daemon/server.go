package daemon

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"net"
	"net/http"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"sync/atomic"
	"time"

	"github.com/charmbracelet/x/ansi"
	"github.com/gorilla/websocket"
	"github.com/loucongV/all-in-one/internal/adapter"
	"github.com/loucongV/all-in-one/internal/agentproto"
	"github.com/loucongV/all-in-one/internal/ide"
	"github.com/loucongV/all-in-one/internal/lsp"
	"github.com/loucongV/all-in-one/internal/memory"
	"github.com/loucongV/all-in-one/internal/mobile"
	"github.com/loucongV/all-in-one/internal/protocol"
	"github.com/loucongV/all-in-one/internal/ptymgr"
	"github.com/loucongV/all-in-one/internal/quota"
	"github.com/loucongV/all-in-one/internal/store"
	"github.com/loucongV/all-in-one/internal/version"
	"github.com/loucongV/all-in-one/internal/workboard"
	"github.com/loucongV/all-in-one/internal/worktree"
)

type Server struct {
	board          *workboard.Board
	memory         *memory.Store
	jobs           *boardJobs
	store          *store.Store
	registry       *adapter.Registry
	pty            *ptymgr.Manager
	proto          *agentproto.Manager
	quota          *quota.Collector
	mobile         *mobile.Bridge
	sockPath       string
	selfBin        string
	binFingerprint string
	startedAt      time.Time

	httpSrv      *http.Server
	listener     net.Listener
	sockInfo     os.FileInfo
	shuttingDown atomic.Bool
	shutdownOnce sync.Once

	tcpMu               sync.RWMutex
	tcpAddr             string
	tcpToken            string
	boundTCPAddr        string
	tcpListener         net.Listener
	tcpHTTPSrv          *http.Server
	desktopEndpointPath string
	printEndpoint       bool

	termMu    sync.Mutex
	terminals map[string]*protocol.TerminalSession
	lspMgr    *lsp.Manager
	ideMgr    *ide.Manager

	evMu   sync.Mutex
	evSubs map[chan protocol.DaemonEvent]struct{}

	roomFlows         sync.Map // task ID -> *roomFlow
	roomMu            sync.Mutex
	lastCapturedTurn  map[string]string
	legacySyncedRuns  map[string]bool
	lastRosterHash    map[string]string
	lastMemoryHash    map[string]string
	lastStandardsHash map[string]string
	needsBriefSeed    map[string]bool
	autoCompacting    map[string]bool

	modelCatalogs sync.Map // agent name -> *cachedModelCatalog

	usageTrendMu    sync.Mutex
	usageTrendCache map[int]cachedUsageTrend
}

var upgrader = websocket.Upgrader{
	CheckOrigin: func(r *http.Request) bool { return true },
}

func NewServer(st *store.Store, reg *adapter.Registry, sockPath, selfBin string) *Server {
	if reg == nil {
		reg = adapter.DefaultRegistry()
	}
	if sockPath == "" {
		sockPath = store.SocketPath(st.HomeDir())
	}
	if selfBin == "" {
		selfBin, _ = os.Executable()
	}
	s := &Server{
		store:          st,
		registry:       reg,
		sockPath:       sockPath,
		selfBin:        selfBin,
		binFingerprint: BinFingerprint(selfBin),
		startedAt:      time.Now(),
		terminals:      make(map[string]*protocol.TerminalSession),
		lspMgr:         lsp.NewManager(st.HomeDir()),
		ideMgr:         ide.NewManager(st.HomeDir()),
		evSubs:         make(map[chan protocol.DaemonEvent]struct{}),
	}
	s.board = workboard.New(st.HomeDir())
	s.memory = memory.NewStore(st.HomeDir())
	s.jobs = newBoardJobs()
	s.pty = ptymgr.NewManager(s.handleRunStatusChange)
	s.proto = agentproto.NewManager(st.HomeDir(), agentproto.Callbacks{
		OnSessionID: func(runID, externalSessionID string) {
			if run, ok := s.store.GetRun(runID); ok && externalSessionID != "" && run.SessionID != externalSessionID {
				run, err := s.store.MutateRun(runID, func(latest *protocol.Run) error {
					latest.SessionID = externalSessionID
					latest.UpdatedAt = time.Now()
					return nil
				})
				if err != nil {
					return
				}
				s.broadcast(protocol.DaemonEvent{Type: "run_status", RunID: runID, Run: &run, At: run.UpdatedAt})
			}
		},
		OnStatus: func(runID string, status protocol.RunStatus, detail string) {
			s.handleRunStatusChange(runID, status, detail, nil)
		},
		OnQuestion: s.onRoomQuestion,
		OnTurnComplete: func(ev agentproto.Event, prompt string) {
			go s.onStructuredTurnFinished(ev, prompt)
		},
	})
	s.quota = quota.NewCollector(st.HomeDir(), st.Config().QuotaCommands, func() {
		s.broadcast(protocol.DaemonEvent{Type: "state_changed", At: time.Now()})
	})
	s.quota.SetActiveAgentsFunc(s.activeQuotaAgents)
	s.pty.SetRateLimitCallback(func(runID, detail string) {
		if run, ok := s.store.GetRun(runID); ok {
			s.quota.MarkRateLimited(run.Agent, detail)
		}
	})
	s.pty.SetUsageCallback(func(runID, plainScreen string) {
		if run, ok := s.store.GetRun(runID); ok {
			s.quota.IngestScreen(run.Agent, plainScreen)
			s.reconcileCodexStatusFromScreen(run, plainScreen)
		}
	})
	cfg := st.Config()
	adapter.SetBinaryOverrides(cfg.AgentBinaries, cfg.MagpieBinary)
	s.configurePTYHostMode()
	aliveIDs := s.reattachSurvivingPTYHosts()
	_ = st.MarkOrphanedRunsStoppedExcept(aliveIDs)
	s.initProxyEnv()
	s.refreshProjectRepoFlags()
	return s
}

func adapterLaunchSpecFromRun(run protocol.Run, taskDir, artDir, sockPath, selfBin, resumeMode string) adapter.LaunchSpec {
	return adapter.LaunchSpec{
		WorkDir:      run.WorktreePath,
		Model:        run.Model,
		Effort:       run.Effort,
		PermMode:     run.PermMode,
		RunID:        run.ID,
		TaskID:       run.TaskID,
		TaskDir:      taskDir,
		ArtifactsDir: artDir,
		SockPath:     sockPath,
		SelfBin:      selfBin,
		ResumeMode:   resumeMode,
		SessionID:    run.SessionID,
	}
}

func shouldEnablePTYHostMode(selfBin string) bool {
	if strings.TrimSpace(os.Getenv("AIO_DISABLE_PTY_HOST")) == "1" {
		return false
	}
	if strings.TrimSpace(selfBin) == "" {
		return false
	}
	base := strings.ToLower(filepath.Base(selfBin))
	// Avoid spawning `go test` test binaries as `pty-host` unless explicitly enabled in tests.
	if strings.HasSuffix(base, ".test") || strings.HasSuffix(base, ".test.exe") {
		return false
	}
	return true
}

func (s *Server) configurePTYHostMode() {
	if !shouldEnablePTYHostMode(s.selfBin) {
		return
	}
	hostDir := filepath.Join(s.store.HomeDir(), "ptys")
	s.pty.EnableHostMode(hostDir, s.selfBin)
}

func (s *Server) terminalsMetaPath() string {
	return filepath.Join(s.store.HomeDir(), "terminals.json")
}

func (s *Server) saveTerminalsMeta() {
	s.termMu.Lock()
	list := make([]*protocol.TerminalSession, 0, len(s.terminals))
	for _, t := range s.terminals {
		if t.Alive {
			cp := *t
			list = append(list, &cp)
		}
	}
	s.termMu.Unlock()
	raw, err := json.MarshalIndent(list, "", "  ")
	if err != nil {
		return
	}
	_ = os.WriteFile(s.terminalsMetaPath(), raw, 0o600)
}

func (s *Server) loadSavedTerminalsMeta() map[string]*protocol.TerminalSession {
	out := make(map[string]*protocol.TerminalSession)
	raw, err := os.ReadFile(s.terminalsMetaPath())
	if err != nil {
		return out
	}
	var list []*protocol.TerminalSession
	if json.Unmarshal(raw, &list) != nil {
		return out
	}
	for _, t := range list {
		if t != nil && t.ID != "" {
			out[t.ID] = t
		}
	}
	return out
}

func (s *Server) reattachSurvivingPTYHosts() map[string]bool {
	aliveIDs := make(map[string]bool)
	hostDir := filepath.Join(s.store.HomeDir(), "ptys")
	metas := ptymgr.DiscoverHostMetas(hostDir)
	if len(metas) == 0 {
		return aliveIDs
	}
	savedTerms := s.loadSavedTerminalsMeta()
	for _, meta := range metas {
		sess, err := s.pty.Attach(meta)
		if err != nil {
			continue
		}
		aliveIDs[meta.ID] = true
		if strings.HasPrefix(meta.ID, "term-") {
			tm := savedTerms[meta.ID]
			if tm == nil {
				tm = &protocol.TerminalSession{
					ID:        meta.ID,
					ContextID: "standalone",
					Title:     "Shell",
					Shell:     "shell",
					Cols:      meta.Cols,
					Rows:      meta.Rows,
					CreatedAt: meta.StartedAt,
				}
			}
			tm.Alive = true
			s.termMu.Lock()
			s.terminals[meta.ID] = tm
			s.termMu.Unlock()
			go func(id string, done <-chan struct{}) {
				<-done
				s.termMu.Lock()
				if m, ok := s.terminals[id]; ok {
					m.Alive = false
				}
				s.termMu.Unlock()
				s.saveTerminalsMeta()
				s.broadcast(protocol.DaemonEvent{Type: "terminals_changed", RunID: id, At: time.Now()})
			}(meta.ID, sess.Done())
		}
	}
	if len(s.terminals) > 0 {
		s.saveTerminalsMeta()
	}
	return aliveIDs
}

func (s *Server) initProxyEnv() {
	cfg := s.store.Config()
	if cfg.Proxy.Mode == protocol.ProxyModeManual {
		s.applyConfiguredProxy(cfg.Proxy)
		return
	}
	if cfg.Proxy.Mode == protocol.ProxyModeDirect {
		return
	}
	homeDir := s.store.HomeDir()
	cur := CaptureProxyEnv()
	if hasActiveProxyURL(cur) {
		ApplyProxyEnv(cur)
		SaveProxyEnv(homeDir, cur)
		return
	}
	// If daemon started from a shell/context without proxy env (e.g. after stop & restart),
	// restore the last working proxy snapshot only if that proxy port is actively listening.
	if saved := LoadProxyEnv(homeDir); hasActiveProxyURL(saved) && ProxyEndpointReachable(saved, 150*time.Millisecond) {
		ApplyProxyEnv(saved)
	}
}

func (s *Server) refreshProjectRepoFlags() {
	snap := s.store.Snapshot(nil)
	for _, p := range snap.Projects {
		info, err := worktree.InspectWorkspace(p.RepoPath)
		if err != nil {
			continue
		}
		isMulti := false
		subCount := 0
		if !info.IsGitRepo {
			subs := worktree.InspectSubRepos(info.Root)
			if len(subs) > 0 {
				isMulti = true
				subCount = len(subs)
			}
		}
		if p.IsGitRepo != info.IsGitRepo || p.IsMultiRepo != isMulti || p.SubRepoCount != subCount {
			p.IsGitRepo = info.IsGitRepo
			p.IsMultiRepo = isMulti
			p.SubRepoCount = subCount
			_ = s.store.UpdateProject(p)
		}
	}
}

func (s *Server) Start(ctx context.Context) error {
	go s.quota.StartLoop(ctx)
	if err := os.MkdirAll(filepath.Dir(s.sockPath), 0o755); err != nil {
		return err
	}
	_ = os.Remove(s.sockPath)

	ln, err := net.Listen("unix", s.sockPath)
	if err != nil {
		return fmt.Errorf("listen unix %s: %w", s.sockPath, err)
	}
	if uln, ok := ln.(*net.UnixListener); ok {
		// Prevent Go's automatic unlink-on-close from deleting a newer daemon's socket file.
		uln.SetUnlinkOnClose(false)
	}
	s.sockInfo, _ = os.Stat(s.sockPath)
	s.listener = ln
	if err := s.board.Recover(); err != nil {
		fmt.Fprintf(os.Stderr, "workboard recovery: %v\n", err)
	}

	mux := http.NewServeMux()
	mux.HandleFunc("GET /api/health", s.handleHealth)
	mux.HandleFunc("POST /api/env/sync", s.handleSyncEnv)
	mux.HandleFunc("GET /api/config/proxy", s.handleGetProxyConfig)
	mux.HandleFunc("PUT /api/config/proxy", s.handleUpdateProxyConfig)
	mux.HandleFunc("POST /api/config/proxy/test", s.handleTestProxyConfig)
	mux.HandleFunc("POST /api/agents/binary", s.handleSetAgentBinary)
	mux.HandleFunc("POST /api/agents/install", s.handleInstallAgent)
	mux.HandleFunc("POST /api/magpie/tui", s.handleEnsureMagpieTUI)
	mux.HandleFunc("GET /api/mobile/status", s.handleMobileStatus)
	mux.HandleFunc("POST /api/mobile/start", s.handleMobileStart)
	mux.HandleFunc("POST /api/mobile/stop", s.handleMobileStop)
	mux.HandleFunc("POST /api/mobile/select-ip", s.handleMobileSelectIP)
	mux.HandleFunc("POST /api/mobile/sessions/revoke", s.handleMobileRevokeSession)
	mux.HandleFunc("POST /api/shutdown", s.handleShutdown)
	mux.HandleFunc("GET /api/state", s.handleState)
	mux.HandleFunc("POST /api/projects", s.handleAddProject)
	mux.HandleFunc("GET /api/projects/{id}/standards", s.handleGetProjectStandards)
	mux.HandleFunc("PATCH /api/projects/{id}", s.handleUpdateProject)
	mux.HandleFunc("DELETE /api/projects/{id}", s.handleDeleteProject)
	mux.HandleFunc("POST /api/task-groups", s.handleTaskGroup)
	mux.HandleFunc("PATCH /api/task-groups/{id}", s.handleTaskGroup)
	mux.HandleFunc("DELETE /api/task-groups/{id}", s.handleTaskGroup)
	mux.HandleFunc("POST /api/tasks", s.handleCreateTask)
	mux.HandleFunc("PATCH /api/tasks/{id}", s.handleRenameTask)
	mux.HandleFunc("POST /api/tasks/{id}/runs", s.handleAddTaskRuns)
	mux.HandleFunc("DELETE /api/tasks/{id}", s.handleDeleteTask)
	mux.HandleFunc("GET /api/tasks/{id}/diff", s.handleTaskDiff)
	mux.HandleFunc("POST /api/tasks/{id}/adopt", s.handleAdoptTask)
	mux.HandleFunc("DELETE /api/runs/{id}", s.handleDeleteRun)
	mux.HandleFunc("POST /api/runs/{id}/ack", s.handleAckRun)
	mux.HandleFunc("POST /api/runs/{id}/revert-file", s.handleRevertRunFile)
	mux.HandleFunc("POST /api/runs/{id}/stop", s.handleStopRun)
	mux.HandleFunc("POST /api/runs/{id}/restart", s.handleRestartRun)
	mux.HandleFunc("GET /api/runs/{id}/sessions", s.handleRunSessions)
	mux.HandleFunc("PATCH /api/runs/{id}", s.handleUpdateRun)
	mux.HandleFunc("PATCH /api/runs/{id}/session", s.handleBindRunSession)
	mux.HandleFunc("POST /api/shell/ensure", s.handleEnsureShell)
	mux.HandleFunc("GET /api/runs/{id}/screen", s.handleRunScreen)
	mux.HandleFunc("POST /api/quota/probe", s.handleQuotaProbe)
	mux.HandleFunc("POST /api/voice/transcribe", s.handleVoiceTranscribe)
	mux.HandleFunc("POST /api/hooks", s.handleHookEvent)
	mux.HandleFunc("GET /ws/events", s.handleEventsWS)
	mux.HandleFunc("GET /ws/runs/{id}/pty", s.handleRunPTYWS)
	s.registerBoardRoutes(mux)
	s.registerMemoryRoutes(mux)
	s.registerCollabRoutes(mux)
	s.registerStructuredRoutes(mux)
	s.registerDesktopRoutes(mux)

	s.mobile = mobile.NewBridge(mux)
	s.mobile.SetVoiceEnabledFunc(func() bool {
		return strings.TrimSpace(s.store.Config().VoiceTranscribeCmd) != ""
	})
	s.mobile.SetOnChangeFunc(func() {
		s.broadcast(protocol.DaemonEvent{Type: "state_changed", At: time.Now()})
	})
	s.httpSrv = &http.Server{Handler: mux}
	if err := s.startTCPListener(mux); err != nil {
		_ = ln.Close()
		return err
	}

	errCh := make(chan error, 1)
	go func() {
		if serveErr := s.httpSrv.Serve(ln); serveErr != nil && !errors.Is(serveErr, http.ErrServerClosed) {
			errCh <- serveErr
		}
		close(errCh)
	}()

	select {
	case <-ctx.Done():
		if s.pty.HostModeEnabled() {
			s.ShutdownDetach()
		} else {
			s.Shutdown()
		}
		return nil
	case serveErr := <-errCh:
		return serveErr
	}
}

func (s *Server) Shutdown() {
	s.shutdownInternal(false)
}

// ShutdownDetach stops the daemon control plane while detaching (NOT killing)
// every out-of-process `aio pty-host` session so running Agents and Shells survive.
func (s *Server) ShutdownDetach() {
	s.shutdownInternal(true)
}

func (s *Server) shutdownInternal(detachPTYs bool) {
	s.shuttingDown.Store(true)
	s.shutdownOnce.Do(func() {
		if s.jobs != nil {
			s.jobs.cancel()
		}
		if s.mobile != nil {
			s.mobile.Stop()
		}
		if s.ideMgr != nil {
			s.ideMgr.Stop()
		}
		s.shutdownTCPListener()
		if s.proto != nil {
			s.proto.CloseAll()
		}
		if detachPTYs {
			s.saveTerminalsMeta()
			s.pty.DetachAll()
		} else {
			s.pty.StopAll()
		}
		if s.httpSrv != nil {
			ctx, cancel := context.WithTimeout(context.Background(), 2*time.Second)
			defer cancel()
			_ = s.httpSrv.Shutdown(ctx)
		}
		if s.listener != nil {
			_ = s.listener.Close()
		}
		// Only remove the socket path if it still points to the exact inode we created.
		if s.sockInfo != nil {
			if cur, err := os.Stat(s.sockPath); err == nil && os.SameFile(cur, s.sockInfo) {
				_ = os.Remove(s.sockPath)
			}
		}
	})
}

func (s *Server) handleRunStatusChange(runID string, status protocol.RunStatus, detail string, exitCode *int) {
	run, ok := s.store.GetRun(runID)
	if !ok {
		return
	}
	effectiveDetail := run.StatusDetail
	if detail != "" {
		effectiveDetail = detail
	}
	// Ignore terminal bell (\x07) unless the agent was actively running; bells emitted while
	// idle (e.g. Backspace on an empty input box or startup warnings) are not approval prompts.
	if status == protocol.StatusWaitingInput && effectiveDetail == "terminal bell" && run.Status != protocol.StatusRunning {
		return
	}
	// Suppress transient "title:ready" emitted during the brief initial boot of a fresh
	// prompt launch (e.g. Cursor CLI emitting "Cursor Agent - ✅ Ready" before "⏳ Working").
	if status == protocol.StatusDone && effectiveDetail == "title:ready" &&
		run.Status == protocol.StatusRunning && run.StatusDetail == "started" && time.Since(run.StartedAt) < 4*time.Second {
		return
	}
	// Deduplicate identical state ticks (e.g. agy/cursor emitting repeated working/idle title updates).
	if run.Status == status && run.StatusDetail == effectiveDetail && exitCode == nil {
		return
	}
	now := time.Now()
	run.Status = status
	run.StatusDetail = effectiveDetail
	if exitCode != nil {
		run.ExitCode = exitCode
		// Fallback session ID capture from exit banner (e.g. "codex resume <uuid>" printed on Ctrl+C/exit).
		if run.SessionID == "" {
			if sess, ok := s.pty.Get(runID); ok {
				if sid := extractResumeSessionID(ansi.Strip(sess.SnapshotScreen().ANSI)); sid != "" {
					run.SessionID = sid
				}
			}
		}
	}
	run.UpdatedAt = now
	if status == protocol.StatusDone || status == protocol.StatusError || status == protocol.StatusStopped {
		run.FinishedAt = &now
		if s.quota != nil {
			s.quota.RefreshAsync()
		}
	} else if status == protocol.StatusRunning || status == protocol.StatusWaitingInput {
		run.FinishedAt = nil
	}
	// A protocol status tick can race a member changing permissions in the UI.
	updated, err := s.store.MutateRun(runID, func(latest *protocol.Run) error {
		latest.Status, latest.StatusDetail = run.Status, run.StatusDetail
		latest.FinishedAt, latest.UpdatedAt = run.FinishedAt, run.UpdatedAt
		if exitCode != nil {
			latest.ExitCode = exitCode
		}
		if latest.SessionID == "" {
			latest.SessionID = run.SessionID
		}
		return nil
	})
	if err != nil {
		return
	}
	run = updated

	s.broadcast(protocol.DaemonEvent{
		Type:  "run_status",
		RunID: runID,
		Run:   &run,
		Msg:   detail,
		At:    now,
	})
	if status == protocol.StatusDone && run.ExecMode != "structured" {
		go s.maybeAdvanceTaskPipeline(run)
		go s.onRunTurnFinished(run)
	}
}

func (s *Server) broadcast(ev protocol.DaemonEvent) {
	s.evMu.Lock()
	defer s.evMu.Unlock()
	for ch := range s.evSubs {
		select {
		case ch <- ev:
		default:
		}
	}
}

func (s *Server) handleHealth(w http.ResponseWriter, r *http.Request) {
	if s.shuttingDown.Load() {
		writeErr(w, http.StatusServiceUnavailable, errors.New("daemon shutting down"))
		return
	}
	curFP := BinFingerprint(s.selfBin)
	binChanged := s.binFingerprint != "" && curFP != "" && curFP != s.binFingerprint
	structuredActive := s.proto.ActiveCount()
	writeJSON(w, http.StatusOK, HealthResponse{
		MemberModels:         true,
		OK:                   true,
		PID:                  os.Getpid(),
		Sock:                 s.sockPath,
		Version:              version.Short(),
		BinFingerprint:       s.binFingerprint,
		BinaryChanged:        binChanged,
		ActiveRuns:           s.pty.ActiveCount() + structuredActive,
		ActiveStructuredRuns: structuredActive,
		PTYHostMode:          s.pty.HostModeEnabled(),
		StartedAt:            s.startedAt,
	})
}

func (s *Server) handleSyncEnv(w http.ResponseWriter, r *http.Request) {
	var proxyMap map[string]string
	var clientPath string
	if r.Body != nil {
		var raw json.RawMessage
		if json.NewDecoder(r.Body).Decode(&raw) == nil && len(raw) > 0 {
			var req protocol.EnvSyncRequest
			if json.Unmarshal(raw, &req) == nil && (len(req.Proxy) > 0 || req.Path != "") {
				proxyMap = req.Proxy
				clientPath = req.Path
			} else {
				// Backwards compatibility with plain map[string]string payload.
				_ = json.Unmarshal(raw, &proxyMap)
			}
		}
	}
	if clientPath != "" {
		MergeClientPath(clientPath)
	}
	cfg := s.store.Config()
	if cfg.Proxy.Mode == protocol.ProxyModeManual || cfg.Proxy.Mode == protocol.ProxyModeDirect {
		writeJSON(w, http.StatusOK, map[string]any{"synced": 0, "mode": cfg.Proxy.Mode})
		return
	}
	norm := NormalizeProxyEnv(proxyMap)
	if hasActiveProxyURL(norm) {
		ApplyProxyEnv(norm)
		SaveProxyEnv(s.store.HomeDir(), norm)
		writeJSON(w, http.StatusOK, map[string]any{"synced": len(norm)})
		return
	}
	// Client shell had no proxy vars; if daemon also has none, try restoring a live saved proxy.
	if !hasActiveProxyURL(CaptureProxyEnv()) {
		if saved := LoadProxyEnv(s.store.HomeDir()); hasActiveProxyURL(saved) && ProxyEndpointReachable(saved, 150*time.Millisecond) {
			ApplyProxyEnv(saved)
			writeJSON(w, http.StatusOK, map[string]any{"restored": len(saved)})
			return
		}
	}
	writeJSON(w, http.StatusOK, map[string]any{"synced": 0})
}

func (s *Server) handleShutdown(w http.ResponseWriter, r *http.Request) {
	detach := r.URL.Query().Get("detach") == "1" || strings.EqualFold(r.URL.Query().Get("detach"), "true")
	s.shuttingDown.Store(true)
	writeJSON(w, http.StatusOK, map[string]any{"shutting_down": true, "detached": detach})
	go func() {
		time.Sleep(50 * time.Millisecond)
		if detach {
			s.ShutdownDetach()
		} else {
			s.Shutdown()
		}
	}()
}

func (s *Server) activeQuotaAgents() []string {
	snap := s.store.Snapshot(s.registry.ListInfo())
	return s.activeQuotaAgentsFrom(snap.Agents, snap.Runs)
}

func (s *Server) activeQuotaAgentsFrom(agents []protocol.AgentInfo, runs []protocol.Run) []string {
	if len(runs) > 0 {
		opened := make(map[string]bool, len(runs))
		for _, r := range runs {
			if r.Agent != "" {
				opened[r.Agent] = true
			}
		}
		var out []string
		seen := make(map[string]bool, len(opened))
		for _, a := range agents {
			if opened[a.Name] {
				out = append(out, a.Name)
				seen[a.Name] = true
			}
		}
		for _, r := range runs {
			if r.Agent != "" && !seen[r.Agent] {
				out = append(out, r.Agent)
				seen[r.Agent] = true
			}
		}
		return out
	}
	var out []string
	for _, a := range agents {
		if a.Available {
			out = append(out, a.Name)
		}
	}
	return out
}

func (s *Server) handleState(w http.ResponseWriter, r *http.Request) {
	snap := s.store.Snapshot(s.registry.ListInfo())
	if s.quota != nil {
		snap.Quotas = s.quota.SnapshotFor(s.activeQuotaAgentsFrom(snap.Agents, snap.Runs))
	}
	snap.Proxy = s.store.Config().Proxy
	snap.EscapeKey = s.store.Config().EscapeKey
	snap.DaemonVersion = version.Short()
	snap.Magpie = adapter.MagpieStatus()
	if s.mobile != nil {
		snap.Mobile = s.mobile.Status()
	}
	for _, info := range s.pty.ListByPrefix("install-") {
		snap.Installs = append(snap.Installs, protocol.InstallSessionInfo{
			Name:      strings.TrimPrefix(info.ID, "install-"),
			SessionID: info.ID,
			Running:   info.Running,
		})
	}
	writeJSON(w, http.StatusOK, snap)
}
