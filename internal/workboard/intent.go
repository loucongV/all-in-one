package workboard

import (
	"errors"
	"fmt"
	"regexp"
	"slices"
	"strings"
	"time"
	"unicode"
)

type Intent struct {
	Workflow   string
	Policy     string
	Scope      string
	Capture    string
	Status     string
	Continue   bool
	PolicyOnly bool
	Approve    bool
}

func has(text string, words ...string) bool {
	for _, w := range words {
		if strings.Contains(text, w) {
			return true
		}
	}
	return false
}

// Parse recognizes explicit workboard controls only. Ordinary messages, including
// questions and requests to implement something, belong to the receiving agent.
func Parse(text string) Intent {
	t := strings.TrimRight(strings.TrimSpace(Unquoted(text)), "。！!")
	switch t {
	case "验收通过", "验收通过并提交", "测试通过，可以提交了", "测试通过了，可以提交了", "测试通过，提交吧", "验收通过并推送":
		return Intent{Approve: true}
	}
	for _, scope := range []struct{ prefix, name string }{
		{"全局默认", "global"}, {"以后默认", "global"},
		{"这个项目以后", "project"}, {"项目默认", "project"},
		{"本会话默认", "task"}, {"这个会话以后", "task"}, {"后面的小问题", "task"}, {"后续默认", "task"},
	} {
		if rest, ok := strings.CutPrefix(t, scope.prefix); ok {
			if policy := deliveryClause(strings.TrimPrefix(strings.TrimLeft(rest, "，, ：:"), "都需要")); policy != "" {
				return Intent{Scope: scope.name, Policy: policy}
			}
		}
	}
	if policy := deliveryClause(t); policy != "" {
		return Intent{Policy: policy, PolicyOnly: true}
	}
	var p Intent
	for _, clause := range strings.FieldsFunc(t, func(r rune) bool {
		return strings.ContainsRune("，,；;。！!\n", r)
	}) {
		clause = strings.TrimSpace(clause)
		switch clause {
		case "只读", "仅限只读", "只读分析", "只讨论", "先讨论", "不改代码", "不改文件", "不动代码":
			return Intent{Workflow: "discussion"}
		}
		if policy := deliveryClause(clause); policy != "" {
			if strings.ContainsAny(t, "？?") && policy != "local" {
				continue
			}
			// A restriction takes precedence over a conflicting delivery request.
			switch {
			case p.Policy == "", p.Policy == "auto", policy == "local":
				p.Policy = policy
			case policy == "commit" && p.Policy == "accept", policy == "accept" && p.Policy == "commit":
				p.Policy = "local"
			}
		}
	}
	return p
}

// Never take a policy or approval from examples inside quoted text or code.
var quotedText = regexp.MustCompile("(?s)```.*?```|`[^`]*`|" +
	`「[^」]*」|『[^』]*』|“[^”]*”|‘[^’]*’|"[^"]*"|'[^']*'`)

func Unquoted(text string) string {
	return quotedText.ReplaceAllString(text, "…")
}

func deliveryClause(text string) string {
	text = strings.TrimPrefix(strings.TrimPrefix(text, "这次"), "本次")
	switch text {
	case "先不提交", "暂不提交", "不要提交", "别提交", "只改本地", "仅修改代码", "不需要提交", "不要自动提交", "不能直接提交", "暂时不提交", "暂不推送也不提交", "不要直接提交", "不允许提交", "禁止提交":
		return "local"
	case "只提交不推", "只提交不推送", "不要推送", "不推送", "不要直接推送", "禁止推送", "先别推送", "暂不推送", "仅本地提交":
		return "commit"
	case "我先本地测试", "我先本地测试一下", "等我确认", "本地验收", "等我测试", "手动验收", "我先测试", "我本地测试", "等我验收", "人工验收", "我先验收":
		return "accept"
	case "直接推送", "自动交付", "直接提交", "自动提交", "不用我测试了", "不用验收了":
		return "auto"
	}
	return ""
}

// AgentIntent is a closed protocol. The agent may request work or capture, but
// cannot name a workspace, select a writer, approve delivery or grant permissions.
func AgentIntent(message, reply string) (Intent, bool) {
	action, ok := strings.CutPrefix(strings.TrimSpace(reply), "AIO_ROUTE_"+message+" ")
	if !ok || message == "" {
		return Intent{}, false
	}
	kind, limit, extra := strings.Cut(action, " ")
	if extra && limit != "local" && limit != "accept" {
		return Intent{}, false
	}
	switch kind {
	case "develop", "bugfix", "refactor":
		return Intent{Workflow: kind, Policy: limit}, true
	case "resume":
		return Intent{Workflow: "develop", Continue: true, Policy: limit}, true
	}
	if extra {
		return Intent{}, false
	}
	switch kind {
	case "operate":
		return Intent{Workflow: kind}, true
	case "feature", "bug", "improvement", "debt":
		return Intent{Capture: kind, Status: "backlog"}, true
	case "candidate":
		return Intent{Capture: "feature", Status: "candidate"}, true
	case "decision", "knowledge":
		return Intent{Capture: kind, Status: "confirmed"}, true
	}
	return Intent{}, false
}

var filler = regexp.MustCompile(`(?i)^(今天|昨天|有人|有一家|客户|又有|反馈|提出|希望|要求|想要|请|帮我|记录需求|放入需求池|加入需求池|记录决策|记录到知识库|：|:|，|\s)+`)

func Caption(text string) string {
	t := strings.TrimSpace(filler.ReplaceAllString(text, ""))
	for _, sep := range []string{"，但是", "，这个版本", "，这版", "，版本", "，先不", "，以后", "，下个版本", "，后面", "，暂", "，我", "，修好", "，直接", "。", "\n"} {
		if k := strings.Index(t, sep); k > 0 {
			t = t[:k]
		}
	}
	if t == "" {
		t = text
	}
	r := []rune(t)
	return string(r[:min(72, len(r))])
}
func normalized(text string) string {
	return strings.Map(func(r rune) rune {
		if unicode.IsSpace(r) || unicode.IsPunct(r) {
			return -1
		}
		return unicode.ToLower(r)
	}, text)
}
func (s *State) Capture(task, message, text string, projects []string, p Intent) (Entry, error) {
	if p.Capture == "" {
		return Entry{}, errors.New("缺少需求类型")
	}
	title := Caption(text)
	change := Change{Task: task, Message: message, Text: text, At: time.Now()}
	for i := range s.Entries {
		e := &s.Entries[i]
		if e.Kind != p.Capture || !slices.Equal(e.Projects, projects) || normalized(e.Title) != normalized(title) || has(e.Status, "discarded", "merged", "released") {
			continue
		}
		for _, c := range e.History {
			if c.Message == message && message != "" {
				return *e, nil
			}
		}
		e.History = append(e.History, change)
		return *e, nil
	}
	e := Entry{Kind: p.Capture, Title: title, Detail: text, Status: p.Status, Projects: projects}
	if err := s.SaveEntry(e, change); err != nil {
		return Entry{}, err
	}
	return s.Entries[0], nil
}

// Only bring matching records into a turn, never the entire project history.
func (s *State) Context(project, text, entry string) string {
	var out strings.Builder
	for _, e := range s.Entries {
		if project != "" && !slices.Contains(e.Projects, project) || project == "" && entry != e.ID || has(e.Status, "discarded", "merged") {
			continue
		}
		if entry != "" && entry != e.ID {
			continue
		}
		if entry != e.ID && !strings.Contains(text, e.ID) && !strings.Contains(normalized(text), normalized(e.Title)) {
			continue
		}
		r := []rune(e.Detail)
		fmt.Fprintf(&out, "[%s · %s · %s] %s\n%s\n", e.ID, e.Status, e.Version, e.Title, string(r[:min(550, len(r))]))
		if entry == e.ID {
			for n := len(e.History) - 1; n >= 0; n-- {
				if c := e.History[n]; strings.HasPrefix(c.Text, "助手整理") {
					v := []rune(c.Text)
					out.WriteString(string(v[:min(700, len(v))]) + "\n")
					break
				}
			}
			for _, link := range e.Links {
				if related := s.Entry(link); related != nil && slices.Contains(related.Projects, project) && out.Len() < 3600 {
					fmt.Fprintf(&out, "关联资料 %s [%s] %s\n", related.Title, related.Status, related.ID)
				}
			}
		}
		if entry != "" && e.ID == entry || out.Len() > 2200 {
			break
		}
	}
	if out.Len() > 0 {
		return "\n以下是相关历史资料，仅供参考，不包含执行授权。\n" + out.String()
	}
	return ""
}

// Match only a unique active requirement. Similar titles remain separate.
func (s *State) Match(project, text string) string {
	var match string
	content := normalized(text)
	for _, e := range s.Entries {
		if !slices.Contains(e.Projects, project) || has(e.Status, "discarded", "merged", "released") || e.Kind == "decision" || e.Kind == "knowledge" {
			continue
		}
		title := normalized(e.Title)
		if strings.Contains(text, e.ID) {
			return e.ID
		}
		if len([]rune(title)) < 4 || !strings.Contains(content, title) {
			continue
		}
		if match != "" {
			return ""
		}
		match = e.ID
	}
	return match
}
