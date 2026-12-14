package daemon

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"net/http"
	"strconv"
	"strings"
	"time"

	"github.com/gorilla/websocket"
	"github.com/loucongV/all-in-one/internal/agentproto"
	"github.com/loucongV/all-in-one/internal/protocol"
)

func (s *Server) registerStructuredRoutes(mux *http.ServeMux) {
	mux.HandleFunc("GET /api/agents/{agent}/models", s.handleAgentModels)
	mux.HandleFunc("GET /api/runs/{id}/events", s.handleGetRunEvents)
	mux.HandleFunc("POST /api/runs/{id}/message", s.handlePostRunMessage)
	mux.HandleFunc("POST /api/runs/{id}/interrupt", s.handleInterruptRun)
	mux.HandleFunc("POST /api/runs/{id}/compact", s.handleCompactRun)
	mux.HandleFunc("POST /api/runs/{id}/approval", s.handleRespondRunApproval)
	mux.HandleFunc("POST /api/runs/{id}/handoff", s.handleHandoffRunMode)
	mux.HandleFunc("GET /ws/runs/{id}/events", s.handleRunEventsWS)
}

func (s *Server) resolveExecMode(agent, requested string) string {
	req := strings.ToLower(strings.TrimSpace(requested))
	switch req {
	case "pty":
		return "pty"
	case "structured":
		if s.proto != nil && s.proto.Supports(agent) {
			return "structured"
		}
		return "pty"
	default:
		if s.proto != nil && s.proto.Supports(agent) {
			return "structured"
		}
		return "pty"
	}
}

func (s *Server) buildStructuredLaunchConfig(run protocol.Run) (agentproto.LaunchConfig, error) {
	adp, err := s.registry.Get(run.Agent)
	if err != nil {
		return agentproto.LaunchConfig{}, err
	}
	bin, ok := adp.ResolveBinary()
	if !ok || strings.TrimSpace(bin) == "" {
		bin = adp.Binary()
	}
	taskDir, artDir := s.ensureTaskDataDirs(run.TaskID)
	env := []string{
		"AIO_RUN_ID=" + run.ID,
	}
	if run.TaskID != "" {
		env = append(env, "AIO_TASK_ID="+run.TaskID)
	}
	if taskDir != "" {
		env = append(env, "AIO_TASK_DIR="+taskDir)
	}
	if artDir != "" {
		env = append(env, "AIO_ARTIFACTS_DIR="+artDir)
	}
	if s.sockPath != "" {
		env = append(env, "AIO_SOCK_PATH="+s.sockPath)
	}
	env = append(env, ProxyEnvOverridesForAgent(run.Agent, s.store.Config().Proxy)...)

	// Drivers treat an empty mode as "keep the previous turn's permissions".
	// Older members without a stored mode must start and resume at the CLI default.
	if run.PermMode == "" {
		run.PermMode = protocol.PermDefault
	}
	return agentproto.LaunchConfig{
		RunID:        run.ID,
		Agent:        run.Agent,
		Binary:       bin,
		WorkDir:      run.WorktreePath,
		Env:          env,
		Model:        run.Model,
		PermMode:     run.PermMode,
		SessionID:    run.SessionID,
		TaskID:       run.TaskID,
		TaskDir:      taskDir,
		ArtifactsDir: artDir,
	}, nil
}

func (s *Server) startStructuredRun(run protocol.Run, initialPrompt string) (protocol.Run, error) {
	cfg, err := s.buildStructuredLaunchConfig(run)
	if err != nil {
		return run, err
	}
	if err := s.proto.Open(cfg); err != nil {
		return run, err
	}
	now := time.Now()
	if strings.TrimSpace(initialPrompt) != "" {
		run.Status = protocol.StatusRunning
		run.StatusDetail = "structured:running"
		run.UpdatedAt = now
		run.FinishedAt = nil
		_ = s.store.UpdateRun(run)
		if err := s.proto.SendTurn(context.Background(), cfg, agentproto.TurnOptions{
			Prompt:   initialPrompt,
			PermMode: cfg.PermMode,
			Model:    run.Model,
			Effort:   run.Effort,
		}); err != nil {
			now = time.Now()
			run.Status = protocol.StatusError
			run.StatusDetail = err.Error()
			run.UpdatedAt = now
			run.FinishedAt = &now
			_ = s.store.UpdateRun(run)
			return run, err
		}
		return run, nil
	}

	run.Status = protocol.StatusDone
	run.StatusDetail = "structured:ready"
	run.UpdatedAt = now
	run.FinishedAt = nil
	_ = s.store.UpdateRun(run)
	return run, nil
}

func (s *Server) ensureStructuredRun(run protocol.Run) (protocol.Run, error) {
	if s.proto == nil || !s.proto.Supports(run.Agent) {
		return run, nil
	}
	if run.ExecMode == "structured" {
		return run, nil
	}
	// Preserve native session_id from any legacy PTY session before upgrading cleanly.
	if run.SessionID == "" {
		if sess, ok := s.pty.Get(run.ID); ok {
			if sid := extractResumeSessionID(sess.SnapshotScreen().ANSI); sid != "" {
				run.SessionID = sid
			}
		}
	}
	_ = s.pty.Stop(run.ID)
	run.ExecMode = "structured"
	updated, err := s.startStructuredRun(run, "")
	if err != nil {
		return run, err
	}
	s.broadcast(protocol.DaemonEvent{Type: "run_status", RunID: updated.ID, Run: &updated, At: time.Now()})
	return updated, nil
}

func (s *Server) sendStructuredMessage(
	run protocol.Run,
	text string,
	images []string,
	permOverride protocol.PermMode,
	modelOverride string,
) error {
	if permOverride != "" && permOverride != run.PermMode {
		run.PermMode = permOverride
		run.UpdatedAt = time.Now()
		_ = s.store.UpdateRun(run)
	}
	if m := strings.TrimSpace(modelOverride); m != "" && m != run.Model {
		run.Model = m
		run.Effort = ""
		run.UpdatedAt = time.Now()
		_ = s.store.UpdateRun(run)
	}
	cfg, err := s.buildStructuredLaunchConfig(run)
	if err != nil {
		return err
	}
	return s.proto.SendTurn(context.Background(), cfg, agentproto.TurnOptions{
		Prompt:   text,
		Images:   images,
		PermMode: cfg.PermMode,
		Model:    run.Model,
		Effort:   run.Effort,
	})
}

// Room history already holds completed replies. Replay the unfinished turn in full
// and keep only telemetry and the final completion marker from older turns.
func roomReplay(events []agentproto.Event) []agentproto.Event {
	last := -1
	for i := len(events) - 1; i >= 0; i-- {
		if events[i].Type == agentproto.EventTurnComplete {
			last = i
			break
		}
	}
	if last < 0 {
		return events
	}
	replay := make([]agentproto.Event, 0, len(events)-last)
	for i, ev := range events[:last+1] {
		if i == last {
			ev.Text = ""
		} else if ev.Usage != nil || ev.Model != "" || (ev.Type == agentproto.EventStatus && ev.Status == "compacted") {
			if ev.Type != agentproto.EventStatus {
				ev.Type = agentproto.EventUsage
			}
			ev.Text, ev.ToolInput, ev.ToolOutput, ev.ToolSummary, ev.Images = "", nil, "", "", nil
		} else {
			continue
		}
		replay = append(replay, ev)
	}
	return append(replay, events[last+1:]...)
}

func (s *Server) handleGetRunEvents(w http.ResponseWriter, r *http.Request) {
	id := strings.TrimSpace(r.PathValue("id"))
	run, ok := s.store.GetRun(id)
	if !ok {
		writeErr(w, http.StatusNotFound, errors.New("run not found"))
		return
	}
	var afterSeq int64
	if raw := strings.TrimSpace(r.URL.Query().Get("after")); raw != "" {
		afterSeq, _ = strconv.ParseInt(raw, 10, 64)
	}
	snap := s.proto.Snapshot(run, afterSeq)
	if afterSeq == 0 && r.URL.Query().Get("view") == "room" && snap.LastSeq > 0 {
		snap.Events = roomReplay(snap.Events)
	}
	writeJSON(w, http.StatusOK, map[string]any{
		"run":               run,
		"run_id":            snap.RunID,
		"active":            snap.Active,
		"busy":              snap.Busy,
		"external_session":  snap.ExternalSession,
		"last_seq":          snap.LastSeq,
		"events":            snap.Events,
		"pending_approvals": snap.PendingApprovals,
		"usage":             snap.Usage,
	})
}

func (s *Server) handlePostRunMessage(w http.ResponseWriter, r *http.Request) {
	id := strings.TrimSpace(r.PathValue("id"))
	run, ok := s.store.GetRun(id)
	if !ok {
		writeErr(w, http.StatusNotFound, errors.New("run not found"))
		return
	}
	var req struct {
		Text     string            `json:"text"`
		Images   []string          `json:"images,omitempty"`
		PermMode protocol.PermMode `json:"perm_mode,omitempty"`
		Model    string            `json:"model,omitempty"`
	}
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	if strings.TrimSpace(req.Text) == "" && len(req.Images) == 0 {
		writeErr(w, http.StatusBadRequest, errors.New("text or images is required"))
		return
	}
	if run.ExecMode != "structured" {
		writeErr(w, http.StatusConflict, errors.New("run is currently in native PTY mode; switch to structured mode first"))
		return
	}
	if run.TaskID != "" {
		flow := s.roomFlow(run.TaskID)
		flow.mu.Lock()
		defer flow.mu.Unlock()
		if flow.discussion != nil {
			flow.discussion = nil
			s.notifyRoom(run.TaskID)
		}
	}
	if err := s.sendStructuredMessage(run, req.Text, req.Images, req.PermMode, req.Model); err != nil {
		writeErr(w, http.StatusConflict, err)
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{"ok": true})
}

func (s *Server) handleInterruptRun(w http.ResponseWriter, r *http.Request) {
	id := strings.TrimSpace(r.PathValue("id"))
	run, ok := s.store.GetRun(id)
	if !ok {
		writeErr(w, http.StatusNotFound, errors.New("run not found"))
		return
	}
	if run.ExecMode == "structured" {
		s.cancelRoomWork(run)
		if err := s.proto.Interrupt(r.Context(), id); err != nil {
			writeErr(w, http.StatusInternalServerError, err)
			return
		}
		writeJSON(w, http.StatusOK, map[string]any{"ok": true})
		return
	}
	// In PTY mode, send Ctrl+C cleanly.
	if sess, ok := s.pty.Get(id); ok && !sess.IsClosed() {
		_ = sess.WriteInput([]byte{0x03})
	}
	writeJSON(w, http.StatusOK, map[string]any{"ok": true})
}

func (s *Server) compactRunInternal(ctx context.Context, run protocol.Run, auto bool) (string, string, error) {
	if s.proto == nil || !s.proto.Supports(run.Agent) {
		return "", "", errors.New("当前 Agent 暂不支持上下文压缩")
	}
	run, err := s.ensureStructuredRun(run)
	if err != nil {
		return "", "", err
	}
	cfg, err := s.buildStructuredLaunchConfig(run)
	if err != nil {
		return "", "", err
	}

	nativeOK, err := s.proto.Compact(ctx, cfg)
	if err != nil {
		return "", "", err
	}

	mode := "native"
	label := runDisplayLabel(run)
	prefix := "已压缩"
	if auto {
		prefix = "已自动压缩"
	}
	sysText := fmt.Sprintf("%s %s 上下文（原生摘要压缩），聊天记录完整保留", prefix, label)

	if !nativeOK {
		mode = "fresh_with_brief"
		_ = s.proto.ResetSession(run.ID)
		run.SessionID = ""
		run.UpdatedAt = time.Now()
		_ = s.store.UpdateRun(run)

		s.roomMu.Lock()
		if s.needsBriefSeed == nil {
			s.needsBriefSeed = make(map[string]bool)
		}
		s.needsBriefSeed[run.ID] = true
		if s.lastRosterHash != nil {
			delete(s.lastRosterHash, run.ID)
		}
		if s.lastMemoryHash != nil {
			delete(s.lastMemoryHash, run.ID)
		}
		if s.lastStandardsHash != nil {
			delete(s.lastStandardsHash, run.ID)
		}
		s.roomMu.Unlock()
		sysText = fmt.Sprintf("%s %s 上下文（下次对话将携精简纪要开启轻量窗口），历史记录完整保留", prefix, label)
	}

	if run.TaskID != "" {
		s.roomMu.Lock()
		relay := s.loadRelayConfigLocked(run.TaskID)
		_, _ = s.appendRoomMessageLocked(run.TaskID, protocol.RoomMessage{
			Round:       relay.Round,
			Kind:        protocol.RoomMsgSystem,
			SenderLabel: "上下文压缩",
			Content:     sysText,
			Summary:     sysText,
		})
		s.roomMu.Unlock()
		s.broadcast(protocol.DaemonEvent{Type: "room_updated", Msg: run.TaskID, At: time.Now()})
	}
	s.broadcast(protocol.DaemonEvent{Type: "state_changed", At: time.Now()})
	return mode, sysText, nil
}

// maybeAutoCompactRun triggers background compaction automatically when a run's current
// context-window occupancy crosses 80% (or >=160k tokens when window size is unknown).
func (s *Server) maybeAutoCompactRun(run protocol.Run) {
	if s.proto == nil || !s.proto.Supports(run.Agent) {
		return
	}
	snap := s.proto.Snapshot(run, 0)
	if snap.Usage == nil || snap.Busy {
		return
	}
	tokens := snap.Usage.ContextTokens
	if tokens <= 0 {
		tokens = snap.Usage.InputTokens
	}
	if tokens <= 0 {
		tokens = snap.Usage.TotalTokens
	}
	win := snap.Usage.ContextWindow
	shouldCompact := (win > 0 && float64(tokens)/float64(win) >= 0.80) || (win == 0 && tokens >= 160_000)
	if !shouldCompact {
		return
	}

	s.roomMu.Lock()
	if s.autoCompacting == nil {
		s.autoCompacting = make(map[string]bool)
	}
	if s.autoCompacting[run.ID] {
		s.roomMu.Unlock()
		return
	}
	s.autoCompacting[run.ID] = true
	s.roomMu.Unlock()

	go func(rn protocol.Run) {
		defer func() {
			s.roomMu.Lock()
			delete(s.autoCompacting, rn.ID)
			s.roomMu.Unlock()
		}()
		ctx, cancel := context.WithTimeout(context.Background(), 60*time.Second)
		defer cancel()
		_, _, _ = s.compactRunInternal(ctx, rn, true)
	}(run)
}

func (s *Server) handleCompactRun(w http.ResponseWriter, r *http.Request) {
	id := strings.TrimSpace(r.PathValue("id"))
	run, ok := s.store.GetRun(id)
	if !ok {
		writeErr(w, http.StatusNotFound, errors.New("run not found"))
		return
	}
	if run.Status == protocol.StatusRunning || run.Status == protocol.StatusStarting {
		writeErr(w, http.StatusConflict, errors.New("当前正在回复中，请等待完成或停止后再压缩上下文"))
		return
	}
	mode, sysText, err := s.compactRunInternal(r.Context(), run, false)
	if err != nil {
		writeErr(w, http.StatusInternalServerError, err)
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{
		"ok":      true,
		"mode":    mode,
		"message": sysText,
	})
}

func (s *Server) handleRespondRunApproval(w http.ResponseWriter, r *http.Request) {
	id := strings.TrimSpace(r.PathValue("id"))
	if _, ok := s.store.GetRun(id); !ok {
		writeErr(w, http.StatusNotFound, errors.New("run not found"))
		return
	}
	var req struct {
		Answers    map[string]string `json:"answers"`
		ApprovalID string            `json:"approval_id"`
		Decision   string            `json:"decision"` // accept | acceptForSession | decline
	}
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	if err := s.proto.RespondApproval(r.Context(), id, agentproto.ApprovalResponse{
		ApprovalID: req.ApprovalID,
		Answers:    req.Answers,
		Decision:   req.Decision,
	}); err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{"ok": true})
}

func (s *Server) handleHandoffRunMode(w http.ResponseWriter, r *http.Request) {
	id := strings.TrimSpace(r.PathValue("id"))
	run, ok := s.store.GetRun(id)
	if !ok {
		writeErr(w, http.StatusNotFound, errors.New("run not found"))
		return
	}
	var req struct {
		Mode     string            `json:"mode"` // "pty" | "structured"
		PermMode protocol.PermMode `json:"perm_mode,omitempty"`
	}
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	target := strings.ToLower(strings.TrimSpace(req.Mode))
	if target != "pty" && target != "structured" {
		writeErr(w, http.StatusBadRequest, errors.New(`mode must be "pty" or "structured"`))
		return
	}
	if req.PermMode != "" {
		switch req.PermMode {
		case protocol.PermDefault, protocol.PermAuto, protocol.PermPlan, protocol.PermYolo:
			run.PermMode = req.PermMode
		}
	}

	if target == "structured" {
		if !s.proto.Supports(run.Agent) {
			writeErr(w, http.StatusBadRequest, fmt.Errorf("agent %s does not support structured mode yet", run.Agent))
			return
		}
		// Grab session ID from PTY screen if not yet bound before stopping PTY.
		if run.SessionID == "" {
			if sess, ok := s.pty.Get(id); ok {
				if sid := extractResumeSessionID(sess.SnapshotScreen().ANSI); sid != "" {
					run.SessionID = sid
				}
			}
		}
		_ = s.pty.Stop(id)
		run.ExecMode = "structured"
		updated, err := s.startStructuredRun(run, "")
		if err != nil {
			writeErr(w, http.StatusInternalServerError, err)
			return
		}
		s.broadcast(protocol.DaemonEvent{Type: "run_status", RunID: updated.ID, Run: &updated, At: time.Now()})
		writeJSON(w, http.StatusOK, updated)
		return
	}

	// target == "pty": close structured driver cleanly and hand off to pty-host resuming the EXACT same SessionID!
	if snap := s.proto.Snapshot(run, 0); snap.ExternalSession != "" && run.SessionID == "" {
		run.SessionID = snap.ExternalSession
	}
	s.cancelRoomWork(run)
	_ = s.proto.Close(id)

	adp, err := s.registry.Get(run.Agent)
	if err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	resumeMode := "fresh"
	if run.SessionID != "" {
		resumeMode = "id"
	}
	preSnap := snapshotSessionIDs(run.Agent, run.WorktreePath, "")
	taskDir, artDir := s.ensureTaskDataDirs(run.TaskID)
	cmdSpec, err := adp.BuildResume(adapterLaunchSpecFromRun(run, taskDir, artDir, s.sockPath, s.selfBin, resumeMode))
	if err != nil {
		writeErr(w, http.StatusInternalServerError, err)
		return
	}
	cmdSpec = s.prepareRunCommandSpec(run.Agent, run.MagpieModel, cmdSpec)
	if _, err := s.pty.Start(run.ID, cmdSpec); err != nil {
		writeErr(w, http.StatusInternalServerError, err)
		return
	}
	run.ExecMode = "pty"
	run.Status = protocol.StatusDone
	run.StatusDetail = "handoff:pty"
	run.ExitCode = nil
	run.FinishedAt = nil
	run.UpdatedAt = time.Now()
	_ = s.store.UpdateRun(run)
	if run.SessionID == "" {
		s.watchAndBindSession(run.ID, run.Agent, run.WorktreePath, preSnap)
	}
	s.broadcast(protocol.DaemonEvent{Type: "run_status", RunID: run.ID, Run: &run, At: time.Now()})
	writeJSON(w, http.StatusOK, run)
}

func (s *Server) handleRunEventsWS(w http.ResponseWriter, r *http.Request) {
	id := strings.TrimSpace(r.PathValue("id"))
	run, ok := s.store.GetRun(id)
	if !ok {
		writeErr(w, http.StatusNotFound, errors.New("run not found"))
		return
	}
	var afterSeq int64
	if raw := strings.TrimSpace(r.URL.Query().Get("after")); raw != "" {
		afterSeq, _ = strconv.ParseInt(raw, 10, 64)
	}

	conn, err := upgrader.Upgrade(w, r, nil)
	if err != nil {
		return
	}
	defer conn.Close()

	backlog, sub := s.proto.Subscribe(run.ID, run.Agent, afterSeq)
	defer sub.Close()

	for _, ev := range backlog {
		if err := conn.WriteJSON(ev); err != nil {
			return
		}
	}

	readDone := make(chan struct{})
	go func() {
		defer close(readDone)
		for {
			if _, _, err := conn.ReadMessage(); err != nil {
				return
			}
		}
	}()

	pingTicker := time.NewTicker(25 * time.Second)
	defer pingTicker.Stop()

	for {
		select {
		case <-readDone:
			return
		case <-pingTicker.C:
			if err := conn.WriteControl(websocket.PingMessage, []byte("ping"), time.Now().Add(5*time.Second)); err != nil {
				return
			}
		case ev := <-sub.Events():
			if err := conn.WriteJSON(ev); err != nil {
				return
			}
		}
	}
}
