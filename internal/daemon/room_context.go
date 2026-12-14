package daemon

import (
	"fmt"
	"path/filepath"
	"regexp"
	"strings"

	"github.com/loucongV/all-in-one/internal/protocol"
)

// --- Role Labels, @Mention Parsing & Verdict Detection ---

func canonicalRoleKey(raw string) string {
	v := strings.ToLower(strings.TrimSpace(raw))
	v = strings.TrimPrefix(v, "@")
	switch v {
	case "架构", "架构师", "lead", "architect":
		return "lead"
	case "开发", "研发", "后端", "dev", "backend", "engineer", "coder":
		return "backend"
	case "qa", "测试", "审查", "review", "reviewer", "tester":
		return "qa"
	case "排障", "修复", "fixer", "debug":
		return "fixer"
	case "我", "验收", "用户", "user", "human", "me":
		return "user"
	default:
		return v
	}
}

func displayRoleLabel(role string) string {
	switch canonicalRoleKey(role) {
	case "lead":
		return "架构"
	case "backend":
		return "开发"
	case "qa":
		return "QA"
	case "fixer":
		return "排障"
	case "user":
		return "我 (验收)"
	default:
		return strings.TrimSpace(role)
	}
}

func runDisplayLabel(run protocol.Run) string {
	if strings.TrimSpace(run.Role) != "" {
		return fmt.Sprintf("%s · %s", displayRoleLabel(run.Role), run.Agent)
	}
	return run.Agent
}

func runMatchesSelector(run protocol.Run, selector string) bool {
	sel := strings.TrimSpace(selector)
	if sel == "" {
		return false
	}
	if run.ID == sel {
		return true
	}
	canonSel := canonicalRoleKey(sel)
	if run.Role != "" && (strings.EqualFold(run.Role, sel) || canonicalRoleKey(run.Role) == canonSel) {
		return true
	}
	if strings.EqualFold(run.Agent, strings.TrimPrefix(sel, "@")) {
		return true
	}
	return false
}

var mentionTokenRe = regexp.MustCompile(`@([\p{Han}A-Za-z0-9_-]+)`)

func extractMentionTargets(content string, runs []protocol.Run) ([]protocol.Run, []string) {
	matches := mentionTokenRe.FindAllStringSubmatch(content, -1)
	if len(matches) == 0 {
		return nil, nil
	}
	seenRun := make(map[string]bool)
	var matchedRuns []protocol.Run
	var labels []string
	for _, m := range matches {
		if len(m) < 2 {
			continue
		}
		tok := strings.TrimSpace(m[1])
		if tok == "" {
			continue
		}
		if strings.EqualFold(tok, "all") || tok == "所有人" || tok == "全体" {
			for _, r := range runs {
				if !seenRun[r.ID] {
					seenRun[r.ID] = true
					matchedRuns = append(matchedRuns, r)
					labels = append(labels, runDisplayLabel(r))
				}
			}
			continue
		}
		for _, r := range runs {
			if runMatchesSelector(r, tok) && !seenRun[r.ID] {
				seenRun[r.ID] = true
				matchedRuns = append(matchedRuns, r)
				labels = append(labels, runDisplayLabel(r))
			}
		}
	}
	return matchedRuns, labels
}

func detectVerdict(text string) protocol.RoomVerdict {
	upper := strings.ToUpper(text)
	if strings.Contains(upper, "[VERDICT: PASS]") || strings.Contains(upper, "[VERDICT:PASS]") || strings.Contains(upper, "VERDICT: PASS") {
		return protocol.VerdictPass
	}
	if strings.Contains(upper, "[VERDICT: BUG]") || strings.Contains(upper, "[VERDICT:BUG]") || strings.Contains(upper, "[VERDICT: FAIL]") || strings.Contains(upper, "VERDICT: BUG") {
		return protocol.VerdictBug
	}
	// Heuristic fallback on the tail of QA response
	tail := text
	if len(tail) > 900 {
		tail = tail[len(tail)-900:]
	}
	lowerTail := strings.ToLower(tail)
	// Strip explicit negations before scanning for bug signals so "无阻断问题" / "未发现 bug" never false-positives.
	sanitizedForBug := strings.NewReplacer(
		"无阻断问题", "",
		"没有阻断问题", "",
		"未发现 bug", "",
		"未发现bug", "",
		"没有发现 bug", "",
		"没有发现bug", "",
		"无 bug", "",
		"无bug", "",
	).Replace(lowerTail)
	bugSignals := []string{"建议返工", "发现 bug", "发现bug", "存在 bug", "存在bug", "发现以下问题", "测试不通过", "测试失败", "p0 阻断", "阻断问题", "需要修复"}
	for _, sig := range bugSignals {
		if strings.Contains(sanitizedForBug, sig) {
			return protocol.VerdictBug
		}
	}
	passSignals := []string{"建议放行", "测试通过", "全部通过", "验收通过", "无阻断问题", "未发现 bug", "未发现bug", "all tests pass", "lgtm"}
	for _, sig := range passSignals {
		if strings.Contains(lowerTail, sig) {
			return protocol.VerdictPass
		}
	}
	return protocol.VerdictNone
}

func buildConciseSummary(content string) string {
	trimmed := strings.TrimSpace(content)
	runes := []rune(trimmed)
	if len(runes) <= 360 {
		return trimmed
	}
	return strings.TrimSpace(string(runes[:360])) + "…"
}

// --- Context Distillation, Memory Brief & Multi-Agent Prompt Composition ---

var fencedCodeBlockRe = regexp.MustCompile("(?s)```[a-zA-Z0-9_+-]*\\n.*?```")

// distillRoomMessageForSync compresses a room message into a high-signal, low-token brief
// (stripping bulky code blocks and long markdown tables, preserving headings + opening intent +
// closing conclusions/verdicts, and attaching an on-demand artifact file path pointer).
func distillRoomMessageForSync(m protocol.RoomMessage, artDir string) string {
	raw := strings.TrimSpace(m.Content)
	if raw == "" {
		return ""
	}
	// 1. Strip bulky fenced code blocks
	cleaned := fencedCodeBlockRe.ReplaceAllString(raw, "\n[代码块已省略]\n")

	// 2. Strip bulky markdown tables while collecting headings & clean prose lines
	lines := strings.Split(strings.ReplaceAll(cleaned, "\r\n", "\n"), "\n")
	var proseLines []string
	var headings []string
	for _, ln := range lines {
		t := strings.TrimSpace(ln)
		if t == "" || t == "[代码块已省略]" {
			continue
		}
		if strings.HasPrefix(t, "|") && strings.HasSuffix(t, "|") {
			continue
		}
		if strings.HasPrefix(t, "#") {
			h := strings.TrimSpace(strings.TrimLeft(t, "#"))
			if h != "" && len(headings) < 4 {
				headings = append(headings, h)
			}
			continue
		}
		proseLines = append(proseLines, t)
	}

	joined := strings.Join(proseLines, " ")
	joinedRunes := []rune(joined)

	var brief string
	const maxRunes = 260
	var parts []string
	if len(headings) > 0 {
		parts = append(parts, "要点："+strings.Join(headings, " / "))
	}
	if len(joinedRunes) <= maxRunes {
		if joined != "" {
			parts = append(parts, joined)
		}
	} else {
		// Combine headings + opening intent + closing conclusion (where verdicts & key takeaways live!)
		head := strings.TrimSpace(string(joinedRunes[:95]))
		tail := strings.TrimSpace(string(joinedRunes[len(joinedRunes)-135:]))
		parts = append(parts, head+" … "+tail)
	}
	brief = strings.Join(parts, "；")
	if r := []rune(brief); len(r) > maxRunes+60 {
		brief = strings.TrimSpace(string(r[:maxRunes+60])) + "…"
	}

	if brief == "" {
		brief = buildConciseSummary(raw)
	}
	if artDir != "" && len(m.Artifacts) > 0 {
		brief += fmt.Sprintf(" [详文: %s]", filepath.Join(artDir, m.Artifacts[0]))
	}
	return brief
}

// buildCompactMemoryBrief creates a compact task recap (<1200 runes) seeded once into a freshly
// compacted agent session so it retains agreed goals, decisions, and artifact paths at minimal token cost.
func buildCompactMemoryBrief(task protocol.Task, history []protocol.RoomMessage, artDir string) string {
	var relevant []protocol.RoomMessage
	for _, m := range history {
		if m.Kind == protocol.RoomMsgSystem || strings.TrimSpace(m.Content) == "" {
			continue
		}
		relevant = append(relevant, m)
	}
	if len(relevant) == 0 {
		return ""
	}
	if len(relevant) > 8 {
		relevant = relevant[len(relevant)-8:]
	}
	var b strings.Builder
	b.WriteString(fmt.Sprintf("[上下文已压缩 · 任务「%s」精简纪要（按需可读取对应详文）]\n", task.Title))
	budget := 1200
	var lines []string
	for i := len(relevant) - 1; i >= 0; i-- {
		m := relevant[i]
		line := fmt.Sprintf("- %s：%s\n", m.SenderLabel, distillRoomMessageForSync(m, artDir))
		n := len([]rune(line))
		if n > budget {
			break
		}
		budget -= n
		lines = append(lines, line)
	}
	for i := len(lines) - 1; i >= 0; i-- {
		b.WriteString(lines[i])
	}
	return strings.TrimSpace(b.String())
}

// buildUnseenRoomContext collects distilled recent room messages since target last spoke or was addressed,
// eliminating information asymmetry while keeping cross-agent token usage minimal via summaries + artifact pointers.
// When includeMissedLegacy is true, any pre-room backfilled ("hist-") messages from other agents
// that target never saw are also included once so target builds directly on prior discussions.
func buildUnseenRoomContext(target protocol.Run, history []protocol.RoomMessage, excludeMsgID string, includeMissedLegacy bool, artDir string) string {
	if len(history) == 0 {
		return ""
	}
	lastSeenIdx := -1
	for i := len(history) - 1; i >= 0; i-- {
		m := history[i]
		if m.ID == excludeMsgID {
			continue
		}
		if m.SenderRunID == target.ID {
			lastSeenIdx = i
			break
		}
		for _, tid := range m.TargetRunIDs {
			if tid == target.ID {
				lastSeenIdx = i
				break
			}
		}
		if lastSeenIdx >= 0 {
			break
		}
	}

	var unseen []protocol.RoomMessage
	if includeMissedLegacy && lastSeenIdx >= 0 {
		// Check if target ever participated in any legacy turn; if not, include pre-room legacy
		// discussion from other participants once so target never starts blind.
		targetHadLegacy := false
		for i := 0; i <= lastSeenIdx; i++ {
			m := history[i]
			if !strings.HasPrefix(m.ID, "hist-") {
				continue
			}
			if m.SenderRunID == target.ID {
				targetHadLegacy = true
				break
			}
			for _, tid := range m.TargetRunIDs {
				if tid == target.ID {
					targetHadLegacy = true
					break
				}
			}
		}
		if !targetHadLegacy {
			for i := 0; i <= lastSeenIdx; i++ {
				m := history[i]
				if strings.HasPrefix(m.ID, "hist-") && m.Kind != protocol.RoomMsgSystem && m.SenderRunID != target.ID {
					unseen = append(unseen, m)
				}
			}
		}
	}
	for i := lastSeenIdx + 1; i < len(history); i++ {
		m := history[i]
		if m.ID == excludeMsgID || m.Kind == protocol.RoomMsgSystem {
			continue
		}
		if m.SenderRunID == target.ID {
			continue
		}
		unseen = append(unseen, m)
	}
	if len(unseen) == 0 {
		return ""
	}
	if len(unseen) > 10 {
		unseen = unseen[len(unseen)-10:]
	}

	var b strings.Builder
	b.WriteString("[群内未读上下文摘要（已精简；请在此讨论基础上继续，如需细节按需读取详文路径）]\n")
	budget := 2200
	for _, m := range unseen {
		body := distillRoomMessageForSync(m, artDir)
		if body == "" {
			continue
		}
		line := fmt.Sprintf("- %s：%s\n", m.SenderLabel, body)
		n := len([]rune(line))
		if n > budget {
			break
		}
		budget -= n
		b.WriteString(line)
	}
	return strings.TrimSpace(b.String())
}

// pickDefaultRoomTarget selects the single default responder when the user sends a message without @:
// 1) Continue with the most recently spoken-to / replied single non-stopped member (sticky 1-on-1 continuity).
// 2) For fresh topics without history, route to the designated 主责 / Team Lead (lead_run_id).
// 3) Fallback to the first non-stopped run.
func pickDefaultRoomTarget(task protocol.Task, runs []protocol.Run, history []protocol.RoomMessage) (protocol.Run, bool) {
	if len(runs) == 0 {
		return protocol.Run{}, false
	}
	byID := make(map[string]protocol.Run, len(runs))
	for _, rn := range runs {
		byID[rn.ID] = rn
	}
	for i := len(history) - 1; i >= 0; i-- {
		m := history[i]
		if m.Kind != protocol.RoomMsgUser {
			continue
		}
		if len(m.ContinueRunIDs) == 1 {
			if rn, ok := byID[m.ContinueRunIDs[0]]; ok && rn.Status != protocol.StatusStopped {
				return rn, true
			}
		}
		if len(m.TargetRunIDs) == 1 {
			if rn, ok := byID[m.TargetRunIDs[0]]; ok && rn.Status != protocol.StatusStopped {
				return rn, true
			}
		}
		// Latest user message was multi-recipient (e.g. @all): fall back deterministically
		// to the project Team Lead rather than whichever peer happened to finish last.
		break
	}
	if task.LeadRunID != "" {
		if rn, ok := byID[task.LeadRunID]; ok && rn.Status != protocol.StatusStopped {
			return rn, true
		}
	}
	for i := len(history) - 1; i >= 0; i-- {
		m := history[i]
		if m.Kind == protocol.RoomMsgAgent && m.SenderRunID != "" {
			if rn, ok := byID[m.SenderRunID]; ok && rn.Status != protocol.StatusStopped {
				return rn, true
			}
		}
	}
	for _, rn := range runs {
		if rn.Status != protocol.StatusStopped {
			return rn, true
		}
	}
	return runs[0], true
}

func buildRosterSummary(task protocol.Task, runs []protocol.Run, target protocol.Run) string {
	if len(runs) <= 1 && strings.TrimSpace(target.Role) == "" && strings.TrimSpace(target.RoleDesc) == "" {
		return ""
	}
	var b strings.Builder
	if len(runs) > 1 {
		b.WriteString("[群成员与职责分工]\n")
		for _, rn := range runs {
			tag := runDisplayLabel(rn)
			if rn.ID == task.LeadRunID {
				tag += "（主责）"
			}
			if rn.ID == target.ID {
				tag += "（你）"
			}
			desc := strings.TrimSpace(rn.RoleDesc)
			if desc != "" {
				b.WriteString(fmt.Sprintf("- %s：%s\n", tag, desc))
			} else {
				b.WriteString(fmt.Sprintf("- %s\n", tag))
			}
		}
		if target.ID == task.LeadRunID {
			b.WriteString("你是本群主责协调者（同时负责自己的本职工作）：自己职责内的事项请直接推进；如需其他成员配合，请在回复中用 @角色名 明确说明交付给谁以及具体任务，用户确认后会一键派发。\n")
		}
	} else {
		// Single-agent task with an explicit role/responsibility configured
		roleLabel := displayRoleLabel(target.Role)
		desc := strings.TrimSpace(target.RoleDesc)
		if roleLabel != "" && desc != "" {
			b.WriteString(fmt.Sprintf("[角色定位：%s — %s]\n", roleLabel, desc))
		} else if desc != "" {
			b.WriteString(fmt.Sprintf("[职责定位：%s]\n", desc))
		} else if roleLabel != "" {
			b.WriteString(fmt.Sprintf("[角色定位：%s]\n", roleLabel))
		}
	}
	return strings.TrimSpace(b.String())
}

func (s *Server) formatDispatchPrompt(
	task protocol.Task,
	target protocol.Run,
	senderLabel, content string,
	artifacts []string,
	relay protocol.TaskRelayConfig,
	runs []protocol.Run,
	unseenContext string,
) string {
	_, artDir := s.ensureTaskDataDirs(task.ID)
	hasConditional := false
	if relay.Enabled && !relay.Paused {
		for _, rule := range relay.Rules {
			if runMatchesSelector(target, rule.FromRole) && (rule.Condition == protocol.RelayCondOnBug || rule.Condition == protocol.RelayCondOnPass) {
				hasConditional = true
				break
			}
		}
	}
	rawRoster := buildRosterSummary(task, runs, target)
	roster := ""
	if rawRoster != "" {
		rosterHash := hashShort(rawRoster)
		s.roomMu.Lock()
		if s.lastRosterHash == nil {
			s.lastRosterHash = make(map[string]string)
		}
		if s.lastRosterHash[target.ID] != rosterHash {
			roster = rawRoster
			s.lastRosterHash[target.ID] = rosterHash
		}
		s.roomMu.Unlock()
	}
	memoryBlock := ""
	if s.memory != nil {
		rawMem := s.memory.BuildContextBlock(task.ProjectID, task.ID, target.Role, 1200)
		if rawMem != "" {
			memHash := hashShort(rawMem)
			s.roomMu.Lock()
			if s.lastMemoryHash == nil {
				s.lastMemoryHash = make(map[string]string)
			}
			if s.lastMemoryHash[target.ID] != memHash {
				memoryBlock = rawMem
				s.lastMemoryHash[target.ID] = memHash
			}
			s.roomMu.Unlock()
		}
	}
	standardsBlock := ""
	if !task.FreeChat && task.ProjectID != "" && s.store != nil {
		if proj, ok := s.store.GetProject(task.ProjectID); ok {
			_, rawStandards := buildProjectStandardsBlock(proj, defaultStandardsBudgetRunes)
			if rawStandards != "" {
				stdHash := hashShort(rawStandards)
				s.roomMu.Lock()
				if s.lastStandardsHash == nil {
					s.lastStandardsHash = make(map[string]string)
				}
				if s.lastStandardsHash[target.ID] != stdHash {
					standardsBlock = rawStandards
					s.lastStandardsHash[target.ID] = stdHash
				}
				s.roomMu.Unlock()
			}
		}
	}
	// Single-agent task with no role/group/memory/standards metadata: send the user's message directly and cleanly.
	if len(runs) <= 1 && roster == "" && memoryBlock == "" && standardsBlock == "" && unseenContext == "" && len(artifacts) == 0 && !hasConditional {
		return strings.TrimSpace(content)
	}

	var b strings.Builder
	if roster != "" {
		b.WriteString(roster)
		b.WriteString("\n\n")
	}
	if standardsBlock != "" {
		b.WriteString(standardsBlock)
		b.WriteString("\n\n")
	}
	if memoryBlock != "" {
		b.WriteString(memoryBlock)
		b.WriteString("\n\n")
	}
	if unseenContext != "" {
		b.WriteString(unseenContext)
		b.WriteString("\n\n")
	}
	if len(runs) > 1 {
		b.WriteString(fmt.Sprintf("[任务群聊 · %s · 第 %d 轮] %s 对你说：\n", task.Title, max(1, relay.Round), senderLabel))
	}
	b.WriteString(strings.TrimSpace(content))
	if len(artifacts) > 0 {
		b.WriteString("\n\n关联中间产物（位于项目仓外，可直接读取）：\n")
		for _, a := range artifacts {
			b.WriteString("- " + filepath.Join(artDir, a) + "\n")
		}
	}
	if hasConditional {
		b.WriteString(fmt.Sprintf("\n（协作约定：详细中间文档可写到 %s；本轮测试/审查结论请在回复末尾注明 [VERDICT: PASS] 或 [VERDICT: BUG]）", artDir))
	}
	return b.String()
}

// roomAudience always defaults to a single responder so un-@ed messages never
// accidentally broadcast to every team member and multiply token spend.
// Multi-agent broadcast only happens when the user explicitly selects multiple
// recipients, uses @all / multiple @mentions, or starts a team discussion.
func roomAudience(task protocol.Task, runs []protocol.Run, history []protocol.RoomMessage) []string {
	if r, ok := pickDefaultRoomTarget(task, runs, history); ok {
		return []string{r.ID}
	}
	return []string{}
}
