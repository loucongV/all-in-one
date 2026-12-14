package daemon

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"net/http"
	"os"
	"path/filepath"
	"strings"
	"time"

	"github.com/loucongV/all-in-one/internal/adapter"
	"github.com/loucongV/all-in-one/internal/protocol"
	"github.com/loucongV/all-in-one/internal/store"
	"github.com/loucongV/all-in-one/internal/worktree"
)

func (s *Server) handleAddProject(w http.ResponseWriter, r *http.Request) {
	var req protocol.AddProjectRequest
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	if strings.TrimSpace(req.RepoPath) == "" {
		writeErr(w, http.StatusBadRequest, errors.New("repo_path is required"))
		return
	}
	info, err := worktree.InspectWorkspace(req.RepoPath)
	if err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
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
	name := strings.TrimSpace(req.Name)
	if name == "" {
		name = filepath.Base(info.Root)
	}
	proj := protocol.Project{
		ID:            "proj-" + shortID(),
		Name:          name,
		RepoPath:      info.Root,
		IsGitRepo:     info.IsGitRepo,
		IsMultiRepo:   isMulti,
		SubRepoCount:  subCount,
		DefaultAgents: req.DefaultAgents,
		CreatedAt:     time.Now(),
	}
	saved, err := s.store.AddProject(proj)
	if err != nil {
		writeErr(w, http.StatusInternalServerError, err)
		return
	}
	s.broadcast(protocol.DaemonEvent{Type: "state_changed", At: time.Now()})
	writeJSON(w, http.StatusCreated, saved)
}

func (s *Server) handleUpdateProject(w http.ResponseWriter, r *http.Request) {
	id := strings.TrimSpace(r.PathValue("id"))
	proj, ok := s.store.GetProject(id)
	if !ok {
		writeErr(w, http.StatusNotFound, errors.New("project not found"))
		return
	}
	var req protocol.UpdateProjectRequest
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	if req.Name != nil {
		name := strings.TrimSpace(*req.Name)
		if name == "" {
			writeErr(w, http.StatusBadRequest, errors.New("project name cannot be empty"))
			return
		}
		proj.Name = name
	}
	if req.Description != nil {
		proj.Description = strings.TrimSpace(*req.Description)
	}
	if req.DefaultWorkMode != nil {
		mode := strings.TrimSpace(*req.DefaultWorkMode)
		if mode != "" && mode != "shared" && mode != "local" && mode != "isolated" {
			writeErr(w, http.StatusBadRequest, errors.New("invalid default_work_mode"))
			return
		}
		proj.DefaultWorkMode = mode
	}
	if req.Team != nil {
		cleaned := make([]protocol.ProjectMember, 0, len(*req.Team))
		leadSet := false
		for i, m := range *req.Team {
			agent := strings.TrimSpace(m.Agent)
			if agent == "" {
				continue
			}
			mid := strings.TrimSpace(m.ID)
			if mid == "" {
				mid = fmt.Sprintf("pm-%s-%d", shortID(), i)
			}
			isLead := m.IsLead && !leadSet
			if isLead {
				leadSet = true
			}
			pm := m.PermMode
			if pm == "" {
				pm = protocol.PermDefault
			}
			cleaned = append(cleaned, protocol.ProjectMember{
				ID:           mid,
				Name:         strings.TrimSpace(m.Name),
				Agent:        agent,
				Role:         strings.TrimSpace(m.Role),
				RoleDesc:     strings.TrimSpace(m.RoleDesc),
				Model:        strings.TrimSpace(m.Model),
				Effort:       strings.TrimSpace(m.Effort),
				PermMode:     pm,
				IsLead:       isLead,
				PromptPrefix: strings.TrimSpace(m.PromptPrefix),
			})
		}
		proj.Team = cleaned
	}
	if req.StandardsNote != nil {
		proj.StandardsNote = strings.TrimSpace(*req.StandardsNote)
	}
	if req.StandardsFiles != nil {
		proj.StandardsFiles = normalizeStandardsFiles(*req.StandardsFiles)
	}
	if err := s.store.UpdateProject(proj); err != nil {
		writeErr(w, http.StatusInternalServerError, err)
		return
	}
	s.broadcast(protocol.DaemonEvent{Type: "state_changed", At: time.Now()})
	writeJSON(w, http.StatusOK, proj)
}

func (s *Server) handleDeleteProject(w http.ResponseWriter, r *http.Request) {
	id := r.PathValue("id")
	proj, ok := s.store.GetProject(id)
	if !ok {
		writeErr(w, http.StatusNotFound, errors.New("project not found"))
		return
	}
	if err := s.detachWork(id, "", ""); err != nil {
		writeErr(w, 409, err)
		return
	}
	snap := s.store.Snapshot(nil)
	cleanSession := wantsCleanSession(r)
	var dirsToCheck []string
	dirsToCheck = append(dirsToCheck, proj.RepoPath)
	for _, run := range snap.Runs {
		if run.ProjectID == id {
			s.cancelRoomWork(run)
			_ = s.proto.Remove(run.ID)
			_ = s.pty.Remove(run.ID)
			if cleanSession && run.SessionID != "" {
				_ = CleanCLISession(run.Agent, run.WorktreePath, run.SessionID, "")
			}
			dirsToCheck = append(dirsToCheck, run.WorktreePath)

		}
	}
	if err := s.store.DeleteProject(id); err != nil {
		writeErr(w, http.StatusInternalServerError, err)
		return
	}
	for _, d := range dirsToCheck {
		s.cleanupUnusedShell(d)
	}
	s.broadcast(protocol.DaemonEvent{Type: "state_changed", At: time.Now()})
	writeJSON(w, http.StatusOK, map[string]bool{"deleted": true})
}

func (s *Server) ensureScratchDir() (string, error) {
	home, err := os.UserHomeDir()
	if err != nil || strings.TrimSpace(home) == "" {
		home = os.TempDir()
	}
	dir := filepath.Join(home, ".aio", "scratch")
	if err := os.MkdirAll(dir, 0o755); err != nil {
		return "", err
	}
	return dir, nil
}

func (s *Server) handleCreateTask(w http.ResponseWriter, r *http.Request) {
	var req protocol.CreateTaskRequest
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}

	created, status, err := s.createTask(r.Context(), req)
	if err != nil {
		writeErr(w, status, err)
		return
	}
	writeJSON(w, status, created)
}

func (s *Server) createTask(ctx context.Context, req protocol.CreateTaskRequest) (protocol.CreateTaskResponse, int, error) {
	isFreeChat := req.FreeChat || strings.TrimSpace(req.ProjectID) == ""
	var proj protocol.Project
	var repoInfo worktree.RepoInfo
	var subRepos []protocol.SubRepoRef
	var isMultiRepo, supportsWT bool

	if isFreeChat {
		scratchDir, err := s.ensureScratchDir()
		if err != nil {
			return protocol.CreateTaskResponse{}, http.StatusInternalServerError, fmt.Errorf("prepare scratch dir: %w", err)
		}
		proj = protocol.Project{ID: "", Name: "", RepoPath: scratchDir}
	} else {
		var ok bool
		proj, ok = s.store.GetProject(req.ProjectID)
		if !ok {
			return protocol.CreateTaskResponse{}, http.StatusNotFound, errors.New("project not found")
		}
		var err error
		repoInfo, err = worktree.InspectWorkspace(proj.RepoPath)
		if err != nil {
			return protocol.CreateTaskResponse{}, http.StatusBadRequest, err
		}
		if !repoInfo.IsGitRepo {
			subRepos = worktree.InspectSubRepos(repoInfo.Root)
		}
		isMultiRepo = !repoInfo.IsGitRepo && len(subRepos) > 0
		supportsWT = repoInfo.IsGitRepo || isMultiRepo

		if repoInfo.IsGitRepo != proj.IsGitRepo || isMultiRepo != proj.IsMultiRepo || len(subRepos) != proj.SubRepoCount {
			proj.IsGitRepo = repoInfo.IsGitRepo
			proj.IsMultiRepo = isMultiRepo
			proj.SubRepoCount = len(subRepos)
			_ = s.store.UpdateProject(proj)
		}
	}

	members := req.Members
	if len(members) == 0 {
		for _, a := range req.Agents {
			if name := strings.TrimSpace(a); name != "" {
				members = append(members, protocol.CreateTaskMember{
					Agent:  name,
					Role:   strings.TrimSpace(req.Role),
					Effort: req.Effort,
				})
			}
		}
	}
	// Inherit the project's fixed team automatically when no explicit members are passed.
	if len(members) == 0 && !isFreeChat && len(proj.Team) > 0 {
		for _, tm := range proj.Team {
			members = append(members, protocol.CreateTaskMember{
				Agent:    tm.Agent,
				Role:     tm.Role,
				RoleDesc: tm.RoleDesc,
				Model:    tm.Model,
				Effort:   tm.Effort,
				PermMode: tm.PermMode,
				IsLead:   tm.IsLead,
			})
		}
	}
	if len(members) == 0 {
		return protocol.CreateTaskResponse{}, http.StatusBadRequest, errors.New("at least one agent must be selected")
	}

	for _, member := range members {
		model := strings.TrimSpace(member.Model)
		if model == "" {
			model = strings.TrimSpace(req.Model)
		}
		if err := s.validateModelEffort(ctx, strings.TrimSpace(member.Agent), model, member.Effort); err != nil {
			return protocol.CreateTaskResponse{}, http.StatusBadRequest, err
		}
	}

	title := strings.TrimSpace(req.Title)
	if title == "" {
		if isFreeChat {
			title = "新对话"
		} else {
			title = "新会话"
		}
	}
	taskID := "task-" + shortID()
	slug := slugify(title)
	mode := "single"
	if len(members) > 1 {
		mode = "compare"
	}
	permMode := req.PermMode
	if permMode == "" {
		permMode = protocol.PermDefault
	}

	workMode := req.WorkMode
	if workMode == "" && !isFreeChat && proj.DefaultWorkMode != "" && (proj.DefaultWorkMode == "local" || supportsWT) {
		workMode = proj.DefaultWorkMode
	}
	if isFreeChat {
		workMode = "local"
	} else {
		switch workMode {
		case "worktree":
			workMode = "isolated"
		case "shared", "isolated":
			if !supportsWT {
				return protocol.CreateTaskResponse{}, http.StatusBadRequest, errors.New("当前目录及其子目录均不含 Git 仓库，仅支持 local（直连原目录）模式")
			}
		case "local":
			// Explicitly local.
		default:
			if supportsWT {
				if len(members) > 1 {
					workMode = "isolated"
				} else {
					workMode = "shared"
				}
			} else {
				workMode = "local"
			}
		}
	}

	baseBranch := ""
	baseCommit := ""
	var taskSubRepos []protocol.SubRepoRef
	sharedWTPath := ""
	sharedBranch := ""
	cfg := s.store.Config()

	if isFreeChat {
		sharedWTPath = proj.RepoPath
	} else if workMode == "shared" || workMode == "isolated" {
		if repoInfo.IsGitRepo {
			baseBranch = repoInfo.Branch
			baseCommit = repoInfo.HeadCommit
		} else if isMultiRepo {
			taskSubRepos = subRepos
			baseBranch = fmt.Sprintf("multi(%d repos)", len(subRepos))
		}
	}
	if workMode == "shared" {
		sharedBranch = fmt.Sprintf("aio/%s-%s", slug, taskID[len(taskID)-4:])
		sharedWTPath = filepath.Join(cfg.WorktreeRoot, slugify(proj.Name), fmt.Sprintf("%s-%s", slug, taskID[len(taskID)-4:]))
		var wtErr error
		if len(taskSubRepos) > 0 {
			wtErr = worktree.CreateMultiRepo(proj.RepoPath, taskSubRepos, sharedWTPath, sharedBranch)
		} else {
			wtErr = worktree.Create(proj.RepoPath, repoInfo.HeadCommit, sharedWTPath, sharedBranch)
		}
		if wtErr != nil {
			return protocol.CreateTaskResponse{}, http.StatusInternalServerError, fmt.Errorf("create shared worktree: %w", wtErr)
		}
	}

	task := protocol.Task{
		ID:           taskID,
		GroupID:      strings.TrimSpace(req.GroupID),
		ProjectID:    proj.ID,
		Title:        title,
		Mode:         mode,
		FreeChat:     isFreeChat,
		WorkMode:     workMode,
		WorktreePath: sharedWTPath,
		Branch:       sharedBranch,
		BaseBranch:   baseBranch,
		BaseCommit:   baseCommit,
		SubRepos:     taskSubRepos,
		Prompt:       req.Prompt,
		CreatedAt:    time.Now(),
	}

	runs := make([]protocol.Run, 0, len(members))
	specs := make([]adapter.CommandSpec, 0, len(members))
	preSnaps := make([]map[string]struct{}, 0, len(members))

	removeWT := func(wtPath, branch string) {
		if len(taskSubRepos) > 0 {
			_ = worktree.RemoveMultiRepo(taskSubRepos, wtPath, branch)
		} else {
			_ = worktree.Remove(proj.RepoPath, wtPath, branch)
		}
	}

	for idx, mem := range members {
		model := strings.TrimSpace(mem.Model)
		if model == "" {
			model = strings.TrimSpace(req.Model)
		}
		agentName := strings.TrimSpace(mem.Agent)
		adp, err := s.registry.Get(agentName)
		if err != nil {
			s.cleanupPartialRuns(proj.RepoPath, taskSubRepos, runs)
			if sharedWTPath != "" && workMode == "shared" {
				removeWT(sharedWTPath, sharedBranch)
			}
			return protocol.CreateTaskResponse{}, http.StatusBadRequest, err
		}
		runID := fmt.Sprintf("run-%s-%s", agentName, shortID())
		if mem.IsLead && task.LeadRunID == "" {
			task.LeadRunID = runID
		}

		wtPath := proj.RepoPath
		branchName := ""
		switch workMode {
		case "shared":
			wtPath = sharedWTPath
			branchName = sharedBranch
		case "isolated":
			suffix := agentName
			if idx > 0 {
				suffix = fmt.Sprintf("%s-%d", agentName, idx+1)
			}
			branchName = fmt.Sprintf("aio/%s-%s/%s", slug, taskID[len(taskID)-4:], suffix)
			wtPath = filepath.Join(cfg.WorktreeRoot, slugify(proj.Name), fmt.Sprintf("%s-%s-%s", slug, taskID[len(taskID)-4:], suffix))

			var wtErr error
			if len(taskSubRepos) > 0 {
				wtErr = worktree.CreateMultiRepo(proj.RepoPath, taskSubRepos, wtPath, branchName)
			} else {
				wtErr = worktree.Create(proj.RepoPath, repoInfo.HeadCommit, wtPath, branchName)
			}
			if wtErr != nil {
				s.cleanupPartialRuns(proj.RepoPath, taskSubRepos, runs)
				return protocol.CreateTaskResponse{}, http.StatusInternalServerError, fmt.Errorf("create worktree for %s: %w", agentName, wtErr)
			}
		}

		memberPerm := mem.PermMode
		if memberPerm == "" {
			memberPerm = permMode
		}
		execMode := s.resolveExecMode(agentName, req.ExecMode)
		initialSessionID := ""
		if execMode != "structured" {
			initialSessionID = preAssignSessionID(agentName)
		}
		preSnap := snapshotSessionIDs(agentName, wtPath, "")

		taskDir, artDir := s.ensureTaskDataDirs(taskID)
		var cmdSpec adapter.CommandSpec
		if execMode != "structured" {
			cmdSpec, err = adp.BuildLaunch(adapter.LaunchSpec{
				WorkDir:      wtPath,
				Prompt:       req.Prompt,
				Model:        model,
				Effort:       mem.Effort,
				PermMode:     memberPerm,
				RunID:        runID,
				TaskID:       taskID,
				TaskDir:      taskDir,
				ArtifactsDir: artDir,
				SockPath:     s.sockPath,
				SelfBin:      s.selfBin,
				SessionID:    initialSessionID,
			})
			if err != nil {
				s.cleanupPartialRuns(proj.RepoPath, taskSubRepos, runs)
				if workMode == "isolated" && branchName != "" && wtPath != proj.RepoPath {
					removeWT(wtPath, branchName)
				}
				if sharedWTPath != "" && workMode == "shared" {
					removeWT(sharedWTPath, sharedBranch)
				}
				return protocol.CreateTaskResponse{}, http.StatusInternalServerError, err
			}
			cmdSpec = s.prepareRunCommandSpec(agentName, req.MagpieModel, cmdSpec)
		}

		now := time.Now()
		runs = append(runs, protocol.Run{
			ID:           runID,
			TaskID:       taskID,
			ProjectID:    proj.ID,
			Agent:        agentName,
			Role:         strings.TrimSpace(mem.Role),
			RoleDesc:     strings.TrimSpace(mem.RoleDesc),
			Model:        model,
			Effort:       mem.Effort,
			MagpieModel:  strings.TrimSpace(req.MagpieModel),
			PermMode:     memberPerm,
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

	if err := s.store.AddTask(task, runs); err != nil {
		s.cleanupPartialRuns(proj.RepoPath, taskSubRepos, runs)
		return protocol.CreateTaskResponse{}, taskEditStatus(err), err
	}

	// Spawn all selected agent sessions concurrently (structured protocol or PTY).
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
				// Launched interactively without an initial prompt -> idle/ready until user submits.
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
	return protocol.CreateTaskResponse{Task: task, Runs: runs}, http.StatusCreated, nil
}

func (s *Server) cleanupPartialRuns(repoPath string, subRepos []protocol.SubRepoRef, runs []protocol.Run) {
	seen := make(map[string]bool)
	for _, r := range runs {
		if r.Branch != "" && r.WorktreePath != repoPath && !seen[r.WorktreePath] {
			seen[r.WorktreePath] = true
			if len(subRepos) > 0 {
				_ = worktree.RemoveMultiRepo(subRepos, r.WorktreePath, r.Branch)
			} else {
				_ = worktree.Remove(repoPath, r.WorktreePath, r.Branch)
			}
		}
	}
}

func writeTaskEditError(w http.ResponseWriter, err error) {
	writeErr(w, taskEditStatus(err), err)
}

func taskEditStatus(err error) int {
	switch err {
	case store.ErrGroupNotFound, store.ErrTaskNotFound:
		return http.StatusNotFound
	case store.ErrGroupName, store.ErrTaskLead:
		return http.StatusBadRequest
	case store.ErrGroupExists:
		return http.StatusConflict
	default:
		return http.StatusInternalServerError
	}
}

func (s *Server) handleRenameTask(w http.ResponseWriter, r *http.Request) {
	id := r.PathValue("id")
	var req protocol.RenameTaskRequest
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	roomChange := strings.TrimSpace(req.Title) != "" || req.LeadRunID != nil
	if !roomChange && req.GroupID == nil && req.Pinned == nil {
		writeErr(w, http.StatusBadRequest, errors.New("未提供需要更新的字段"))
		return
	}
	task, err := s.store.PatchTask(id, req)
	if err != nil {
		writeTaskEditError(w, err)
		return
	}
	s.broadcast(protocol.DaemonEvent{Type: "state_changed", At: time.Now()})
	if roomChange {
		s.broadcast(protocol.DaemonEvent{Type: "room_updated", Msg: id, At: time.Now()})
	}
	writeJSON(w, http.StatusOK, task)
}

func (s *Server) handleTaskGroup(w http.ResponseWriter, r *http.Request) {
	var req struct {
		Name   string `json:"name"`
		TaskID string `json:"task_id"`
	}
	if r.Method != http.MethodDelete {
		if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
			writeErr(w, http.StatusBadRequest, err)
			return
		}
	}
	group := protocol.TaskGroup{ID: r.PathValue("id"), Name: strings.TrimSpace(req.Name)}
	status := http.StatusOK
	var err error
	switch r.Method {
	case http.MethodPost:
		status = http.StatusCreated
		group.ID = "group-" + shortID()
		err = s.store.CreateTaskGroup(group, strings.TrimSpace(req.TaskID))
	case http.MethodPatch:
		err = s.store.RenameTaskGroup(group)
	case http.MethodDelete:
		err = s.store.DeleteTaskGroup(group.ID)
	}
	if err != nil {
		writeTaskEditError(w, err)
		return
	}
	s.broadcast(protocol.DaemonEvent{Type: "state_changed", At: time.Now()})
	writeJSON(w, status, group)
}

func (s *Server) handleUpdateRun(w http.ResponseWriter, r *http.Request) {
	id := strings.TrimSpace(r.PathValue("id"))
	run, ok := s.store.GetRun(id)
	if !ok {
		writeErr(w, http.StatusNotFound, errors.New("run not found"))
		return
	}
	var req protocol.UpdateRunRequest
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	model := run.Model
	if req.Model != nil {
		model = strings.TrimSpace(*req.Model)
	}
	if req.Effort != nil {
		if err := s.validateModelEffort(r.Context(), run.Agent, model, strings.TrimSpace(*req.Effort)); err != nil {
			writeErr(w, http.StatusBadRequest, err)
			return
		}
	}
	changedModel := errors.New("成员模型已更改，请重新选择强度")
	run, err := s.store.MutateRun(id, func(latest *protocol.Run) error {
		if req.Effort != nil && req.Model == nil && latest.Model != model {
			return changedModel
		}
		if req.Model != nil && latest.Model != model {
			latest.Model, latest.Effort = model, ""
		}
		if req.Effort != nil {
			latest.Effort = strings.TrimSpace(*req.Effort)
		}
		if req.Role != nil {
			latest.Role = strings.TrimSpace(*req.Role)
		}
		if req.RoleDesc != nil {
			latest.RoleDesc = strings.TrimSpace(*req.RoleDesc)
		}
		latest.UpdatedAt = time.Now()
		return nil
	})
	if err != nil {
		status := http.StatusInternalServerError
		if errors.Is(err, changedModel) {
			status = http.StatusConflict
		}
		writeErr(w, status, err)
		return
	}
	s.broadcast(protocol.DaemonEvent{Type: "state_changed", At: time.Now()})
	if run.TaskID != "" {
		s.broadcast(protocol.DaemonEvent{Type: "room_updated", Msg: run.TaskID, At: time.Now()})
	}
	writeJSON(w, http.StatusOK, run)
}

func (s *Server) handleDeleteTask(w http.ResponseWriter, r *http.Request) {
	id := r.PathValue("id")
	_, ok := s.store.GetTask(id)
	if !ok {
		writeErr(w, http.StatusNotFound, errors.New("task not found"))
		return
	}
	if err := s.detachWork("", id, ""); err != nil {
		writeErr(w, 409, err)
		return
	}
	runs := s.store.RunsByTask(id)
	cleanSession := wantsCleanSession(r)
	var dirsToCheck []string
	for _, run := range runs {
		s.cancelRoomWork(run)
		_ = s.proto.Remove(run.ID)
		_ = s.pty.Remove(run.ID)
		if cleanSession && run.SessionID != "" {
			_ = CleanCLISession(run.Agent, run.WorktreePath, run.SessionID, "")
		}
		dirsToCheck = append(dirsToCheck, run.WorktreePath)
	}
	if err := s.store.DeleteTask(id); err != nil {
		writeErr(w, http.StatusInternalServerError, err)
		return
	}
	for _, d := range dirsToCheck {
		s.cleanupUnusedShell(d)
	}
	s.broadcast(protocol.DaemonEvent{Type: "state_changed", At: time.Now()})
	writeJSON(w, http.StatusOK, map[string]bool{"deleted": true})
}

func (s *Server) handleTaskDiff(w http.ResponseWriter, r *http.Request) {
	id := r.PathValue("id")
	task, ok := s.store.GetTask(id)
	if !ok {
		writeErr(w, http.StatusNotFound, errors.New("task not found"))
		return
	}
	runs := s.store.RunsByTask(id)
	summaries := make([]protocol.RunDiffSummary, 0, len(runs))
	for _, run := range runs {
		end := time.Now()
		if run.FinishedAt != nil {
			end = *run.FinishedAt
		}
		summary := protocol.RunDiffSummary{
			RunID:        run.ID,
			Agent:        run.Agent,
			Status:       run.Status,
			Branch:       run.Branch,
			WorktreePath: run.WorktreePath,
			ElapsedSec:   int64(end.Sub(run.StartedAt).Seconds()),
		}
		if len(task.SubRepos) > 0 && run.Branch != "" {
			files, ins, del, diffText, err := worktree.DiffMultiRepo(task.SubRepos, run.WorktreePath)
			if err != nil {
				summary.Error = err.Error()
			} else {
				summary.Files = files
				summary.FilesChanged = len(files)
				summary.Insertions = ins
				summary.Deletions = del
				summary.DiffText = diffText
			}
		} else if task.BaseCommit != "" {
			files, ins, del, diffText, err := worktree.DiffWorktree(run.WorktreePath, task.BaseCommit)
			if err != nil {
				summary.Error = err.Error()
			} else {
				summary.Files = files
				summary.FilesChanged = len(files)
				summary.Insertions = ins
				summary.Deletions = del
				summary.DiffText = diffText
			}
		} else {
			files, ins, del, diffText, repoCount, err := worktree.DiffLocalWorkspace(run.WorktreePath)
			if err != nil {
				summary.Error = err.Error()
			} else {
				summary.Files = files
				summary.FilesChanged = len(files)
				summary.Insertions = ins
				summary.Deletions = del
				summary.DiffText = diffText
				if repoCount == 0 {
					summary.Error = "该目录下未检测到任何 Git 仓库"
				}
			}
		}
		summaries = append(summaries, summary)
	}
	writeJSON(w, http.StatusOK, protocol.TaskDiffResponse{
		TaskID:     task.ID,
		BaseBranch: task.BaseBranch,
		BaseCommit: task.BaseCommit,
		Runs:       summaries,
	})
}

func (s *Server) handleAdoptTask(w http.ResponseWriter, r *http.Request) {
	id := r.PathValue("id")
	task, ok := s.store.GetTask(id)
	if !ok {
		writeErr(w, http.StatusNotFound, errors.New("task not found"))
		return
	}
	proj, ok := s.store.GetProject(task.ProjectID)
	if !ok {
		writeErr(w, http.StatusNotFound, errors.New("project not found"))
		return
	}
	if task.BaseCommit == "" && len(task.SubRepos) == 0 {
		writeErr(w, http.StatusBadRequest, errors.New("当前任务处于直连原目录模式（或无 Git 仓库），无需分支合并采纳"))
		return
	}
	var req protocol.AdoptTaskRequest
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	runs := s.store.RunsByTask(id)
	var winner *protocol.Run
	seenWT := make(map[string]bool)
	targets := make([]worktree.RunCleanupTarget, 0, len(runs))
	for i := range runs {
		if runs[i].ID == req.WinnerRunID {
			winner = &runs[i]
		}
		if runs[i].WorktreePath != "" && !seenWT[runs[i].WorktreePath] {
			seenWT[runs[i].WorktreePath] = true
			targets = append(targets, worktree.RunCleanupTarget{
				WorktreePath: runs[i].WorktreePath,
				Branch:       runs[i].Branch,
			})
		}
	}
	if winner == nil {
		writeErr(w, http.StatusBadRequest, errors.New("winner_run_id not found in task"))
		return
	}

	if err := s.checkAdoption(task, runs); err != nil {
		writeErr(w, 409, err)
		return
	}
	// Stop all running agent processes first so worktrees aren't actively written during merge/cleanup.
	for _, run := range runs {
		s.cancelRoomWork(run)
		_ = s.proto.Close(run.ID)
		_ = s.pty.Stop(run.ID)
	}

	strategy := req.Strategy
	if strategy == "" {
		strategy = protocol.MergeSquash
	}
	commitMsg := strings.TrimSpace(req.CommitMsg)
	if commitMsg == "" {
		commitMsg = fmt.Sprintf("feat(%s): adopt %s result for %s", proj.Name, winner.Agent, task.Title)
	}

	var (
		cleaned      int
		warnings     []string
		adoptErr     error
		targetBranch = task.BaseBranch
	)
	if len(task.SubRepos) > 0 {
		var mergedRepos []string
		cleaned, mergedRepos, warnings, adoptErr = worktree.AdoptMultiRepo(
			task.SubRepos,
			winner.WorktreePath,
			winner.Branch,
			strategy,
			commitMsg,
			targets,
		)
		if len(mergedRepos) > 0 {
			targetBranch = strings.Join(mergedRepos, ", ")
		} else {
			targetBranch = "无改动子仓"
		}
	} else {
		cleaned, warnings, adoptErr = worktree.Adopt(
			proj.RepoPath,
			task.BaseBranch,
			winner.WorktreePath,
			winner.Branch,
			strategy,
			commitMsg,
			targets,
		)
	}
	if adoptErr != nil {
		writeErr(w, http.StatusConflict, adoptErr)
		return
	}

	task.WinnerRunID = winner.ID
	task.Archived = true
	_ = s.store.UpdateTask(task)

	// Delete task record after successful adoption + cleanup so sidebar stays focused on active work.
	_ = s.store.DeleteTask(task.ID)
	s.broadcast(protocol.DaemonEvent{Type: "state_changed", Msg: "adopted " + winner.Agent, At: time.Now()})

	writeJSON(w, http.StatusOK, protocol.AdoptTaskResponse{
		MergedBranch:     winner.Branch,
		TargetBranch:     targetBranch,
		Strategy:         string(strategy),
		CleanedWorktrees: cleaned,
		Warnings:         warnings,
	})
}

// Legacy adoption is an explicit user action. Board delivery never merges a branch.
func (s *Server) checkAdoption(task protocol.Task, runs []protocol.Run) error {
	st, err := s.board.Read()
	if err != nil {
		return err
	}
	for _, item := range st.Items {
		if item.Task == task.ID {
			return errors.New("工作台任务保留开发分支，请亲自在 Git 中合并，禁止旧采纳流程自动清理")
		}
	}
	for _, run := range runs {
		if run.Branch == "" || !strings.HasPrefix(run.Branch, "aio/") {
			return errors.New("无法确认工作区归属")
		}
		paths := []string{run.WorktreePath}
		if len(task.SubRepos) > 0 {
			paths = nil
			for _, sub := range task.SubRepos {
				paths = append(paths, filepath.Join(run.WorktreePath, sub.RelPath))
			}
		}
		for _, path := range paths {
			info, err := worktree.InspectRepo(path)
			if err != nil || info.Branch != run.Branch {
				return fmt.Errorf("工作区已变更，已停止采纳和清理 %s", path)
			}
		}
	}
	return nil
}
