package daemon

import (
	"context"
	"errors"
	"fmt"
	"path/filepath"
	"regexp"
	"slices"
	"strings"
	"time"

	"github.com/loucongV/all-in-one/internal/protocol"
	wb "github.com/loucongV/all-in-one/internal/workboard"
)

type workOptions struct {
	Workflow string `json:"workflow"`
	Policy   string `json:"policy"`
	Entry    string `json:"entry_id"`
	auto     *autoRequest
}

type roomPlan struct {
	projectID                       string
	projectOptions                  workOptions
	prefix, context, notice, writer string
	auto                            *autoRequest
	operation                       *roomTarget
	only                            bool
	after                           func()
}

func (p roomPlan) format(run, prompt string) string {
	if p.writer != "" && p.writer != run || p.auto != nil && p.auto.RunID != run {
		return "[AIO 只读协作] 仅给出分析和建议，不执行本机操作、修改文件或提交。\n" + prompt + p.context
	}
	return p.prefix + prompt + p.context
}

func namedProjects(projects []protocol.Project, text string) []string {
	var ids []string
	for _, p := range projects {
		// Keep short project names (e.g. "go") from matching unrelated English words.
		matched, err := regexp.MatchString("(?i)(^|[^a-z0-9_])"+regexp.QuoteMeta(p.Name)+"($|[^a-z0-9_])", text)
		if p.Name != "" && err == nil && matched {
			ids = append(ids, p.ID)
		}
	}
	return ids
}

func (s *Server) planMessage(ctx context.Context, t protocol.Task, m, text string, runs []protocol.Run, options workOptions, discuss bool) (roomPlan, error) {
	var plan roomPlan
	if options.Policy != "" && !wb.ValidPolicy(options.Policy) {
		return plan, errors.New("未知交付策略")
	}
	intent := wb.Parse(text)
	switch {
	case discuss:
		intent = wb.Intent{Workflow: "discussion"}
	case options.Workflow == "operate":
		if options.Entry != "" || options.Policy != "" {
			return plan, errors.New("本机操作不关联需求或交付策略")
		}
		if intent.Workflow == "discussion" {
			break
		}
		if len(runs) == 0 {
			return plan, errors.New("请先选择执行本机操作的成员")
		}
		r := primaryMember(t, runs)
		if err := checkOperationMember(r); err != nil {
			return plan, err
		}
		target := targetForMember(t, r)
		return roomPlan{writer: r.ID, operation: &target}, nil
	case options.Workflow == "collect":
		intent = wb.Intent{Capture: "feature", Status: "backlog", Workflow: "discussion"}
	case options.Workflow != "":
		intent = wb.Intent{Workflow: options.Workflow, Policy: intent.Policy}
	case options.Entry != "":
		intent = wb.Intent{Workflow: "discussion"}
	}
	if !slices.Contains([]string{"", "readonly", "chat", "discussion", "review", "develop", "bugfix", "refactor", "standard", "consult", "plan", "auto_route"}, intent.Workflow) {
		return plan, errors.New("未知工作流")
	}
	if options.Policy != "" {
		intent.Policy = options.Policy
	}
	if intent.Workflow == "auto_route" {
		return s.planAuto(t, runs, text, intent.Policy), nil
	}
	if intent.Workflow == "readonly" {
		return roomPlan{prefix: "[AIO 只读模式] 本轮仅分析、讨论或评审，不修改文件、不执行本机修改或提交。\n"}, nil
	}
	automatic := intent.Workflow == "" && !intent.Approve && intent.Scope == "" && !intent.PolicyOnly
	if automatic {
		reply, err := s.boardQuery(t, text)
		if err != nil || reply != "" {
			return roomPlan{only: true, notice: reply}, err
		}
		command, _, _ := strings.Cut(text, " ")
		if !slices.Contains([]string{"问一下", "咨询一下", "跨项目讨论"}, command) {
			// Direct pass: trust the receiving member and its configured permissions.
			// Never intercept ordinary messages with a two-stage AIO_ROUTE roundtrip.
			return roomPlan{}, nil
		}
	}
	if intent.Workflow == "consult" || automatic {
		ids := namedProjects(s.store.Snapshot(nil).Projects, text)
		if len(ids) > 0 {
			err := s.board.Update(func(st *wb.State) error {
				mode := "consult"
				if len(ids) > 1 && strings.Contains(text, "讨论") {
					mode = "discuss"
				}
				q, err := s.enqueueInquiry(st, t.ID, text, mode, ids)
				if err != nil {
					return err
				}
				plan.only = true
				plan.notice = "项目助手已收到咨询，答复将返回这里"
				plan.after = func() { go s.runInquiry(q) }
				return nil
			})
			return plan, err
		}
		if intent.Workflow == "consult" {
			return plan, errors.New("请在问题中写明目标项目名称，或在工作台选择项目")
		}
		return roomPlan{}, nil
	}
	return s.planBoardAction(ctx, t, m, text, runs, options, intent)
}

func (s *Server) planBoardAction(ctx context.Context, t protocol.Task, m, text string, runs []protocol.Run, options workOptions, intent wb.Intent) (roomPlan, error) {
	var plan roomPlan
	err := s.board.Update(func(st *wb.State) error {
		if options.auto != nil {
			if err := options.auto.validate(st, t, runs[0], intent); err != nil {
				return err
			}
			if intent.Continue {
				options.Entry = options.auto.target.entry
			}
		}
		if intent.PolicyOnly {
			return s.adjustPolicy(st, t, intent.Policy, &plan)
		}
		if intent.Approve {
			var item *wb.Item
			for n := range st.Items {
				i := &st.Items[n]
				if i.Task == t.ID && i.Status == "acceptance" {
					if item != nil {
						return errors.New("有多个待验收工作项，请在工作台选择")
					}
					item = i
				}
			}
			if item == nil {
				return errors.New("没有已通过检查的待验收工作项")
			}
			after, err := s.itemAction(st, item, boardAction{Action: "approve", Text: item.Message})
			plan.only = true
			plan.after = after
			plan.notice = "已确认验收，正在复核版本"
			return err
		}
		if intent.Scope != "" {
			key := "global"
			if intent.Scope == "project" {
				if t.ProjectID == "" {
					return errors.New("当前未绑定项目")
				}
				key = "project/" + t.ProjectID
			}
			if intent.Scope == "task" {
				key = "task/" + t.ID
			}
			profile := st.Profiles[key]
			profile.Policy = intent.Policy
			st.Profiles[key] = profile
			plan.only = true
			plan.notice = "已更新默认策略 · " + key + " · " + displayPolicy(intent.Policy)
			return nil
		}
		if intent.Capture != "" {
			ids := namedProjects(s.store.Snapshot(nil).Projects, text)
			if t.ProjectID != "" && !slices.Contains(ids, t.ProjectID) {
				ids = append(ids, t.ProjectID)
			}
			slices.Sort(ids)
			entry, err := st.Capture(t.ID, m, text, ids, intent)
			if err != nil {
				return err
			}
			plan.notice = "已记录 · " + entry.Title + " · " + entry.ID + "（可在工作台撤销）"
			plan.prefix = "[AIO 需求讨论 " + m + "] 仅讨论，禁止开发或提交。简要整理背景、已确认内容、建议与待确认项。\n"
			return nil
		}
		if options.Entry == "" && !intent.Continue && slices.Contains([]string{"develop", "standard", "bugfix", "refactor"}, intent.Workflow) {
			options.Entry = st.Match(t.ProjectID, text)
		}
		if options.Entry != "" {
			e := st.Entry(options.Entry)
			if e != nil && slices.Contains([]string{"merged", "discarded", "released"}, e.Status) {
				return errors.New("这条需求已结束，请先核对状态")
			}
			if e == nil || !slices.Contains(e.Projects, t.ProjectID) {
				return errors.New("记录未关联当前项目")
			}
		}
		plan.context = st.Context(t.ProjectID, text, options.Entry)
		if slices.Contains([]string{"discussion", "review", "plan", "chat", ""}, intent.Workflow) {
			plan.prefix = "[AIO " + intent.Workflow + "] 仅限只读分析，不改文件，不提交。\n"
			return wb.ErrUnchanged
		}
		return s.prepareWork(ctx, st, &plan, t, runs, intent, options, m, text)
	})
	return plan, err
}

func (s *Server) prepareWork(ctx context.Context, st *wb.State, plan *roomPlan, t protocol.Task, runs []protocol.Run, intent wb.Intent, options workOptions, m, text string) error {
	if len(runs) == 0 {
		return errors.New("请先选择开发成员")
	}
	writer := primaryMember(t, runs)
	if writer.Role == "qa" || writer.PermMode == protocol.PermPlan {
		return errors.New("请选择可开发的主责成员")
	}
	if s.proto.IsBusy(writer.ID) || writer.Status == protocol.StatusRunning || writer.Status == protocol.StatusWaitingInput {
		return errors.New("开发成员仍在工作，稍后再开始")
	}
	if t.FreeChat || t.ProjectID == "" {
		if t.ProjectID != "" {
			return errors.New("项目会话绑定状态不一致")
		}
		project, err := s.roomProject(t.ID, m, text, options.auto)
		if err != nil {
			return err
		}
		plan.only = true
		plan.projectID = project.ID
		policy := intent.Policy
		if a := options.auto; a != nil {
			base := st.Policy(t.ID, project.ID)
			if a.projectPolicies[project.ID] != base {
				return errors.New("工作项或交付策略已更新，请核对后继续")
			}
			policy = a.deliveryPolicy(base, intent.Policy)
		} else if policy == "" {
			policy = st.Policy(t.ID, project.ID)
		}
		plan.projectOptions = workOptions{Workflow: intent.Workflow, Policy: policy, Entry: options.Entry}
		return wb.ErrUnchanged
	}
	policy := intent.Policy
	if a := options.auto; a != nil {
		policy = a.deliveryPolicy(a.target.policy, intent.Policy)
	}
	paths := []string{writer.WorktreePath}
	if len(t.SubRepos) > 0 {
		paths = nil
		for _, r := range t.SubRepos {
			paths = append(paths, filepath.Join(writer.WorktreePath, r.RelPath))
		}
	}
	var item *wb.Item
	for n := range st.Items {
		old := &st.Items[n]
		if old.Root != writer.WorktreePath || !old.Open() {
			continue
		}
		if old.Task != t.ID || slices.Contains([]string{"building", "checking", "delivering"}, old.Status) {
			return errors.New("工作区有未完成的工作项，请先完成或使用独立工作区")
		}
		same := options.Entry != "" && options.Entry == old.Entry
		continuation := options.Entry == "" && (intent.Continue || options.Workflow != "")
		if !same && !continuation {
			return errors.New("已有未交付修改，请在工作台核对当前工作项，或为独立需求选择其他工作区")
		}
		for _, r := range old.Repos {
			if r.Commit != "" {
				return errors.New("有未完成交付的提交，请先核对工作台")
			}
		}
		for _, r := range old.Repos {
			current, err := wb.Inspect(ctx, r.Path, r.Branch)
			if err != nil {
				return err
			}
			if current.Head != r.Head || current.Remote != r.Remote {
				return errors.New("原分支基线或远端已改变，暂停写入")
			}
		}
		item = old
		if options.Workflow != "" {
			item.Workflow = options.Workflow
		}
		item.Run = writer.ID
		item.Message = m
		if policy == "" {
			policy = item.Policy
		}
		break
	}
	if item == nil {
		if policy == "" {
			policy = st.Policy(t.ID, t.ProjectID)
		}
		item = &wb.Item{ID: wb.ID("work"), Task: t.ID, Project: t.ProjectID, Run: writer.ID, Message: m, Entry: options.Entry, Title: wb.Caption(text), Workflow: intent.Workflow, Root: writer.WorktreePath}
		if writer.Branch != "" {
			repos, err := wb.Begin(ctx, paths, writer.Branch)
			if err != nil {
				return err
			}
			item.Repos = repos
		}
		st.Items = append([]wb.Item{*item}, st.Items...)
		item = &st.Items[0]
	}
	if len(item.Repos) == 0 {
		// A direct directory is local by design. Warn only when we cannot
		// honor a delivery instruction the user explicitly supplied this turn.
		requested := intent.Policy
		if options.auto != nil {
			requested = options.auto.Policy
		}
		if requested != "" && requested != "local" {
			plan.notice = "直连目录仅保留本地修改。使用独立任务工作区可托管提交与验收"
		}
		policy = "local"
	}
	if options.Entry != "" {
		item.Title = st.Entry(options.Entry).Title
	}
	item.Policy = policy
	item.Move("building", text)
	updateProgress(st, item)
	plan.writer = writer.ID
	plan.prefix = fmt.Sprintf("[AIO 工作项 %s] %s · %s。你是唯一写入者。仅在当前工作区实现并测试。禁止自行创建工作区、暂存、提交、推送、合并、发布，交付由 AIO 执行。只有完成且验证通过才在最后单独写 AIO_OK_%s，失败说明阻塞。\n", m, item.Workflow, policy, m)
	if len(item.Repos) > 0 {
		plan.notice = "工作项 · " + item.Title + " · " + displayPolicy(policy)
	}
	return nil
}

func (s *Server) completeBoardTurn(runID, prompt, answer string, ok bool) {
	if strings.HasPrefix(prompt, "[AIO 需求讨论 ") && ok {
		s.board.Update(func(st *wb.State) error {
			for n := range st.Entries {
				e := &st.Entries[n]
				for _, c := range e.History {
					if c.Message != "" && strings.HasPrefix(prompt, "[AIO 需求讨论 "+c.Message+"]") {
						e.History = append(e.History, wb.Change{Task: c.Task, At: time.Now(), Text: "助手整理（待核对）\n" + trimTraceOutput(answer, 2500)})
						return nil
					}
				}
			}
			return wb.ErrUnchanged
		})
	}
	if !strings.HasPrefix(prompt, "[AIO 工作项 ") {
		return
	}
	msg, _, _ := strings.Cut(strings.TrimPrefix(prompt, "[AIO 工作项 "), "]")
	s.finishItem(runID, prompt, answer, ok && strings.HasSuffix(strings.TrimSpace(answer), "AIO_OK_"+msg))
}

// Read-only global assistant queries use local records, without opening a project session.
func (s *Server) boardQuery(t protocol.Task, text string) (string, error) {
	kind := ""
	query, project, _ := strings.Cut(strings.TrimRight(strings.TrimSpace(text), "？?。"), " ")
	switch query {
	case "有哪些需求", "查看需求池", "列出需求", "查看跨项目需求", "查看相互依赖的需求":
		kind = "需求"
	case "有哪些依赖", "哪些项目依赖", "哪些项目受影响":
		kind = "项目依赖"
	case "哪些事需要我", "哪些事情需要我", "查看待办", "哪些待验收":
		kind = "待处理"
	default:
		return "", nil
	}
	names := map[string]string{}
	var projects []string
	for _, p := range s.store.Snapshot(nil).Projects {
		names[p.ID] = p.Name
		if project != "" && strings.EqualFold(p.Name, project) {
			projects = append(projects, p.ID)
		}
	}
	if project != "" && project != "所有项目" && len(projects) == 0 {
		return "", nil
	}
	if project == "" && t.ProjectID != "" {
		projects = []string{t.ProjectID}
	}
	st, err := s.board.Read()
	if err != nil {
		return "", err
	}
	var lines []string
	switch kind {
	case "需求":
		for _, e := range st.Entries {
			if e.Kind == "decision" || e.Kind == "knowledge" || slices.Contains([]string{"released", "merged", "discarded"}, e.Status) {
				continue
			}
			if len(projects) > 0 && !slices.ContainsFunc(projects, func(id string) bool { return slices.Contains(e.Projects, id) }) {
				continue
			}
			if (strings.Contains(text, "相互依赖") || strings.Contains(text, "跨项目")) && len(e.Projects) < 2 {
				continue
			}
			var ps []string
			for _, id := range e.Projects {
				ps = append(ps, names[id])
			}
			lines = append(lines, fmt.Sprintf("%s · %s [%s] %s", strings.Join(ps, " / "), e.Title, e.Status, e.Version))
		}
	case "待处理":
		for _, i := range st.Items {
			if (len(projects) == 0 || slices.Contains(projects, i.Project)) && (i.Status == "acceptance" || i.Status == "blocked") {
				lines = append(lines, names[i.Project]+" · "+i.Title+" · "+i.Result)
			}
		}
	case "项目依赖":
		for id, name := range names {
			for _, dep := range st.Profiles["project/"+id].Depends {
				if len(projects) == 0 || slices.Contains(projects, id) || slices.Contains(projects, dep) {
					lines = append(lines, name+" → "+names[dep])
				}
			}
		}
	}
	if len(lines) == 0 {
		return "工作台 · 暂无匹配的" + kind + "记录", nil
	}
	return fmt.Sprintf("工作台 · %s（%d）\n%s", kind, len(lines), strings.Join(lines[:min(20, len(lines))], "\n")), nil
}

func (s *Server) adjustPolicy(st *wb.State, t protocol.Task, policy string, plan *roomPlan) error {
	var item *wb.Item
	for n := range st.Items {
		i := &st.Items[n]
		if i.Task == t.ID && i.Open() {
			if item != nil {
				return errors.New("有多个工作项，请在工作台选择")
			}
			item = i
		}
	}
	if item == nil {
		return errors.New("当前没有进行中的工作项，可在下一条开发指令中指定策略")
	}
	if item.Status == "delivering" {
		return errors.New("提交或推送已开始，请查看工作台的实际结果")
	}
	if len(item.Repos) == 0 && policy != "local" {
		return errors.New("直连目录仅支持本地修改")
	}
	plan.only = true
	plan.notice = "仅本工作项生效 · " + displayPolicy(policy)
	item.Policy = policy
	switch item.Status {
	case "building":
		item.Move("building", plan.notice)
	case "checking":
		// Invalidate an in-flight verifier. It must acquire the delivery state before any commit.
		item.Move("blocked", "交付策略已调整，请重新检查")
		plan.notice += "，请重新检查"
	default:
		if policy == "local" {
			item.Move("local", "已保留本地文件")
			return nil
		}
		item.Move("checking", "交付策略已调整，正在重新检查")
		id := item.ID
		plan.after = func() { go s.processItem(id, false) }
	}
	return nil
}

func displayPolicy(policy string) string {
	switch policy {
	case "accept":
		return "等你验收后提交并推送"
	case "commit":
		return "仅本地提交"
	case "local":
		return "仅修改代码"
	default:
		return "验证通过后提交并推送"
	}
}
