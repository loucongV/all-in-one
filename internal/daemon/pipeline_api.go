package daemon

import (
	"encoding/json"
	"errors"
	"fmt"
	"net/http"
	"strings"
	"time"

	"github.com/loucongV/all-in-one/internal/adapter"
	"github.com/loucongV/all-in-one/internal/protocol"
	"github.com/loucongV/all-in-one/internal/worktree"
)

func (s *Server) registerPipelineRoutes(mux *http.ServeMux) {
	mux.HandleFunc("POST /api/tasks/{id}/stage", s.handleSetTaskStage)
}

func (s *Server) handleSetTaskStage(w http.ResponseWriter, r *http.Request) {
	id := strings.TrimSpace(r.PathValue("id"))
	task, ok := s.store.GetTask(id)
	if !ok {
		writeErr(w, http.StatusNotFound, errors.New("task not found"))
		return
	}
	var req struct {
		Stage           *protocol.TaskStage `json:"stage"`
		AutoReviewAgent *string             `json:"auto_review_agent"`
	}
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	if req.Stage != nil {
		switch *req.Stage {
		case protocol.StagePlan, protocol.StageBuild, protocol.StageReview, protocol.StageApproval, protocol.StageDone, "":
			task.Stage = *req.Stage
		default:
			writeErr(w, http.StatusBadRequest, fmt.Errorf("invalid stage: %s", *req.Stage))
			return
		}
	}
	if req.AutoReviewAgent != nil {
		task.AutoReviewAgent = strings.TrimSpace(*req.AutoReviewAgent)
		if task.AutoReviewAgent == "" {
			task.ReviewedRunID = ""
		}
	}
	if err := s.store.UpdateTask(task); err != nil {
		writeErr(w, http.StatusInternalServerError, err)
		return
	}
	s.broadcast(protocol.DaemonEvent{Type: "state_changed", At: time.Now()})
	writeJSON(w, http.StatusOK, task)
}

func (s *Server) spawnQAReviewRun(task protocol.Task, sourceRun protocol.Run, qaAgent, extraPrompt string) (protocol.Run, error) {
	proj, ok := s.store.GetProject(task.ProjectID)
	if !ok {
		return protocol.Run{}, errors.New("project not found")
	}
	adp, err := s.registry.Get(qaAgent)
	if err != nil {
		return protocol.Run{}, err
	}

	wtPath := sourceRun.WorktreePath
	if wtPath == "" {
		wtPath = task.WorktreePath
	}
	if wtPath == "" {
		wtPath = proj.RepoPath
	}
	branch := sourceRun.Branch
	if branch == "" {
		branch = task.Branch
	}

	// Build concise diff context so the QA agent reviews the exact changed files right away.
	var diffFiles []string
	var ins, del int
	if len(task.SubRepos) > 0 && branch != "" {
		files, a, d, _, err := worktree.DiffMultiRepo(task.SubRepos, wtPath)
		if err == nil {
			ins, del = a, d
			for _, f := range files {
				diffFiles = append(diffFiles, f.Path)
			}
		}
	} else if task.BaseCommit != "" && wtPath != proj.RepoPath {
		files, a, d, _, err := worktree.DiffWorktree(wtPath, task.BaseCommit)
		if err == nil {
			ins, del = a, d
			for _, f := range files {
				diffFiles = append(diffFiles, f.Path)
			}
		}
	} else {
		files, a, d, _, _, err := worktree.DiffLocalWorkspace(wtPath)
		if err == nil {
			ins, del = a, d
			for _, f := range files {
				diffFiles = append(diffFiles, f.Path)
			}
		}
	}

	var pb strings.Builder
	pb.WriteString(fmt.Sprintf("你现在担任任务「%s」的独立 QA 代码审查员（只读审阅，请不要直接改写业务代码）。\n", task.Title))
	if strings.TrimSpace(task.Prompt) != "" {
		pb.WriteString("原始任务需求：" + strings.TrimSpace(task.Prompt) + "\n")
	}
	if len(diffFiles) > 0 {
		limit := len(diffFiles)
		if limit > 25 {
			limit = 25
		}
		pb.WriteString(fmt.Sprintf("当前变更共 %d 个文件 (+%d / -%d)：%s\n", len(diffFiles), ins, del, strings.Join(diffFiles[:limit], ", ")))
	}
	pb.WriteString("请检查当前工作区 git diff，按 [P0 阻断 / P1 重要 / P2 建议] 列出具体文件与行号问题、遗漏的边界条件与测试建议，最后单独一行输出 [VERDICT: PASS] 或 [VERDICT: BUG]。")
	if extraPrompt != "" {
		pb.WriteString("\n补充关注点：" + extraPrompt)
	}
	prompt := pb.String()

	runID := fmt.Sprintf("run-%d-qa-%s", time.Now().UnixNano(), qaAgent)
	initialSessionID := preAssignSessionID(qaAgent)
	preSnap := snapshotSessionIDs(qaAgent, wtPath, "")
	cmdSpec, err := adp.BuildLaunch(adapter.LaunchSpec{
		WorkDir:   wtPath,
		Prompt:    prompt,
		PermMode:  protocol.PermPlan,
		SessionID: initialSessionID,
		RunID:     runID,
		SockPath:  s.sockPath,
		SelfBin:   s.selfBin,
	})
	if err != nil {
		return protocol.Run{}, err
	}
	cmdSpec = s.prepareRunCommandSpec(qaAgent, cmdSpec)

	now := time.Now()
	qaRun := protocol.Run{
		ID:           runID,
		TaskID:       task.ID,
		ProjectID:    proj.ID,
		Agent:        qaAgent,
		Role:         "qa",
		PermMode:     protocol.PermPlan,
		SessionID:    initialSessionID,
		WorktreePath: wtPath,
		Branch:       branch,
		Status:       protocol.StatusStarting,
		StartedAt:    now,
		UpdatedAt:    now,
	}
	if err := s.store.AddRuns([]protocol.Run{qaRun}); err != nil {
		return protocol.Run{}, err
	}

	task.Stage = protocol.StageReview
	if sourceRun.ID != "" {
		task.ReviewedRunID = sourceRun.ID
	}
	_ = s.store.UpdateTask(task)

	if _, err := s.pty.Start(qaRun.ID, cmdSpec); err != nil {
		qaRun.Status = protocol.StatusError
		qaRun.StatusDetail = err.Error()
		qaRun.UpdatedAt = time.Now()
		_ = s.store.UpdateRun(qaRun)
	} else {
		qaRun.Status = protocol.StatusRunning
		qaRun.StatusDetail = "qa review started"
		_ = s.store.UpdateRun(qaRun)
		if qaRun.SessionID == "" {
			s.watchAndBindSession(qaRun.ID, qaRun.Agent, qaRun.WorktreePath, preSnap)
		}
	}

	s.broadcast(protocol.DaemonEvent{Type: "state_changed", At: time.Now()})
	return qaRun, nil
}

// maybeAdvanceTaskPipeline implements the Multica-inspired Build -> Auto QA Review -> Approval pipeline.
func (s *Server) maybeAdvanceTaskPipeline(run protocol.Run) {
	if run.Status != protocol.StatusDone {
		return
	}
	task, ok := s.store.GetTask(run.TaskID)
	if !ok || task.Archived {
		return
	}
	// A completed process alone says nothing about the review verdict.
	if run.Role == "qa" {
		return
	}
	if st, err := s.board.Read(); err == nil {
		for _, i := range st.Items {
			if i.Task == task.ID {
				return
			}
		}
	}
	// Non-QA builder finished: trigger auto-review if configured and not yet reviewed for this run.
	if task.AutoReviewAgent != "" && task.ReviewedRunID != run.ID {
		_, _ = s.spawnQAReviewRun(task, run, task.AutoReviewAgent, "")
	}
}
