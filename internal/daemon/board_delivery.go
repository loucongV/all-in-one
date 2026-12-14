package daemon

import (
	"context"
	"errors"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"slices"
	"strings"
	"time"

	wb "github.com/loucongV/all-in-one/internal/workboard"
)

func updateProgress(st *wb.State, item *wb.Item) {
	e := st.Entry(item.Entry)
	if e == nil || e.Status == "released" || e.Status == "discarded" {
		return
	}
	status := "delivered"
	for _, id := range e.Projects {
		done := false
		for _, v := range st.Items {
			if v.Entry == e.ID && v.Project == id && v.Status != "closed" {
				if v.Status == "acceptance" {
					status = "acceptance"
					done = true
				} else if v.Status == "delivered" {
					done = true
				}
				break
			}
		}
		if !done {
			status = "building"
			break
		}
	}
	if status != e.Status {
		e.Status = status
		e.History = append(e.History, wb.Change{At: time.Now(), Task: item.Task, Text: item.Title + " · " + status})
	}
}

func (s *Server) itemAction(st *wb.State, item *wb.Item, a boardAction) (func(), error) {
	if !item.Open() || slices.Contains([]string{"checking", "delivering"}, item.Status) {
		return nil, errors.New("工作项已结束或正在执行")
	}
	if item.Status == "building" && s.proto.IsBusy(item.Run) {
		return nil, errors.New("等待开发成员完成")
	}
	if a.Action == "close" {
		if run, ok := s.store.GetRun(item.Run); ok && run.Status == "running" {
			return nil, errors.New("成员仍在执行，请先结束当前轮次")
		}
		item.Move("closed", "结束跟踪，保留所有文件")
		return nil, nil
	}
	run, ok := s.store.GetRun(item.Run)
	if !ok || run.WorktreePath != item.Root || run.TaskID != item.Task || run.Status != "done" || s.proto.IsBusy(run.ID) {
		return nil, errors.New("请先确认开发成员已完成且工作区未变化")
	}
	id := item.ID
	switch a.Action {
	case "policy":
		if !wb.ValidPolicy(a.Policy) {
			return nil, errors.New("交付策略无效")
		}
		item.Policy = a.Policy
		item.Move("blocked", "策略已更新，请重新检查")
	case "check":
		if len(item.Repos) == 0 {
			return nil, errors.New("本工作区仅支持本地修改，无法托管交付")
		}
		item.Move("checking", "正在重新验证")
		return func() { go s.processItem(id, false) }, nil
	case "approve":
		if item.Policy != "accept" || item.Status != "acceptance" || a.Text != item.Message {
			return nil, errors.New("验收版本已过期")
		}
		item.Move("delivering", "已验收，核对文件后交付")
		return func() { go s.processItem(id, true) }, nil
	default:
		return nil, errors.New("未知工作项操作")
	}
	return nil, nil
}

func (s *Server) finishItem(runID, prompt, answer string, success bool) {
	// The completion callback may arrive after a new instruction. Require the original correlation ID.
	if !strings.Contains(prompt, "[AIO 工作项 ") {
		return
	}
	var id, notice, task string
	err := s.board.Update(func(st *wb.State) error {
		for n := range st.Items {
			i := &st.Items[n]
			if i.Run != runID || i.Status != "building" || !strings.HasPrefix(prompt, "[AIO 工作项 "+i.Message+"]") {
				continue
			}
			if !success || strings.TrimSpace(answer) == "" {
				notice = "本轮缺少验证成功信号，未提交。请检查工作区，必要时在工作台重新检查"
				task = i.Task
				i.Move("blocked", notice)
				return nil
			}
			if len(i.Repos) == 0 {
				i.Move("local", "本地工作区，未自动提交。"+trimTraceOutput(answer, 500))
				return nil
			}
			i.Move("checking", trimTraceOutput(answer, 1000))
			id = i.ID
			return nil
		}
		return wb.ErrUnchanged
	})
	if err == nil && notice != "" {
		s.boardNotice(task, notice)
	}
	if err == nil && id != "" {
		go s.processItem(id, false)
	}
}

func (s *Server) processItem(id string, approved bool) {
	st, err := s.board.Read()
	if err != nil {
		return
	}
	i := st.Item(id)
	if i == nil || !slices.Contains([]string{"checking", "delivering"}, i.Status) {
		return
	}
	save := func(status, result string) error {
		previous := i.Updated
		i.Move(status, result)
		return s.board.Update(func(current *wb.State) error {
			item := current.Item(i.ID)
			if item == nil || !item.Updated.Equal(previous) || item.Message != i.Message || !slices.Contains([]string{"checking", "delivering"}, item.Status) {
				return errors.New("工作项状态已变更")
			}
			*item = *i
			updateProgress(current, item)
			return nil
		})
	}
	ctx, cancel := context.WithTimeout(s.jobs.ctx, 15*time.Minute)
	defer cancel()
	status, result, err := s.verifyAndDeliver(ctx, i, st.Profiles["project/"+i.Project], approved, save)
	if err != nil {
		status = "blocked"
		result = err.Error()
	}
	if err := save(status, result); err != nil {
		s.boardNotice(i.Task, "工作项保存失败，请核对磁盘与 Git 状态")
		return
	}
	s.boardNotice(i.Task, "工作项 · "+i.Title+"\n"+result)
}

func (s *Server) verifyAndDeliver(ctx context.Context, i *wb.Item, p wb.Profile, approved bool, save func(string, string) error) (string, string, error) {
	run, ok := s.store.GetRun(i.Run)
	if !ok || run.TaskID != i.Task || run.WorktreePath != i.Root || s.proto.IsBusy(i.Run) {
		return "", "", errors.New("成员或工作区已改变")
	}
	check := strings.TrimSpace(p.Check)
	changed := false
	for n, r := range i.Repos {
		if r.Branch != run.Branch {
			return "", "", errors.New("任务分支已变化")
		}
		if r.Commit != "" || approved {
			if err := wb.Verify(ctx, r); err != nil {
				return "", "", err
			}
		} else {
			snap, err := wb.Snapshot(ctx, r)
			if err != nil {
				return "", "", err
			}
			i.Repos[n] = snap
		}
		changed = changed || len(i.Repos[n].Files) > 0
	}
	if !changed {
		return "", "", errors.New("未检测到可交付的文件变更")
	}
	if i.Policy == "local" {
		return "local", "已保留本地修改，未提交", nil
	}
	if !approved {
		if check == "" {
			return "", "", errors.New("请在工作台的项目设置配置验证命令，然后重新检查。未提交")
		}
		cmd := exec.CommandContext(ctx, "sh", "-c", check)
		cmd.Dir = i.Root
		isolateBoardCommand(cmd)
		cmd.WaitDelay = 3 * time.Second
		logName := filepath.Join(s.store.HomeDir(), i.ID+"-check.log")
		log, err := os.OpenFile(logName, os.O_CREATE|os.O_TRUNC|os.O_WRONLY, 0600)
		if err != nil {
			return "", "", err
		}
		cmd.Stdout = log
		cmd.Stderr = log
		err = cmd.Run()
		closeErr := log.Close()
		if err != nil {
			return "", "", fmt.Errorf("项目验证失败，请查看验证日志 (%w)", err)
		}
		if closeErr != nil {
			return "", "", closeErr
		}
		for _, r := range i.Repos {
			if err := wb.Verify(ctx, r); err != nil {
				return "", "", err
			}
		}
		if i.Workflow == "standard" {
			agent := p.Agent
			if agent == "" {
				agent = "codex"
			}
			review, err := s.consult(ctx, i.Root, agent, "只读评审本工作区变更，含未跟踪文件。目标："+i.Title+"。无阻塞问题时首行只写 PASS，否则首行写 BUG 并说明原因。")
			if err != nil {
				return "", "", err
			}
			if strings.TrimSpace(strings.SplitN(review, "\n", 2)[0]) != "PASS" {
				return "", "", fmt.Errorf("评审未通过 · %s", review)
			}
		}
		if i.Policy == "accept" {
			return "acceptance", "项目验证通过，等待你本地验收。可在工作台查看文件并启动测试服务", nil
		}
	}
	if s.proto.IsBusy(i.Run) {
		return "", "", errors.New("成员仍在执行，暂停交付")
	}
	if err := save("delivering", "检查通过，正在交付"); err != nil {
		return "", "", err
	}
	prefix := map[string]string{"bugfix": "fix", "refactor": "refactor"}[i.Workflow]
	if prefix == "" {
		prefix = "feat"
	}
	for n, r := range i.Repos {
		if len(r.Files) == 0 || r.Commit != "" {
			continue
		}
		sha, err := wb.Commit(ctx, r, prefix+": "+i.Title)
		if err != nil {
			return "", "", err
		}
		i.Repos[n].Commit = sha
		if err = save("delivering", "已提交 "+sha[:8]); err != nil {
			return "", "", err
		}
	}
	if i.Policy == "commit" {
		return "committed", "已完成本地提交，未推送", nil
	}
	for n, r := range i.Repos {
		if len(r.Files) == 0 || r.Pushed {
			continue
		}
		if err := wb.Push(ctx, r); err != nil {
			return "", "", err
		}
		i.Repos[n].Pushed = true
		if err := save("delivering", "已推送 "+r.Branch); err != nil {
			return "", "", err
		}
	}
	return "delivered", "已提交并核对远端同名任务分支，主干合并与发布由你决定", nil
}

// Deleting a chat must never remove source files or leave a writer lease behind.
func (s *Server) detachWork(project, task, run string) error {
	var ids []string
	err := s.board.Update(func(st *wb.State) error {
		touched := false
		for n := range st.Items {
			i := &st.Items[n]
			if !(project != "" && project == i.Project || task != "" && task == i.Task || run != "" && run == i.Run) {
				continue
			}
			ids = append(ids, i.ID)
			if !i.Open() {
				continue
			}
			if i.Status == "checking" || i.Status == "delivering" {
				return errors.New("验证或交付进行中，暂时不能删除")
			}
			i.Move("closed", "关联会话或成员已移除，保留分支和文件")
			touched = true
		}
		if !touched {
			return wb.ErrUnchanged
		}
		return nil
	})
	if err != nil {
		return err
	}
	s.jobs.mu.Lock()
	defer s.jobs.mu.Unlock()
	for _, id := range ids {
		if svc := s.jobs.services[id]; svc != nil {
			svc.cancel()
		}
	}
	return nil
}
