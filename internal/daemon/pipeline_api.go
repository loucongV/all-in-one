package daemon

import (
	"encoding/json"
	"errors"
	"fmt"
	"net/http"
	"os"
	"path/filepath"
	"sort"
	"strings"
	"time"

	"github.com/loucongV/all-in-one/internal/adapter"
	"github.com/loucongV/all-in-one/internal/protocol"
	"github.com/loucongV/all-in-one/internal/transcript"
	"github.com/loucongV/all-in-one/internal/worktree"
)

func (s *Server) registerPipelineRoutes(mux *http.ServeMux) {
	mux.HandleFunc("GET /api/personas", s.handleListPersonas)
	mux.HandleFunc("GET /api/inbox", s.handleGetInbox)
	mux.HandleFunc("POST /api/tasks/{id}/stage", s.handleSetTaskStage)
	mux.HandleFunc("POST /api/tasks/{id}/trigger-review", s.handleTriggerTaskReview)
}

func defaultPersonas() []protocol.AgentPersona {
	return []protocol.AgentPersona{
		{
			ID:           "lead",
			Name:         "Lead 架构师",
			Role:         "lead",
			Agent:        "claude",
			PermMode:     protocol.PermPlan,
			Description:  "只读拆解架构方案、影响范围与风险清单，不直接改代码",
			PromptPrefix: "你作为 Lead 架构师，请先梳理该任务的模块边界、改动方案与潜在风险，给出分步实施计划后再等待确认：",
		},
		{
			ID:           "backend",
			Name:         "后端工程师",
			Role:         "backend",
			Agent:        "codex",
			PermMode:     protocol.PermAuto,
			Description:  "专注 Java/Go 工程实现、边界防御与单元测试补齐",
			PromptPrefix: "你作为资深后端工程师，请按最小高内聚改动实现功能，并补充单元测试与编译验证：",
		},
		{
			ID:           "qa",
			Name:         "QA 代码审查员",
			Role:         "qa",
			Agent:        "claude",
			PermMode:     protocol.PermPlan,
			Description:  "独立交叉审阅当前 Diff 的逻辑缺陷、并发/空指针与回归风险",
			PromptPrefix: "你作为独立 QA 代码审查员，请严格审查当前工作区全部改动，按严重程度列出问题、文件行号与修复建议，先不要直接修改业务代码：",
		},
		{
			ID:           "fixer",
			Name:         "排障修复专家",
			Role:         "fixer",
			Agent:        "agy",
			PermMode:     protocol.PermAuto,
			Description:  "定位报错根因、最小化修复并运行回归测试确认",
			PromptPrefix: "你作为排障修复专家，请先定位问题根因并用最小改动修复，最后跑测试验证无回归：",
		},
	}
}

func (s *Server) loadPersonas() []protocol.AgentPersona {
	presets := defaultPersonas()
	// Allow optional user overrides/additions in ~/.aio/personas.json
	customPath := filepath.Join(s.store.HomeDir(), "personas.json")
	if raw, err := os.ReadFile(customPath); err == nil {
		var custom []protocol.AgentPersona
		if json.Unmarshal(raw, &custom) == nil && len(custom) > 0 {
			presets = append(presets, custom...)
		}
	}
	// Resolve each persona's default agent to an available local CLI when possible.
	avail := make(map[string]bool)
	firstAvail := ""
	for _, a := range s.registry.ListInfo() {
		if a.Available {
			avail[a.Name] = true
			if firstAvail == "" {
				firstAvail = a.Name
			}
		}
	}
	if firstAvail != "" {
		for i := range presets {
			if !avail[presets[i].Agent] {
				presets[i].Agent = firstAvail
			}
		}
	}
	return presets
}

func (s *Server) handleListPersonas(w http.ResponseWriter, r *http.Request) {
	writeJSON(w, http.StatusOK, map[string]any{
		"personas": s.loadPersonas(),
	})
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

func (s *Server) handleTriggerTaskReview(w http.ResponseWriter, r *http.Request) {
	id := strings.TrimSpace(r.PathValue("id"))
	task, ok := s.store.GetTask(id)
	if !ok {
		writeErr(w, http.StatusNotFound, errors.New("task not found"))
		return
	}
	var req struct {
		Agent  string `json:"agent"`
		RunID  string `json:"run_id"`
		Prompt string `json:"prompt"`
	}
	_ = json.NewDecoder(r.Body).Decode(&req)

	runs := s.store.RunsByTask(task.ID)
	var sourceRun protocol.Run
	for _, rn := range runs {
		if req.RunID != "" && rn.ID == req.RunID {
			sourceRun = rn
			break
		}
		if rn.Role != "qa" && sourceRun.ID == "" {
			sourceRun = rn
		}
	}
	if sourceRun.ID == "" && len(runs) > 0 {
		sourceRun = runs[0]
	}

	qaAgent := strings.TrimSpace(req.Agent)
	if qaAgent == "" {
		qaAgent = s.pickDistinctQAAgent(sourceRun.Agent)
	}
	if qaAgent == "" {
		writeErr(w, http.StatusBadRequest, errors.New("未找到可用的 QA 审查 Agent CLI"))
		return
	}

	qaRun, err := s.spawnQAReviewRun(task, sourceRun, qaAgent, strings.TrimSpace(req.Prompt))
	if err != nil {
		writeErr(w, http.StatusInternalServerError, err)
		return
	}
	writeJSON(w, http.StatusCreated, qaRun)
}

func (s *Server) pickDistinctQAAgent(builderAgent string) string {
	order := []string{"claude", "codex", "agy", "cursor", "kimi", "opencode"}
	avail := make(map[string]bool)
	for _, a := range s.registry.ListInfo() {
		if a.Available {
			avail[a.Name] = true
		}
	}
	// Prefer a different model/CLI from the builder to eliminate single-model blind spots!
	for _, name := range order {
		if name != builderAgent && avail[name] {
			return name
		}
	}
	if avail[builderAgent] {
		return builderAgent
	}
	for _, name := range order {
		if avail[name] {
			return name
		}
	}
	return ""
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
	cmdSpec = s.prepareRunCommandSpec(qaAgent, "", cmdSpec)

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

func (s *Server) handleGetInbox(w http.ResponseWriter, r *http.Request) {
	items := s.buildInboxItems()
	writeJSON(w, http.StatusOK, map[string]any{
		"items": items,
		"count": len(items),
	})
}

func (s *Server) buildInboxItems() []protocol.InboxItem {
	snap := s.store.Snapshot(nil)
	projByID := make(map[string]protocol.Project, len(snap.Projects))
	for _, p := range snap.Projects {
		projByID[p.ID] = p
	}
	taskByID := make(map[string]protocol.Task, len(snap.Tasks))
	for _, t := range snap.Tasks {
		taskByID[t.ID] = t
	}

	var items []protocol.InboxItem
	if st, err := s.board.Read(); err == nil {
		for _, work := range st.Items {
			task, ok := taskByID[work.Task]
			if !ok || task.Archived || (work.Status != "blocked" && work.Status != "acceptance") {
				continue
			}
			kind, title := "approval", "等待本地验收"
			if work.Status == "blocked" {
				kind, title = "error", "交付暂停"
			}
			items = append(items, protocol.InboxItem{ID: "board-" + work.ID, Kind: kind, Priority: 2, ProjectID: work.Project, ProjectName: projByID[work.Project].Name, TaskID: work.Task, TaskTitle: task.Title, RunID: work.Run, Title: title + " · " + work.Title, Detail: work.Result, ActionHint: "打开工作台查看工作项", UpdatedAt: work.Updated})
		}
	}
	userHome, _ := os.UserHomeDir()

	// 1. Waiting for user input / permission approval (highest priority)
	for _, r := range snap.Runs {
		t := taskByID[r.TaskID]
		if t.Archived {
			continue
		}
		p := projByID[r.ProjectID]
		if r.Status == protocol.StatusWaitingInput {
			items = append(items, protocol.InboxItem{
				ID:          "wait-" + r.ID,
				Kind:        "waiting",
				Priority:    1,
				ProjectID:   r.ProjectID,
				ProjectName: p.Name,
				TaskID:      r.TaskID,
				TaskTitle:   t.Title,
				RunID:       r.ID,
				Agent:       r.Agent,
				Title:       fmt.Sprintf("%s 等待确认", r.Agent),
				Detail:      r.StatusDetail,
				ActionHint:  "Enter 直达终端确认",
				UpdatedAt:   r.UpdatedAt,
			})
		} else if r.Status == protocol.StatusError {
			items = append(items, protocol.InboxItem{
				ID:          "err-" + r.ID,
				Kind:        "error",
				Priority:    2,
				ProjectID:   r.ProjectID,
				ProjectName: p.Name,
				TaskID:      r.TaskID,
				TaskTitle:   t.Title,
				RunID:       r.ID,
				Agent:       r.Agent,
				Title:       fmt.Sprintf("%s 运行异常", r.Agent),
				Detail:      r.StatusDetail,
				ActionHint:  "Enter 查看报错",
				UpdatedAt:   r.UpdatedAt,
			})
		}
		// 3. Context >= 80% active runs -> suggest handoff
		if r.Status == protocol.StatusRunning || r.Status == protocol.StatusDone {
			if r.SessionID != "" {
				tel := transcript.InspectRun(userHome, r.Agent, r.WorktreePath, r.SessionID)
				if tel.SuggestHandoff {
					items = append(items, protocol.InboxItem{
						ID:          "ho-" + r.ID,
						Kind:        "handoff",
						Priority:    3,
						ProjectID:   r.ProjectID,
						ProjectName: p.Name,
						TaskID:      r.TaskID,
						TaskTitle:   t.Title,
						RunID:       r.ID,
						Agent:       r.Agent,
						Title:       fmt.Sprintf("%s 上下文已达 %.0f%%", r.Agent, tel.ContextPct),
						Detail:      "建议在当前节点交接新窗以保持缓存命中与推理精度",
						ActionHint:  "Enter 一键 Handoff 交接",
						UpdatedAt:   r.UpdatedAt,
					})
				}
			}
		}
	}

	// 2. Tasks in Approval stage (QA review finished, waiting for human to inspect Diff & Adopt)
	for _, t := range snap.Tasks {
		if t.Archived || t.Stage != protocol.StageApproval {
			continue
		}
		p := projByID[t.ProjectID]
		items = append(items, protocol.InboxItem{
			ID:          "appr-" + t.ID,
			Kind:        "approval",
			Priority:    2,
			ProjectID:   t.ProjectID,
			ProjectName: p.Name,
			TaskID:      t.ID,
			TaskTitle:   t.Title,
			Title:       "QA 审查完成 · 待审批采纳",
			Detail:      "审查 Agent 已结束，请查看 Diff 并决定采纳合并或返工",
			ActionHint:  "Enter 打开 Diff 审阅",
			UpdatedAt:   t.CreatedAt,
		})
	}

	sort.SliceStable(items, func(i, j int) bool {
		if items[i].Priority != items[j].Priority {
			return items[i].Priority < items[j].Priority
		}
		return items[i].UpdatedAt.After(items[j].UpdatedAt)
	})
	return items
}
