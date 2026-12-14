package daemon

import (
	"context"
	"crypto/md5"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"net/http"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"time"

	"github.com/loucongV/all-in-one/internal/adapter"
	"github.com/loucongV/all-in-one/internal/protocol"
	"github.com/loucongV/all-in-one/internal/worktree"
)

func (s *Server) handleAddTaskRuns(w http.ResponseWriter, r *http.Request) {
	taskID := r.PathValue("id")
	task, ok := s.store.GetTask(taskID)
	if !ok {
		writeErr(w, http.StatusNotFound, errors.New("task not found"))
		return
	}
	var proj protocol.Project
	if task.FreeChat || strings.TrimSpace(task.ProjectID) == "" {
		scratchDir := task.WorktreePath
		if scratchDir == "" {
			var err error
			scratchDir, err = s.ensureScratchDir()
			if err != nil {
				writeErr(w, http.StatusInternalServerError, err)
				return
			}
		}
		proj = protocol.Project{ID: "", Name: "", RepoPath: scratchDir}
	} else {
		proj, ok = s.store.GetProject(task.ProjectID)
		if !ok {
			writeErr(w, http.StatusNotFound, errors.New("project not found"))
			return
		}
	}
	var req protocol.AddRunsRequest
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	if len(req.Agents) == 0 {
		writeErr(w, http.StatusBadRequest, errors.New("at least one agent must be selected"))
		return
	}

	for _, agent := range req.Agents {
		if err := s.validateModelEffort(r.Context(), agent, req.Model, req.Effort); err != nil {
			writeErr(w, http.StatusBadRequest, err)
			return
		}
	}
	permMode := req.PermMode
	if permMode == "" {
		permMode = protocol.PermDefault
	}
	slug := slugify(task.Title)
	cfg := s.store.Config()
	existingCount := len(s.store.RunsByTask(taskID))

	runs := make([]protocol.Run, 0, len(req.Agents))
	specs := make([]adapter.CommandSpec, 0, len(req.Agents))
	preSnaps := make([]map[string]struct{}, 0, len(req.Agents))

	for idx, agentName := range req.Agents {
		adp, err := s.registry.Get(agentName)
		if err != nil {
			if task.WorkMode != "shared" {
				s.cleanupPartialRuns(proj.RepoPath, task.SubRepos, runs)
			}
			writeErr(w, http.StatusBadRequest, err)
			return
		}
		runID := fmt.Sprintf("run-%s-%s", agentName, shortID())
		wtPath := proj.RepoPath
		branchName := ""
		if task.WorkMode == "shared" && task.WorktreePath != "" {
			// Handoff mode: reuse the task's single shared worktree & branch seamlessly!
			wtPath = task.WorktreePath
			branchName = task.Branch
		} else if len(task.SubRepos) > 0 {
			// Isolated compare mode on multi-repo workspace: create a fresh composite worktree.
			suffix := fmt.Sprintf("%s-%d", agentName, existingCount+idx+1)
			branchName = fmt.Sprintf("aio/%s-%s/%s", slug, taskID[len(taskID)-4:], suffix)
			wtPath = filepath.Join(cfg.WorktreeRoot, slugify(proj.Name), fmt.Sprintf("%s-%s-%s", slug, taskID[len(taskID)-4:], suffix))
			if err := worktree.CreateMultiRepo(proj.RepoPath, task.SubRepos, wtPath, branchName); err != nil {
				if task.WorkMode != "shared" {
					s.cleanupPartialRuns(proj.RepoPath, task.SubRepos, runs)
				}
				writeErr(w, http.StatusInternalServerError, fmt.Errorf("create multi-repo worktree for %s: %w", agentName, err))
				return
			}
		} else if task.BaseCommit != "" {
			// Isolated compare mode on single Git repo.
			suffix := fmt.Sprintf("%s-%d", agentName, existingCount+idx+1)
			branchName = fmt.Sprintf("aio/%s-%s/%s", slug, taskID[len(taskID)-4:], suffix)
			wtPath = filepath.Join(cfg.WorktreeRoot, slugify(proj.Name), fmt.Sprintf("%s-%s-%s", slug, taskID[len(taskID)-4:], suffix))
			if err := worktree.Create(proj.RepoPath, task.BaseCommit, wtPath, branchName); err != nil {
				if task.WorkMode != "shared" {
					s.cleanupPartialRuns(proj.RepoPath, task.SubRepos, runs)
				}
				writeErr(w, http.StatusInternalServerError, fmt.Errorf("create worktree for %s: %w", agentName, err))
				return
			}
		}

		execMode := s.resolveExecMode(agentName, req.ExecMode)
		initialSessionID := ""
		if execMode != "structured" {
			initialSessionID = preAssignSessionID(agentName)
		}
		preSnap := snapshotSessionIDs(agentName, wtPath, "")

		taskDir, artDir := s.ensureTaskDataDirs(task.ID)
		var cmdSpec adapter.CommandSpec
		if execMode != "structured" {
			cmdSpec, err = adp.BuildLaunch(adapter.LaunchSpec{
				WorkDir:      wtPath,
				Prompt:       req.Prompt,
				Model:        req.Model,
				Effort:       req.Effort,
				PermMode:     permMode,
				RunID:        runID,
				TaskID:       task.ID,
				TaskDir:      taskDir,
				ArtifactsDir: artDir,
				SockPath:     s.sockPath,
				SelfBin:      s.selfBin,
				SessionID:    initialSessionID,
			})
			if err != nil {
				if task.WorkMode != "shared" {
					s.cleanupPartialRuns(proj.RepoPath, task.SubRepos, runs)
				}
				if task.WorkMode != "shared" && branchName != "" && wtPath != proj.RepoPath {
					if len(task.SubRepos) > 0 {
						_ = worktree.RemoveMultiRepo(task.SubRepos, wtPath, branchName)
					} else {
						_ = worktree.Remove(proj.RepoPath, wtPath, branchName)
					}
				}
				writeErr(w, http.StatusInternalServerError, err)
				return
			}
			cmdSpec = s.prepareRunCommandSpec(agentName, req.MagpieModel, cmdSpec)
		}

		now := time.Now()
		runs = append(runs, protocol.Run{
			ID:           runID,
			TaskID:       taskID,
			ProjectID:    proj.ID,
			Agent:        agentName,
			Role:         strings.TrimSpace(req.Role),
			RoleDesc:     strings.TrimSpace(req.RoleDesc),
			Model:        req.Model,
			Effort:       req.Effort,
			MagpieModel:  strings.TrimSpace(req.MagpieModel),
			PermMode:     permMode,
			ExecMode:     execMode,
			SessionID:    initialSessionID,
			WorktreePath: wtPath,
			Branch:       branchName,
			Status:       protocol.StatusStarting,
			StartedAt:    now,
			UpdatedAt:    now,
		})
		specs = append(specs, cmdSpec)
		preSnaps = append(preSnaps, preSnap)
	}

	if err := s.store.AddRuns(runs); err != nil {
		if task.WorkMode != "shared" {
			s.cleanupPartialRuns(proj.RepoPath, task.SubRepos, runs)
		}
		writeErr(w, http.StatusInternalServerError, err)
		return
	}

	if task.WorkMode != "shared" && existingCount+len(runs) > 1 && task.Mode != "compare" {
		task.Mode = "compare"
		_ = s.store.UpdateTask(task)
	}

	hasPrompt := strings.TrimSpace(req.Prompt) != ""
	for i := range runs {
		if runs[i].ExecMode == "structured" {
			updated, err := s.startStructuredRun(runs[i], req.Prompt)
			if err != nil {
				now := time.Now()
				updated.Status = protocol.StatusError
				updated.StatusDetail = err.Error()
				updated.UpdatedAt = now
				updated.FinishedAt = &now
				_ = s.store.UpdateRun(updated)
			}
			runs[i] = updated
			continue
		}
		if _, err := s.pty.Start(runs[i].ID, specs[i]); err != nil {
			now := time.Now()
			runs[i].Status = protocol.StatusError
			runs[i].StatusDetail = err.Error()
			runs[i].UpdatedAt = now
			runs[i].FinishedAt = &now
			_ = s.store.UpdateRun(runs[i])
		} else {
			if hasPrompt {
				runs[i].Status = protocol.StatusRunning
				runs[i].StatusDetail = "started"
				_ = s.store.UpdateRun(runs[i])
			} else {
				runs[i].Status = protocol.StatusDone
				runs[i].StatusDetail = "ready"
				_ = s.store.UpdateRun(runs[i])
			}
			if runs[i].SessionID == "" {
				s.watchAndBindSession(runs[i].ID, runs[i].Agent, runs[i].WorktreePath, preSnaps[i])
			}
		}
	}

	s.broadcast(protocol.DaemonEvent{Type: "state_changed", At: time.Now()})
	writeJSON(w, http.StatusCreated, runs)
}

func (s *Server) handleDeleteRun(w http.ResponseWriter, r *http.Request) {
	id := r.PathValue("id")
	run, ok := s.store.GetRun(id)
	if !ok {
		writeErr(w, http.StatusNotFound, errors.New("run not found"))
		return
	}
	if err := s.detachWork("", "", run.ID); err != nil {
		writeErr(w, 409, err)
		return
	}
	s.cancelRoomWork(run)
	_ = s.proto.Remove(run.ID)
	_ = s.pty.Remove(run.ID)
	if wantsCleanSession(r) && run.SessionID != "" {
		_ = CleanCLISession(run.Agent, run.WorktreePath, run.SessionID, "")
	}
	if err := s.store.DeleteRun(run.ID); err != nil {
		writeErr(w, http.StatusInternalServerError, err)
		return
	}
	s.cleanupUnusedShell(run.WorktreePath)
	remaining := s.store.RunsByTask(run.TaskID)
	if len(remaining) == 0 {
		_ = s.store.DeleteTask(run.TaskID)
	} else if len(remaining) == 1 {
		if task, ok := s.store.GetTask(run.TaskID); ok && task.Mode == "compare" {
			task.Mode = "single"
			_ = s.store.UpdateTask(task)
		}
	}
	s.broadcast(protocol.DaemonEvent{Type: "state_changed", At: time.Now()})
	writeJSON(w, http.StatusOK, map[string]bool{"deleted": true})
}

func (s *Server) handleAckRun(w http.ResponseWriter, r *http.Request) {
	id := r.PathValue("id")
	run, ok := s.store.GetRun(id)
	if !ok {
		writeErr(w, http.StatusNotFound, errors.New("run not found"))
		return
	}
	if run.Status == protocol.StatusWaitingInput {
		next := protocol.StatusRunning
		if sess, ok := s.pty.Get(id); !ok || sess.IsClosed() {
			next = protocol.StatusStopped
		} else if run.Agent == "cursor" && run.StatusDetail == "title:waiting_user" {
			// Cursor's "Waiting for you" means idle waiting for next user turn, not actively running.
			next = protocol.StatusDone
		}
		s.handleRunStatusChange(id, next, "acknowledged", nil)
	}
	writeJSON(w, http.StatusOK, map[string]bool{"ok": true})
}

func (s *Server) handleStopRun(w http.ResponseWriter, r *http.Request) {
	id := r.PathValue("id")
	run, ok := s.store.GetRun(id)
	if !ok {
		writeErr(w, http.StatusNotFound, errors.New("run not found"))
		return
	}
	s.cancelRoomWork(run)
	_ = s.proto.Close(id)
	_ = s.pty.Stop(id)
	now := time.Now()
	run.Status = protocol.StatusStopped
	run.StatusDetail = "stopped by user"
	run.UpdatedAt = now
	run.FinishedAt = &now
	_ = s.store.UpdateRun(run)
	s.broadcast(protocol.DaemonEvent{Type: "state_changed", At: now})
	writeJSON(w, http.StatusOK, map[string]bool{"stopped": true})
}

func (s *Server) handleRestartRun(w http.ResponseWriter, r *http.Request) {
	id := r.PathValue("id")
	run, ok := s.store.GetRun(id)
	if !ok {
		writeErr(w, http.StatusNotFound, errors.New("run not found"))
		return
	}
	var req protocol.RestartRunRequest
	if r.Body != nil {
		_ = json.NewDecoder(r.Body).Decode(&req)
	}
	// Switching an active Codex member to YOLO also releases its outstanding
	// tool approvals. Restarting would discard the current turn and its queue.
	if req.PermMode == protocol.PermYolo && run.Agent == "codex" && run.ExecMode == "structured" &&
		(req.Mode == "" || req.Mode == "auto") && req.SessionID == "" && req.ExecMode == "" && s.proto.IsBusy(id) {
		updated, err := s.store.MutateRun(id, func(r *protocol.Run) error {
			r.PermMode = req.PermMode
			r.UpdatedAt = time.Now()
			return nil
		})
		if err != nil {
			writeErr(w, http.StatusInternalServerError, err)
			return
		}
		s.proto.UpdateConfig(id, updated.PermMode, updated.Model)
		updated, _ = s.store.GetRun(id)
		s.broadcast(protocol.DaemonEvent{Type: "run_status", RunID: id, Run: &updated, At: time.Now()})
		writeJSON(w, http.StatusOK, updated)
		return
	}
	switch req.PermMode {
	case protocol.PermDefault, protocol.PermAuto, protocol.PermPlan, protocol.PermYolo:
		run.PermMode = req.PermMode
	}
	targetExec := run.ExecMode
	if strings.TrimSpace(req.ExecMode) != "" {
		targetExec = s.resolveExecMode(run.Agent, req.ExecMode)
	} else if s.proto != nil && s.proto.Supports(run.Agent) {
		// Automatically upgrade legacy PTY runs to structured native protocol on restart / permission change.
		targetExec = "structured"
	}
	resumeMode := strings.TrimSpace(req.Mode)
	sessionID := strings.TrimSpace(req.SessionID)
	if resumeMode == "fresh" || sessionID != "" || targetExec != run.ExecMode || s.proto.IsBusy(id) {
		s.cancelRoomWork(run)
	}
	if targetExec == "structured" && s.proto.Supports(run.Agent) {
		_ = s.pty.Stop(id)
		_ = s.proto.Close(id)
		if resumeMode == "fresh" {
			run.SessionID = ""
		} else if sessionID != "" {
			run.SessionID = sessionID
		}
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
	if resumeMode == "" || resumeMode == "auto" {
		if run.SessionID != "" {
			resumeMode = "id"
			sessionID = run.SessionID
		} else {
			resumeMode = "last"
		}
	} else if resumeMode == "id" && sessionID == "" && run.SessionID != "" {
		sessionID = run.SessionID
	} else if resumeMode == "fresh" {
		sessionID = preAssignSessionID(run.Agent)
	}

	adp, err := s.registry.Get(run.Agent)
	if err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	_ = s.proto.Close(id)
	_ = s.pty.Stop(id)
	run.ExecMode = "pty"
	preSnap := snapshotSessionIDs(run.Agent, run.WorktreePath, "")

	taskDir, artDir := s.ensureTaskDataDirs(run.TaskID)
	cmdSpec, err := adp.BuildResume(adapter.LaunchSpec{
		WorkDir:      run.WorktreePath,
		Model:        run.Model,
		Effort:       run.Effort,
		PermMode:     run.PermMode,
		RunID:        run.ID,
		TaskID:       run.TaskID,
		TaskDir:      taskDir,
		ArtifactsDir: artDir,
		SockPath:     s.sockPath,
		SelfBin:      s.selfBin,
		ResumeMode:   resumeMode,
		SessionID:    sessionID,
	})
	if err != nil {
		writeErr(w, http.StatusInternalServerError, err)
		return
	}
	cmdSpec = s.prepareRunCommandSpec(run.Agent, run.MagpieModel, cmdSpec)
	if _, err := s.pty.Start(run.ID, cmdSpec); err != nil {
		writeErr(w, http.StatusInternalServerError, err)
		return
	}
	// Resumed sessions open idle at the CLI prompt until the user submits a new turn.
	run.Status = protocol.StatusDone
	run.StatusDetail = "resume:" + resumeMode
	if resumeMode == "fresh" || resumeMode == "picker" {
		run.SessionID = sessionID
	} else if sessionID != "" {
		run.SessionID = sessionID
	}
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

func (s *Server) handleRunSessions(w http.ResponseWriter, r *http.Request) {
	id := r.PathValue("id")
	run, ok := s.store.GetRun(id)
	if !ok {
		writeErr(w, http.StatusNotFound, errors.New("run not found"))
		return
	}
	projDir := ""
	if proj, ok := s.store.GetProject(run.ProjectID); ok {
		projDir = proj.RepoPath
	}
	sessions := ListCLISessions(run.Agent, run.WorktreePath, projDir, "", s.store.HomeDir())
	if sessions == nil {
		sessions = []protocol.CLISessionInfo{}
	}
	writeJSON(w, http.StatusOK, sessions)
}

func (s *Server) handleBindRunSession(w http.ResponseWriter, r *http.Request) {
	id := r.PathValue("id")
	run, ok := s.store.GetRun(id)
	if !ok {
		writeErr(w, http.StatusNotFound, errors.New("run not found"))
		return
	}
	var req protocol.BindSessionRequest
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	run.SessionID = strings.TrimSpace(req.SessionID)
	run.UpdatedAt = time.Now()
	if err := s.store.UpdateRun(run); err != nil {
		writeErr(w, http.StatusInternalServerError, err)
		return
	}
	s.broadcast(protocol.DaemonEvent{Type: "run_status", RunID: run.ID, Run: &run, At: run.UpdatedAt})
	writeJSON(w, http.StatusOK, run)
}

func (s *Server) handleEnsureShell(w http.ResponseWriter, r *http.Request) {
	var req protocol.EnsureShellRequest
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

	spec, shellLabel := buildPlainShellSpec(dir, "", ProxyEnvOverridesForAgent("", s.store.Config().Proxy))

	sum := md5.Sum([]byte(dir))
	shellID := "shell-" + hex.EncodeToString(sum[:5])
	if inst := strings.TrimSpace(req.Instance); inst != "" {
		safe := strings.Map(func(r rune) rune {
			if (r >= 'a' && r <= 'z') || (r >= 'A' && r <= 'Z') || (r >= '0' && r <= '9') || r == '-' || r == '_' {
				return r
			}
			return '-'
		}, inst)
		if safe != "" {
			shellID += "-" + safe
		}
	}

	if sess, ok := s.pty.Get(shellID); !ok || sess.IsClosed() {
		if _, err := s.pty.Start(shellID, spec); err != nil {
			writeErr(w, http.StatusInternalServerError, fmt.Errorf("start shell: %w", err))
			return
		}
	}

	writeJSON(w, http.StatusOK, protocol.EnsureShellResponse{
		ShellID: shellID,
		Dir:     dir,
		Shell:   shellLabel,
	})
}

func (s *Server) handleRevertRunFile(w http.ResponseWriter, r *http.Request) {
	id := r.PathValue("id")
	run, ok := s.store.GetRun(id)
	if !ok {
		writeErr(w, http.StatusNotFound, errors.New("run not found"))
		return
	}
	var req protocol.RevertFileRequest
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	rel := filepath.Clean(strings.TrimSpace(req.Path))
	if rel == "" || rel == "." || strings.HasPrefix(rel, "..") || filepath.IsAbs(rel) {
		writeErr(w, http.StatusBadRequest, errors.New("invalid relative file path"))
		return
	}
	baseDir := cleanAbs(run.WorktreePath)
	if baseDir == "" {
		writeErr(w, http.StatusBadRequest, errors.New("run has no worktree directory"))
		return
	}
	fullPath := filepath.Join(baseDir, rel)
	if !strings.HasPrefix(filepath.Clean(fullPath), filepath.Clean(baseDir)+string(os.PathSeparator)) {
		writeErr(w, http.StatusBadRequest, errors.New("path escapes worktree root"))
		return
	}
	if req.Untracked {
		if err := os.Remove(fullPath); err != nil && !os.IsNotExist(err) {
			writeErr(w, http.StatusInternalServerError, fmt.Errorf("remove untracked file: %w", err))
			return
		}
	} else {
		cmd := exec.Command("git", "-C", baseDir, "checkout", "HEAD", "--", rel)
		if out, err := cmd.CombinedOutput(); err != nil {
			// Fallback to removing untracked file if not in HEAD.
			if rErr := os.Remove(fullPath); rErr != nil {
				writeErr(w, http.StatusInternalServerError, fmt.Errorf("git revert failed: %s", strings.TrimSpace(string(out))))
				return
			}
		}
	}
	s.broadcast(protocol.DaemonEvent{Type: "state_changed", RunID: id, At: time.Now()})
	writeJSON(w, http.StatusOK, map[string]any{"ok": true, "path": rel})
}

func (s *Server) handleRunScreen(w http.ResponseWriter, r *http.Request) {
	id := r.PathValue("id")
	sess, ok := s.pty.Get(id)
	if !ok {
		writeErr(w, http.StatusNotFound, errors.New("no active pty session for run"))
		return
	}
	frame := sess.SnapshotScreen()
	writeJSON(w, http.StatusOK, protocol.PTYMessage{
		Type:   "screen",
		Data:   frame.ANSI,
		Cursor: &frame.Cursor,
	})
}

func (s *Server) handleQuotaProbe(w http.ResponseWriter, r *http.Request) {
	var req struct {
		RunID string `json:"run_id,omitempty"`
	}
	if r.Body != nil {
		_ = json.NewDecoder(r.Body).Decode(&req)
	}
	if req.RunID != "" {
		if run, ok := s.store.GetRun(req.RunID); ok {
			if sess, ok := s.pty.Get(req.RunID); ok && !sess.IsClosed() {
				cmdText := "/usage\r"
				if run.Agent == "codex" {
					cmdText = "/status\r"
				}
				_ = sess.WriteInput([]byte(cmdText))
			}
		}
	}
	if s.quota != nil {
		s.quota.Refresh()
		if req.RunID == "" {
			go s.quota.ProbeAllSilent(context.Background())
		}
		writeJSON(w, http.StatusOK, s.quota.Snapshot())
		return
	}
	writeJSON(w, http.StatusOK, []protocol.AgentQuota{})
}

func (s *Server) handleHookEvent(w http.ResponseWriter, r *http.Request) {
	var req protocol.HookEventRequest
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	if req.RunID == "" {
		writeErr(w, http.StatusBadRequest, errors.New("run_id required"))
		return
	}
	if sid := strings.TrimSpace(req.SessionID); sid != "" {
		if run, ok := s.store.GetRun(req.RunID); ok && run.SessionID != sid {
			run.SessionID = sid
			_ = s.store.UpdateRun(run)
		}
	}
	var st protocol.RunStatus
	switch strings.ToLower(req.Event) {
	case "waiting", "waiting_input", "notification":
		st = protocol.StatusWaitingInput
	case "done", "stop", "idle":
		st = protocol.StatusDone
	case "agy_idle":
		// Antigravity emits transient idle ticks during the first few seconds of a fresh `-i`
		// prompt launch before `working` begins. Suppress only that brief boot window; once
		// resumed, active, acknowledged, or past initial boot, `idle` always means done.
		run, ok := s.store.GetRun(req.RunID)
		if !ok || run.Status == protocol.StatusDone {
			writeJSON(w, http.StatusOK, map[string]bool{"ok": true})
			return
		}
		bootingWithPrompt := run.StatusDetail == "started" && time.Since(run.StartedAt) < 6*time.Second
		if bootingWithPrompt {
			writeJSON(w, http.StatusOK, map[string]bool{"ok": true})
			return
		}
		st = protocol.StatusDone
	case "running", "tool":
		st = protocol.StatusRunning
	case "error":
		st = protocol.StatusError
	default:
		st = protocol.StatusRunning
	}
	detail := req.Detail
	if detail == "" {
		detail = "hook:" + req.Event
	}
	s.handleRunStatusChange(req.RunID, st, detail, nil)
	writeJSON(w, http.StatusOK, map[string]bool{"ok": true})
}
