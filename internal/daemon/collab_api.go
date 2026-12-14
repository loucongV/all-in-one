package daemon

import (
	"encoding/json"
	"errors"
	"fmt"
	"net/http"
	"os"
	"os/exec"
	"path/filepath"
	"slices"
	"strings"
	"time"

	"github.com/loucongV/all-in-one/internal/protocol"
	"github.com/loucongV/all-in-one/internal/worktree"
)

func (s *Server) registerCollabRoutes(mux *http.ServeMux) {
	mux.HandleFunc("GET /api/tasks/{id}/assignments", s.handleListAssignments)
	mux.HandleFunc("POST /api/tasks/{id}/assignments", s.handleClaimAssignment)
	mux.HandleFunc("PATCH /api/tasks/{id}/assignments/{aid}", s.handleUpdateAssignment)
	mux.HandleFunc("DELETE /api/tasks/{id}/assignments/{aid}", s.handleDeleteAssignment)
	mux.HandleFunc("POST /api/tasks/{id}/review", s.handleCrossReview)
	mux.HandleFunc("POST /api/tasks/{id}/handoff-card", s.handleHandoffCard)
	mux.HandleFunc("POST /api/tasks/{id}/runs/{runId}/isolate", s.handleIsolateRunWorktree)
}

func (s *Server) taskAssignmentsPath(taskID string) string {
	return filepath.Join(s.taskDataDir(taskID), "assignments.json")
}

func (s *Server) loadAssignmentsLocked(taskID string) []protocol.TaskAssignment {
	raw, err := os.ReadFile(s.taskAssignmentsPath(taskID))
	if err != nil || len(raw) == 0 {
		return []protocol.TaskAssignment{}
	}
	var list []protocol.TaskAssignment
	if json.Unmarshal(raw, &list) != nil {
		return []protocol.TaskAssignment{}
	}
	return list
}

func (s *Server) saveAssignmentsLocked(taskID string, list []protocol.TaskAssignment) error {
	s.ensureTaskDataDirs(taskID)
	raw, err := json.MarshalIndent(list, "", "  ")
	if err != nil {
		return err
	}
	tmp := s.taskAssignmentsPath(taskID) + ".tmp"
	if err := os.WriteFile(tmp, raw, 0o644); err != nil {
		return err
	}
	return os.Rename(tmp, s.taskAssignmentsPath(taskID))
}

func (s *Server) handleListAssignments(w http.ResponseWriter, r *http.Request) {
	taskID := strings.TrimSpace(r.PathValue("id"))
	if _, ok := s.store.GetTask(taskID); !ok {
		writeErr(w, http.StatusNotFound, errors.New("task not found"))
		return
	}
	s.roomMu.Lock()
	items := s.loadAssignmentsLocked(taskID)
	s.roomMu.Unlock()
	writeJSON(w, http.StatusOK, map[string]any{"assignments": items})
}

// handleClaimAssignment atomically claims a scope/subtask for one member,
// rejecting overlapping active claims to prevent duplicate execution.
func (s *Server) handleClaimAssignment(w http.ResponseWriter, r *http.Request) {
	taskID := strings.TrimSpace(r.PathValue("id"))
	if _, ok := s.store.GetTask(taskID); !ok {
		writeErr(w, http.StatusNotFound, errors.New("task not found"))
		return
	}
	var req struct {
		Title      string `json:"title"`
		Scope      string `json:"scope"`
		OwnerRunID string `json:"owner_run_id"`
		Note       string `json:"note"`
	}
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	title := strings.TrimSpace(req.Title)
	scope := strings.TrimSpace(req.Scope)
	if title == "" {
		writeErr(w, http.StatusBadRequest, errors.New("分工标题不能为空"))
		return
	}
	run, ok := s.store.GetRun(strings.TrimSpace(req.OwnerRunID))
	if !ok || run.TaskID != taskID {
		writeErr(w, http.StatusBadRequest, errors.New("指定的负责成员不在当前会话中"))
		return
	}

	s.roomMu.Lock()
	defer s.roomMu.Unlock()
	list := s.loadAssignmentsLocked(taskID)
	for _, existing := range list {
		if existing.Status == "done" {
			continue
		}
		sameTitle := strings.EqualFold(existing.Title, title)
		sameScope := scope != "" && existing.Scope != "" && strings.EqualFold(existing.Scope, scope)
		if (sameTitle || sameScope) && existing.OwnerRunID != run.ID {
			writeErr(w, http.StatusConflict, fmt.Errorf("范围「%s」已由 %s 认领，避免重复修改", firstNonEmpty(scope, title), existing.OwnerLabel))
			return
		}
	}
	now := time.Now()
	item := protocol.TaskAssignment{
		ID:           "asg-" + shortID(),
		TaskID:       taskID,
		Title:        title,
		Scope:        scope,
		OwnerRunID:   run.ID,
		OwnerLabel:   runDisplayLabel(run),
		Status:       "in_progress",
		WorktreePath: run.WorktreePath,
		Branch:       run.Branch,
		Note:         strings.TrimSpace(req.Note),
		CreatedAt:    now,
		UpdatedAt:    now,
	}
	list = append([]protocol.TaskAssignment{item}, list...)
	if err := s.saveAssignmentsLocked(taskID, list); err != nil {
		writeErr(w, http.StatusInternalServerError, err)
		return
	}
	s.broadcast(protocol.DaemonEvent{Type: "room_updated", Msg: taskID, At: now})
	writeJSON(w, http.StatusCreated, item)
}

func (s *Server) handleUpdateAssignment(w http.ResponseWriter, r *http.Request) {
	taskID := strings.TrimSpace(r.PathValue("id"))
	aid := strings.TrimSpace(r.PathValue("aid"))
	var req struct {
		Status     *string `json:"status"`
		OwnerRunID *string `json:"owner_run_id"`
		Note       *string `json:"note"`
	}
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	s.roomMu.Lock()
	defer s.roomMu.Unlock()
	list := s.loadAssignmentsLocked(taskID)
	idx := slices.IndexFunc(list, func(a protocol.TaskAssignment) bool { return a.ID == aid })
	if idx < 0 {
		writeErr(w, http.StatusNotFound, errors.New("未找到该分工记录"))
		return
	}
	if req.Status != nil {
		st := strings.TrimSpace(*req.Status)
		if !slices.Contains([]string{"claimed", "in_progress", "in_review", "done"}, st) {
			writeErr(w, http.StatusBadRequest, errors.New("无效的分工状态"))
			return
		}
		list[idx].Status = st
	}
	if req.OwnerRunID != nil && strings.TrimSpace(*req.OwnerRunID) != "" {
		run, ok := s.store.GetRun(strings.TrimSpace(*req.OwnerRunID))
		if !ok || run.TaskID != taskID {
			writeErr(w, http.StatusBadRequest, errors.New("目标成员不在当前会话中"))
			return
		}
		list[idx].OwnerRunID = run.ID
		list[idx].OwnerLabel = runDisplayLabel(run)
		list[idx].WorktreePath = run.WorktreePath
		list[idx].Branch = run.Branch
	}
	if req.Note != nil {
		list[idx].Note = strings.TrimSpace(*req.Note)
	}
	list[idx].UpdatedAt = time.Now()
	if err := s.saveAssignmentsLocked(taskID, list); err != nil {
		writeErr(w, http.StatusInternalServerError, err)
		return
	}
	s.broadcast(protocol.DaemonEvent{Type: "room_updated", Msg: taskID, At: time.Now()})
	writeJSON(w, http.StatusOK, list[idx])
}

func (s *Server) handleDeleteAssignment(w http.ResponseWriter, r *http.Request) {
	taskID := strings.TrimSpace(r.PathValue("id"))
	aid := strings.TrimSpace(r.PathValue("aid"))
	s.roomMu.Lock()
	defer s.roomMu.Unlock()
	list := s.loadAssignmentsLocked(taskID)
	idx := slices.IndexFunc(list, func(a protocol.TaskAssignment) bool { return a.ID == aid })
	if idx < 0 {
		writeErr(w, http.StatusNotFound, errors.New("未找到该分工记录"))
		return
	}
	list = slices.Delete(list, idx, idx+1)
	if err := s.saveAssignmentsLocked(taskID, list); err != nil {
		writeErr(w, http.StatusInternalServerError, err)
		return
	}
	s.broadcast(protocol.DaemonEvent{Type: "room_updated", Msg: taskID, At: time.Now()})
	writeJSON(w, http.StatusOK, map[string]bool{"deleted": true})
}

func collectWorkspaceDiffBrief(root string) (string, string) {
	if strings.TrimSpace(root) == "" {
		return "", ""
	}
	statusOut, err := exec.Command("git", "-C", root, "status", "--short").CombinedOutput()
	if err != nil {
		return "", ""
	}
	statOut, _ := exec.Command("git", "-C", root, "diff", "--stat").CombinedOutput()
	patchOut, _ := exec.Command("git", "-C", root, "diff", "--unified=3").CombinedOutput()
	summary := strings.TrimSpace(string(statusOut))
	if st := strings.TrimSpace(string(statOut)); st != "" {
		summary += "\n\n" + st
	}
	return summary, trimTraceOutput(strings.TrimSpace(string(patchOut)), 6000)
}

type inlineDiffNote struct {
	Path    string `json:"path"`
	Line    int    `json:"line"`
	Snippet string `json:"snippet,omitempty"`
	Comment string `json:"comment"`
}

// handleCrossReview dispatches a real-diff cross-review (or inline diff comment
// fix request) directly to the chosen peer/reviewer agent without blocking.
func (s *Server) handleCrossReview(w http.ResponseWriter, r *http.Request) {
	taskID := strings.TrimSpace(r.PathValue("id"))
	task, ok := s.store.GetTask(taskID)
	if !ok {
		writeErr(w, http.StatusNotFound, errors.New("task not found"))
		return
	}
	var req struct {
		ReviewerRunID string           `json:"reviewer_run_id"`
		Mode          string           `json:"mode"` // "review" (default, readonly) | "fix" (apply inline comments)
		Focus         string           `json:"focus"`
		Comments      []inlineDiffNote `json:"comments"`
	}
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	runs := s.store.RunsByTask(taskID)
	if len(runs) == 0 {
		writeErr(w, http.StatusConflict, errors.New("当前会话没有成员"))
		return
	}
	var target protocol.Run
	for _, rn := range runs {
		if req.ReviewerRunID != "" && rn.ID == req.ReviewerRunID {
			target = rn
			break
		}
	}
	if target.ID == "" {
		// Auto-pick a QA or peer member distinct from lead when possible.
		for _, rn := range runs {
			if rn.Status != protocol.StatusStopped && canonicalRoleKey(rn.Role) == "qa" {
				target = rn
				break
			}
		}
		if target.ID == "" {
			for _, rn := range runs {
				if rn.Status != protocol.StatusStopped && rn.ID != task.LeadRunID {
					target = rn
					break
				}
			}
		}
		if target.ID == "" {
			target = runs[0]
		}
	}

	root := target.WorktreePath
	if root == "" {
		root = task.WorktreePath
	}
	diffBrief, diffPatch := collectWorkspaceDiffBrief(root)

	mode := strings.TrimSpace(req.Mode)
	if mode == "" {
		mode = "review"
	}

	var promptBody strings.Builder
	if mode == "fix" {
		promptBody.WriteString("请根据以下行内代码评审批注直接修复对应问题并验证：\n")
	} else {
		promptBody.WriteString("请对当前工作区的真实代码改动进行交叉代码评审，按严重程度列出问题（含文件与行号）、风险与修改建议：\n")
	}
	if focus := strings.TrimSpace(req.Focus); focus != "" {
		promptBody.WriteString("\n重点关注：" + focus + "\n")
	}
	if len(req.Comments) > 0 {
		promptBody.WriteString("\n【行内批注】\n")
		for i, c := range req.Comments {
			fmt.Fprintf(&promptBody, "%d. %s:%d — %s\n", i+1, c.Path, c.Line, strings.TrimSpace(c.Comment))
			if sn := strings.TrimSpace(c.Snippet); sn != "" {
				fmt.Fprintf(&promptBody, "   代码：`%s`\n", trimTraceOutput(sn, 160))
			}
		}
	}
	if diffBrief != "" {
		promptBody.WriteString("\n【变更概览】\n```text\n" + trimTraceOutput(diffBrief, 1800) + "\n```\n")
	}
	if diffPatch != "" && mode == "review" {
		promptBody.WriteString("\n【关键 Diff 节选】\n```diff\n" + diffPatch + "\n```\n")
	}

	workflow := "readonly"
	if mode == "fix" {
		workflow = ""
	}
	res, status, err := s.postRoomMessage(r.Context(), taskID, roomMessageRequest{
		Content:      strings.TrimSpace(promptBody.String()),
		TargetRunIDs: []string{target.ID},
		workOptions:  workOptions{Workflow: workflow},
	})
	if err != nil {
		writeErr(w, status, err)
		return
	}
	if mode == "review" && task.Stage != protocol.StageReview {
		task.Stage = protocol.StageReview
		_ = s.store.UpdateTask(task)
		s.broadcast(protocol.DaemonEvent{Type: "state_changed", At: time.Now()})
	}
	writeJSON(w, http.StatusOK, res)
}

// handleHandoffCard sends a compact handoff package (goal + real diff summary +
// concise note) from one member to another without dumping full chat history.
func (s *Server) handleHandoffCard(w http.ResponseWriter, r *http.Request) {
	taskID := strings.TrimSpace(r.PathValue("id"))
	task, ok := s.store.GetTask(taskID)
	if !ok {
		writeErr(w, http.StatusNotFound, errors.New("task not found"))
		return
	}
	var req struct {
		FromRunID string `json:"from_run_id"`
		ToRunID   string `json:"to_run_id"`
		Summary   string `json:"summary"`
		NextStep  string `json:"next_step"`
		ReadOnly  bool   `json:"read_only"`
	}
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	toRun, ok := s.store.GetRun(strings.TrimSpace(req.ToRunID))
	if !ok || toRun.TaskID != taskID {
		writeErr(w, http.StatusBadRequest, errors.New("目标交接成员不在当前会话中"))
		return
	}
	fromLabel := "上一阶段"
	root := toRun.WorktreePath
	if fromRun, ok := s.store.GetRun(strings.TrimSpace(req.FromRunID)); ok {
		fromLabel = runDisplayLabel(fromRun)
		if fromRun.WorktreePath != "" {
			root = fromRun.WorktreePath
		}
	}
	if root == "" {
		root = task.WorktreePath
	}
	diffBrief, _ := collectWorkspaceDiffBrief(root)

	var b strings.Builder
	fmt.Fprintf(&b, "【轻量交接卡 · %s → %s】\n", fromLabel, runDisplayLabel(toRun))
	if sText := strings.TrimSpace(req.Summary); sText != "" {
		b.WriteString("已完成摘要：" + sText + "\n")
	}
	if next := strings.TrimSpace(req.NextStep); next != "" {
		b.WriteString("交接目标：" + next + "\n")
	}
	if diffBrief != "" {
		b.WriteString("\n当前工作区变更：\n```text\n" + trimTraceOutput(diffBrief, 1500) + "\n```\n")
	}
	wf := ""
	if req.ReadOnly {
		wf = "readonly"
	}
	res, status, err := s.postRoomMessage(r.Context(), taskID, roomMessageRequest{
		Content:      strings.TrimSpace(b.String()),
		TargetRunIDs: []string{toRun.ID},
		workOptions:  workOptions{Workflow: wf},
	})
	if err != nil {
		writeErr(w, status, err)
		return
	}
	writeJSON(w, http.StatusOK, res)
}

// handleIsolateRunWorktree creates a dedicated Git worktree for a specific member
// so parallel writers on the same task do not overwrite each other's files.
func (s *Server) handleIsolateRunWorktree(w http.ResponseWriter, r *http.Request) {
	taskID := strings.TrimSpace(r.PathValue("id"))
	runID := strings.TrimSpace(r.PathValue("runId"))
	task, ok := s.store.GetTask(taskID)
	if !ok {
		writeErr(w, http.StatusNotFound, errors.New("task not found"))
		return
	}
	run, ok := s.store.GetRun(runID)
	if !ok || run.TaskID != taskID {
		writeErr(w, http.StatusNotFound, errors.New("member run not found"))
		return
	}
	proj, ok := s.store.GetProject(task.ProjectID)
	if !ok || !proj.SupportsWorktree() {
		writeErr(w, http.StatusBadRequest, errors.New("当前项目不支持 Git Worktree 隔离"))
		return
	}
	cfg := s.store.Config()
	suffix := sanitizeIDSegment(firstNonEmpty(run.Role, run.Agent)) + "-" + shortID()
	slug := slugify(task.Title)
	branchName := fmt.Sprintf("aio/%s-%s/%s", slug, taskID[max(0, len(taskID)-4):], suffix)
	wtPath := filepath.Join(cfg.WorktreeRoot, slugify(proj.Name), fmt.Sprintf("%s-%s", slug, suffix))

	if len(task.SubRepos) > 0 {
		if err := worktree.CreateMultiRepo(proj.RepoPath, task.SubRepos, wtPath, branchName); err != nil {
			writeErr(w, http.StatusInternalServerError, err)
			return
		}
	} else {
		info, err := worktree.InspectWorkspace(proj.RepoPath)
		if err != nil {
			writeErr(w, http.StatusBadRequest, err)
			return
		}
		if err := worktree.Create(proj.RepoPath, info.HeadCommit, wtPath, branchName); err != nil {
			writeErr(w, http.StatusInternalServerError, err)
			return
		}
	}

	updated, err := s.store.MutateRun(run.ID, func(latest *protocol.Run) error {
		latest.WorktreePath = wtPath
		latest.Branch = branchName
		latest.UpdatedAt = time.Now()
		return nil
	})
	if err != nil {
		writeErr(w, http.StatusInternalServerError, err)
		return
	}
	s.broadcast(protocol.DaemonEvent{Type: "state_changed", At: time.Now()})
	writeJSON(w, http.StatusOK, updated)
}

func firstNonEmpty(vals ...string) string {
	for _, v := range vals {
		if strings.TrimSpace(v) != "" {
			return strings.TrimSpace(v)
		}
	}
	return ""
}
