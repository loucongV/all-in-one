package stats

import (
	"bufio"
	"encoding/json"
	"math"
	"os"
	"path/filepath"
	"sort"
	"strings"
	"time"

	"github.com/loucongV/all-in-one/internal/protocol"
)

// UsageBreakdown holds normalized token & turn metrics for an agent or bucket.
type UsageBreakdown struct {
	TotalTokens  int64 `json:"total_tokens"`
	InputTokens  int64 `json:"input_tokens"`  // uncached fresh input
	CachedTokens int64 `json:"cached_tokens"` // prompt cache read
	OutputTokens int64 `json:"output_tokens"`
	Turns        int   `json:"turns"`
}

func (u *UsageBreakdown) add(other UsageBreakdown) {
	u.TotalTokens += other.TotalTokens
	u.InputTokens += other.InputTokens
	u.CachedTokens += other.CachedTokens
	u.OutputTokens += other.OutputTokens
	u.Turns += other.Turns
}

// DailyUsageBucket is one calendar day in the 7d / 30d rolling trend.
type DailyUsageBucket struct {
	Date         string                    `json:"date"`
	DateLabel    string                    `json:"date_label"`
	Weekday      string                    `json:"weekday"`
	IsToday      bool                      `json:"is_today"`
	TotalTokens  int64                     `json:"total_tokens"`
	InputTokens  int64                     `json:"input_tokens"`
	CachedTokens int64                     `json:"cached_tokens"`
	OutputTokens int64                     `json:"output_tokens"`
	Turns        int                       `json:"turns"`
	ByAgent      map[string]UsageBreakdown `json:"by_agent"`
}

// AgentUsageSummary aggregates share & cache efficiency for one Agent over the window.
type AgentUsageSummary struct {
	Agent        string  `json:"agent"`
	TotalTokens  int64   `json:"total_tokens"`
	InputTokens  int64   `json:"input_tokens"`
	CachedTokens int64   `json:"cached_tokens"`
	OutputTokens int64   `json:"output_tokens"`
	Turns        int     `json:"turns"`
	SharePct     float64 `json:"share_pct"`
	CacheHitPct  float64 `json:"cache_hit_pct"`
}

// TopSessionUsage identifies the highest token-consuming tasks/sessions in the window.
type TopSessionUsage struct {
	ID           string    `json:"id"`
	TaskID       string    `json:"task_id,omitempty"`
	ProjectID    string    `json:"project_id,omitempty"`
	Title        string    `json:"title"`
	ProjectName  string    `json:"project_name"`
	Agent        string    `json:"agent"`
	TotalTokens  int64     `json:"total_tokens"`
	CachedTokens int64     `json:"cached_tokens"`
	Turns        int       `json:"turns"`
	LastActiveAt time.Time `json:"last_active_at"`
}

// UsageTrendReport is the full payload for GET /api/stats/usage.
type UsageTrendReport struct {
	Days            int                 `json:"days"`
	GeneratedAt     time.Time           `json:"generated_at"`
	TotalTokens     int64               `json:"total_tokens"`
	InputTokens     int64               `json:"input_tokens"`
	CachedTokens    int64               `json:"cached_tokens"`
	OutputTokens    int64               `json:"output_tokens"`
	TotalTurns      int                 `json:"total_turns"`
	ActiveDays      int                 `json:"active_days"`
	AvgDailyTokens  int64               `json:"avg_daily_tokens"`
	AvgDailyTurns   float64             `json:"avg_daily_turns"`
	CacheHitPct     float64             `json:"cache_hit_pct"`
	TopAgent        string              `json:"top_agent"`
	PrevPeriodTotal int64               `json:"prev_period_total"`
	DeltaPct        *float64            `json:"delta_pct,omitempty"`
	Daily           []DailyUsageBucket  `json:"daily"`
	ByAgent         []AgentUsageSummary `json:"by_agent"`
	TopSessions     []TopSessionUsage   `json:"top_sessions"`
}

// UsageScanDirs lets tests override local CLI directories cleanly.
type UsageScanDirs struct {
	CodexSessionsDir string
	ClaudeProjDir    string
	AIORunsDir       string
	AGYBrainDir      string
}

// DefaultUsageScanDirs resolves standard local directories under $HOME.
func DefaultUsageScanDirs() UsageScanDirs {
	home, _ := os.UserHomeDir()
	return UsageScanDirs{
		CodexSessionsDir: filepath.Join(home, ".codex", "sessions"),
		ClaudeProjDir:    filepath.Join(home, ".claude", "projects"),
		AIORunsDir:       filepath.Join(home, ".aio", "runs"),
		AGYBrainDir:      filepath.Join(home, ".gemini", "antigravity-cli", "brain"),
	}
}

type sessionAccum struct {
	id           string
	taskID       string
	projectID    string
	title        string
	projectName  string
	agent        string
	totalTokens  int64
	cachedTokens int64
	turns        int
	lastActiveAt time.Time
}

// BuildUsageTrendReport aggregates real 7d/30d token & turn usage from local CLI logs and AIO runs.
func BuildUsageTrendReport(snap protocol.StateSnapshot, days int, now time.Time, dirs UsageScanDirs) UsageTrendReport {
	if days <= 0 {
		days = 7
	}
	if days > 90 {
		days = 90
	}
	if now.IsZero() {
		now = time.Now()
	}
	loc := now.Location()
	today := time.Date(now.Year(), now.Month(), now.Day(), 0, 0, 0, 0, loc)
	windowStart := today.AddDate(0, 0, -(days - 1))
	prevStart := windowStart.AddDate(0, 0, -days)

	weekdays := []string{"周日", "周一", "周二", "周三", "周四", "周五", "周六"}
	daily := make([]DailyUsageBucket, days)
	dayIdx := make(map[string]int, days)
	for i := 0; i < days; i++ {
		d := windowStart.AddDate(0, 0, i)
		key := d.Format("2006-01-02")
		dayIdx[key] = i
		daily[i] = DailyUsageBucket{
			Date:      key,
			DateLabel: d.Format("01-02"),
			Weekday:   weekdays[d.Weekday()],
			IsToday:   i == days-1,
			ByAgent:   make(map[string]UsageBreakdown),
		}
	}

	// Build lookup maps from AIO snapshot to enrich session titles & link clicks back to Tasks.
	projByID := make(map[string]protocol.Project, len(snap.Projects))
	projByPath := make(map[string]protocol.Project, len(snap.Projects))
	for _, p := range snap.Projects {
		projByID[p.ID] = p
		if clean := filepath.Clean(p.RepoPath); clean != "" && clean != "." {
			projByPath[clean] = p
		}
	}
	taskByID := make(map[string]protocol.Task, len(snap.Tasks))
	for _, t := range snap.Tasks {
		taskByID[t.ID] = t
	}
	runByID := make(map[string]protocol.Run, len(snap.Runs))
	runBySessionID := make(map[string]protocol.Run, len(snap.Runs))
	for _, r := range snap.Runs {
		runByID[r.ID] = r
		if sid := strings.TrimSpace(r.SessionID); sid != "" {
			runBySessionID[sid] = r
		}
	}

	var prevPeriodTotal int64
	sessions := make(map[string]*sessionAccum)

	recordUsage := func(ts time.Time, agent string, u UsageBreakdown, sessKey, taskID, projectID, title, projectName string) {
		if ts.IsZero() || (u.TotalTokens <= 0 && u.Turns <= 0) {
			return
		}
		localTS := ts.In(loc)
		if localTS.Before(prevStart) {
			return
		}
		if localTS.Before(windowStart) {
			prevPeriodTotal += u.TotalTokens
			return
		}
		dateKey := localTS.Format("2006-01-02")
		idx, ok := dayIdx[dateKey]
		if !ok {
			return
		}
		b := &daily[idx]
		b.TotalTokens += u.TotalTokens
		b.InputTokens += u.InputTokens
		b.CachedTokens += u.CachedTokens
		b.OutputTokens += u.OutputTokens
		b.Turns += u.Turns

		ab := b.ByAgent[agent]
		ab.add(u)
		b.ByAgent[agent] = ab

		if sessKey != "" {
			sa, exists := sessions[sessKey]
			if !exists {
				sa = &sessionAccum{
					id:          sessKey,
					taskID:      taskID,
					projectID:   projectID,
					title:       title,
					projectName: projectName,
					agent:       agent,
				}
				sessions[sessKey] = sa
			}
			if sa.taskID == "" && taskID != "" {
				sa.taskID = taskID
			}
			if sa.title == "" && title != "" {
				sa.title = title
			}
			if sa.projectName == "" && projectName != "" {
				sa.projectName = projectName
			}
			sa.totalTokens += u.TotalTokens
			sa.cachedTokens += u.CachedTokens
			sa.turns += u.Turns
			if localTS.After(sa.lastActiveAt) {
				sa.lastActiveAt = localTS
			}
		}
	}

	resolveSessionMeta := func(sessionID, runID, cwd, fallbackAgent string) (sessKey, taskID, projectID, title, projectName string) {
		var run protocol.Run
		var found bool
		if runID != "" {
			run, found = runByID[runID]
		}
		if !found && sessionID != "" {
			run, found = runBySessionID[sessionID]
		}
		if found {
			t := taskByID[run.TaskID]
			p := projByID[run.ProjectID]
			taskID = run.TaskID
			projectID = run.ProjectID
			title = strings.TrimSpace(t.Title)
			if title == "" {
				title = fallbackAgent
			}
			projectName = p.Name
			if projectName == "" && t.FreeChat {
				projectName = "自由对话"
			}
			if taskID != "" {
				return "task:" + taskID, taskID, projectID, title, projectName
			}
			return "run:" + run.ID, "", projectID, title, projectName
		}
		// Standalone CLI session outside AIO
		if cwd != "" {
			clean := filepath.Clean(cwd)
			if p, ok := projByPath[clean]; ok {
				projectID = p.ID
				projectName = p.Name
			} else {
				projectName = filepath.Base(clean)
			}
		}
		if projectName == "" {
			projectName = "独立终端"
		}
		shortID := sessionID
		if len(shortID) > 8 {
			shortID = shortID[:8]
		}
		if shortID != "" {
			title = projectName + " · " + shortID
		} else {
			title = projectName
		}
		return fallbackAgent + ":" + sessionID, "", projectID, title, projectName
	}

	// 1. Scan Codex local sessions (~/.codex/sessions/YYYY/MM/DD/rollout-*.jsonl)
	seenCodexSessions := scanCodexSessions(dirs.CodexSessionsDir, prevStart, resolveSessionMeta, recordUsage)

	// 2. Scan Claude Code local sessions (~/.claude/projects/*/*.jsonl)
	seenClaudeSessions := scanClaudeSessions(dirs.ClaudeProjDir, prevStart, resolveSessionMeta, recordUsage)

	// 3. Scan AIO structured run event logs (~/.aio/runs/*/events.jsonl)
	//    Primary source for AGY tokens and fallback for any Codex/Claude sessions not found in native dirs.
	seenAGYSessions := scanAIORunEvents(dirs.AIORunsDir, prevStart, runByID, seenCodexSessions, seenClaudeSessions, resolveSessionMeta, recordUsage)

	// 4. Scan AGY native brain transcripts for turns on sessions outside AIO structured events
	scanAGYBrainTurns(dirs.AGYBrainDir, prevStart, seenAGYSessions, resolveSessionMeta, recordUsage)

	// Aggregate totals, agent summaries, and top sessions
	rep := UsageTrendReport{
		Days:            days,
		GeneratedAt:     now,
		PrevPeriodTotal: prevPeriodTotal,
		Daily:           daily,
	}

	agentTotals := make(map[string]*UsageBreakdown)
	for _, b := range daily {
		rep.TotalTokens += b.TotalTokens
		rep.InputTokens += b.InputTokens
		rep.CachedTokens += b.CachedTokens
		rep.OutputTokens += b.OutputTokens
		rep.TotalTurns += b.Turns
		if b.TotalTokens > 0 || b.Turns > 0 {
			rep.ActiveDays++
		}
		for ag, ab := range b.ByAgent {
			cur, ok := agentTotals[ag]
			if !ok {
				cur = &UsageBreakdown{}
				agentTotals[ag] = cur
			}
			cur.add(ab)
		}
	}

	if days > 0 {
		rep.AvgDailyTokens = rep.TotalTokens / int64(days)
		rep.AvgDailyTurns = math.Round((float64(rep.TotalTurns)/float64(days))*10) / 10
	}
	if denom := rep.InputTokens + rep.CachedTokens; denom > 0 {
		rep.CacheHitPct = math.Round((float64(rep.CachedTokens)/float64(denom))*1000) / 10
	}
	if prevPeriodTotal > 0 {
		delta := math.Round((float64(rep.TotalTokens-prevPeriodTotal)/float64(prevPeriodTotal))*1000) / 10
		rep.DeltaPct = &delta
	}

	for ag, ab := range agentTotals {
		share := 0.0
		if rep.TotalTokens > 0 {
			share = math.Round((float64(ab.TotalTokens)/float64(rep.TotalTokens))*1000) / 10
		} else if rep.TotalTurns > 0 {
			share = math.Round((float64(ab.Turns)/float64(rep.TotalTurns))*1000) / 10
		}
		cachePct := 0.0
		if denom := ab.InputTokens + ab.CachedTokens; denom > 0 {
			cachePct = math.Round((float64(ab.CachedTokens)/float64(denom))*1000) / 10
		}
		rep.ByAgent = append(rep.ByAgent, AgentUsageSummary{
			Agent:        ag,
			TotalTokens:  ab.TotalTokens,
			InputTokens:  ab.InputTokens,
			CachedTokens: ab.CachedTokens,
			OutputTokens: ab.OutputTokens,
			Turns:        ab.Turns,
			SharePct:     share,
			CacheHitPct:  cachePct,
		})
	}
	sort.Slice(rep.ByAgent, func(i, j int) bool {
		if rep.ByAgent[i].TotalTokens != rep.ByAgent[j].TotalTokens {
			return rep.ByAgent[i].TotalTokens > rep.ByAgent[j].TotalTokens
		}
		if rep.ByAgent[i].Turns != rep.ByAgent[j].Turns {
			return rep.ByAgent[i].Turns > rep.ByAgent[j].Turns
		}
		return rep.ByAgent[i].Agent < rep.ByAgent[j].Agent
	})
	if len(rep.ByAgent) > 0 {
		rep.TopAgent = rep.ByAgent[0].Agent
	}

	topList := make([]TopSessionUsage, 0, len(sessions))
	for _, sa := range sessions {
		if sa.totalTokens <= 0 && sa.turns <= 0 {
			continue
		}
		topList = append(topList, TopSessionUsage{
			ID:           sa.id,
			TaskID:       sa.taskID,
			ProjectID:    sa.projectID,
			Title:        sa.title,
			ProjectName:  sa.projectName,
			Agent:        sa.agent,
			TotalTokens:  sa.totalTokens,
			CachedTokens: sa.cachedTokens,
			Turns:        sa.turns,
			LastActiveAt: sa.lastActiveAt,
		})
	}
	sort.Slice(topList, func(i, j int) bool {
		if topList[i].TotalTokens != topList[j].TotalTokens {
			return topList[i].TotalTokens > topList[j].TotalTokens
		}
		return topList[i].Turns > topList[j].Turns
	})
	if len(topList) > 6 {
		topList = topList[:6]
	}
	rep.TopSessions = topList

	return rep
}

type sessionResolverFunc func(sessionID, runID, cwd, fallbackAgent string) (sessKey, taskID, projectID, title, projectName string)
type usageRecorderFunc func(ts time.Time, agent string, u UsageBreakdown, sessKey, taskID, projectID, title, projectName string)

// scanCodexSessions parses ~/.codex/sessions/**/*.jsonl for token_count events.
func scanCodexSessions(root string, since time.Time, resolve sessionResolverFunc, record usageRecorderFunc) map[string]bool {
	seen := make(map[string]bool)
	if root == "" {
		return seen
	}
	info, err := os.Stat(root)
	if err != nil || !info.IsDir() {
		return seen
	}

	_ = filepath.WalkDir(root, func(path string, d os.DirEntry, walkErr error) error {
		if walkErr != nil {
			return nil
		}
		if d.IsDir() {
			return nil
		}
		if !strings.HasSuffix(d.Name(), ".jsonl") {
			return nil
		}
		fi, err := d.Info()
		if err != nil || fi.ModTime().Before(since.Add(-24*time.Hour)) {
			return nil
		}

		f, err := os.Open(path)
		if err != nil {
			return nil
		}
		defer f.Close()

		var sessionID, cwd string
		var prevIn, prevCached, prevOut, prevTotal int64
		sc := bufio.NewScanner(f)
		sc.Buffer(make([]byte, 64*1024), 4*1024*1024)

		for sc.Scan() {
			line := sc.Bytes()
			if len(line) == 0 {
				continue
			}
			// Fast substring pre-filter to skip huge tool outputs without full JSON decode
			hasMeta := strings.Contains(string(line), `"session_meta"`)
			hasToken := strings.Contains(string(line), `"token_count"`)
			if !hasMeta && !hasToken {
				continue
			}

			var env struct {
				Timestamp string          `json:"timestamp"`
				Type      string          `json:"type"`
				Payload   json.RawMessage `json:"payload"`
			}
			if err := json.Unmarshal(line, &env); err != nil {
				continue
			}

			if env.Type == "session_meta" {
				var meta struct {
					ID  string `json:"id"`
					Cwd string `json:"cwd"`
				}
				if json.Unmarshal(env.Payload, &meta) == nil {
					if meta.ID != "" {
						sessionID = meta.ID
					}
					if meta.Cwd != "" {
						cwd = meta.Cwd
					}
				}
				continue
			}

			if env.Type != "event_msg" {
				continue
			}
			var ev struct {
				Type string `json:"type"`
				Info *struct {
					Total *struct {
						InputTokens  int64 `json:"input_tokens"`
						CachedTokens int64 `json:"cached_input_tokens"`
						OutputTokens int64 `json:"output_tokens"`
						TotalTokens  int64 `json:"total_tokens"`
					} `json:"total_token_usage"`
				} `json:"info"`
			}
			if err := json.Unmarshal(env.Payload, &ev); err != nil || ev.Type != "token_count" || ev.Info == nil || ev.Info.Total == nil {
				continue
			}
			tot := ev.Info.Total
			if tot.TotalTokens <= prevTotal {
				continue
			}

			dTotal := tot.TotalTokens - prevTotal
			dInRaw := max64(0, tot.InputTokens-prevIn)
			dCached := max64(0, tot.CachedTokens-prevCached)
			dOut := max64(0, tot.OutputTokens-prevOut)
			// Codex input_tokens includes cached_input_tokens
			dUncachedIn := max64(0, dInRaw-dCached)

			prevTotal = tot.TotalTokens
			prevIn = tot.InputTokens
			prevCached = tot.CachedTokens
			prevOut = tot.OutputTokens

			if sessionID == "" {
				sessionID = extractUUIDFromFilename(d.Name())
			}
			if sessionID != "" {
				seen[sessionID] = true
			}

			ts, err := time.Parse(time.RFC3339Nano, env.Timestamp)
			if err != nil {
				ts = fi.ModTime()
			}
			sessKey, taskID, projectID, title, projName := resolve(sessionID, "", cwd, "codex")
			record(ts, "codex", UsageBreakdown{
				TotalTokens:  dTotal,
				InputTokens:  dUncachedIn,
				CachedTokens: dCached,
				OutputTokens: dOut,
				Turns:        1,
			}, sessKey, taskID, projectID, title, projName)
		}
		return nil
	})

	return seen
}

// scanClaudeSessions parses ~/.claude/projects/*/*.jsonl for assistant message usage.
func scanClaudeSessions(root string, since time.Time, resolve sessionResolverFunc, record usageRecorderFunc) map[string]bool {
	seen := make(map[string]bool)
	if root == "" {
		return seen
	}
	info, err := os.Stat(root)
	if err != nil || !info.IsDir() {
		return seen
	}

	_ = filepath.WalkDir(root, func(path string, d os.DirEntry, walkErr error) error {
		if walkErr != nil || d.IsDir() || !strings.HasSuffix(d.Name(), ".jsonl") {
			return nil
		}
		fi, err := d.Info()
		if err != nil || fi.ModTime().Before(since.Add(-24*time.Hour)) {
			return nil
		}

		f, err := os.Open(path)
		if err != nil {
			return nil
		}
		defer f.Close()

		sessionID := strings.TrimSuffix(d.Name(), ".jsonl")
		var cwd string
		type msgUsage struct {
			ts time.Time
			u  UsageBreakdown
		}
		byMsgID := make(map[string]msgUsage)
		var anonymous []msgUsage

		sc := bufio.NewScanner(f)
		sc.Buffer(make([]byte, 64*1024), 4*1024*1024)
		for sc.Scan() {
			line := sc.Bytes()
			if !strings.Contains(string(line), `"input_tokens"`) {
				continue
			}
			var rec struct {
				Timestamp string `json:"timestamp"`
				Cwd       string `json:"cwd"`
				SessionID string `json:"sessionId"`
				Message   *struct {
					ID    string `json:"id"`
					Usage *struct {
						InputTokens              int64 `json:"input_tokens"`
						CacheCreationInputTokens int64 `json:"cache_creation_input_tokens"`
						CacheReadInputTokens     int64 `json:"cache_read_input_tokens"`
						OutputTokens             int64 `json:"output_tokens"`
					} `json:"usage"`
				} `json:"message"`
			}
			if err := json.Unmarshal(line, &rec); err != nil || rec.Message == nil || rec.Message.Usage == nil {
				continue
			}
			if rec.Cwd != "" {
				cwd = rec.Cwd
			}
			if rec.SessionID != "" {
				sessionID = rec.SessionID
			}
			u := rec.Message.Usage
			uncachedIn := u.InputTokens + u.CacheCreationInputTokens
			cached := u.CacheReadInputTokens
			out := u.OutputTokens
			tot := uncachedIn + cached + out
			if tot <= 0 {
				continue
			}
			ts, err := time.Parse(time.RFC3339Nano, rec.Timestamp)
			if err != nil {
				ts = fi.ModTime()
			}
			mu := msgUsage{
				ts: ts,
				u: UsageBreakdown{
					TotalTokens:  tot,
					InputTokens:  uncachedIn,
					CachedTokens: cached,
					OutputTokens: out,
					Turns:        1,
				},
			}
			if rec.Message.ID != "" {
				prev, exists := byMsgID[rec.Message.ID]
				if !exists || mu.u.TotalTokens >= prev.u.TotalTokens {
					byMsgID[rec.Message.ID] = mu
				}
			} else {
				anonymous = append(anonymous, mu)
			}
		}

		if len(byMsgID) == 0 && len(anonymous) == 0 {
			return nil
		}
		if sessionID != "" {
			seen[sessionID] = true
		}
		sessKey, taskID, projectID, title, projName := resolve(sessionID, "", cwd, "claude")
		for _, mu := range byMsgID {
			record(mu.ts, "claude", mu.u, sessKey, taskID, projectID, title, projName)
		}
		for _, mu := range anonymous {
			record(mu.ts, "claude", mu.u, sessKey, taskID, projectID, title, projName)
		}
		return nil
	})

	return seen
}

// scanAIORunEvents parses ~/.aio/runs/*/events.jsonl for structured protocol usage events.
func scanAIORunEvents(
	root string,
	since time.Time,
	runByID map[string]protocol.Run,
	seenCodex map[string]bool,
	seenClaude map[string]bool,
	resolve sessionResolverFunc,
	record usageRecorderFunc,
) map[string]bool {
	seenAGY := make(map[string]bool)
	if root == "" {
		return seenAGY
	}
	entries, err := os.ReadDir(root)
	if err != nil {
		return seenAGY
	}

	for _, entry := range entries {
		if !entry.IsDir() {
			continue
		}
		runID := entry.Name()
		evPath := filepath.Join(root, runID, "events.jsonl")
		fi, err := os.Stat(evPath)
		if err != nil || fi.ModTime().Before(since.Add(-24*time.Hour)) {
			continue
		}

		run := runByID[runID]
		agent := strings.ToLower(strings.TrimSpace(run.Agent))
		sessionID := strings.TrimSpace(run.SessionID)

		f, err := os.Open(evPath)
		if err != nil {
			continue
		}

		type stepSample struct {
			ts time.Time
			u  UsageBreakdown
		}
		agySteps := make(map[string]stepSample)
		var prevCodexTotal, prevCodexIn, prevCodexCached, prevCodexOut int64
		var codexDeltas []stepSample
		turnsByDay := make(map[string]int)
		var lastTurnTS time.Time

		sc := bufio.NewScanner(f)
		sc.Buffer(make([]byte, 64*1024), 4*1024*1024)
		for sc.Scan() {
			line := sc.Bytes()
			s := string(line)
			if !strings.Contains(s, `"usage"`) && !strings.Contains(s, `"turn_complete"`) {
				continue
			}
			var ev struct {
				Type              string `json:"type"`
				ItemID            string `json:"item_id"`
				Timestamp         string `json:"timestamp"`
				Agent             string `json:"agent"`
				ExternalSessionID string `json:"external_session_id"`
				Usage             *struct {
					InputTokens  int64 `json:"input_tokens"`
					OutputTokens int64 `json:"output_tokens"`
					CachedTokens int64 `json:"cached_tokens"`
					TotalTokens  int64 `json:"total_tokens"`
				} `json:"usage"`
			}
			if err := json.Unmarshal(line, &ev); err != nil {
				continue
			}
			if agent == "" && ev.Agent != "" {
				agent = strings.ToLower(strings.TrimSpace(ev.Agent))
			}
			if sessionID == "" && ev.ExternalSessionID != "" {
				sessionID = strings.TrimSpace(ev.ExternalSessionID)
			}
			ts, err := time.Parse(time.RFC3339Nano, ev.Timestamp)
			if err != nil {
				ts = fi.ModTime()
			}

			if ev.Type == "turn_complete" {
				localTS := ts.In(time.Local)
				dayKey := localTS.Format("2006-01-02")
				turnsByDay[dayKey]++
				if localTS.After(lastTurnTS) {
					lastTurnTS = localTS
				}
				continue
			}

			if ev.Type != "usage" || ev.Usage == nil {
				continue
			}
			u := ev.Usage
			if agent == "codex" {
				// Codex structured usage reports cumulative totals across the thread
				if u.TotalTokens <= prevCodexTotal {
					continue
				}
				dTot := u.TotalTokens - prevCodexTotal
				dInRaw := max64(0, u.InputTokens-prevCodexIn)
				dCached := max64(0, u.CachedTokens-prevCodexCached)
				dOut := max64(0, u.OutputTokens-prevCodexOut)
				dUncachedIn := max64(0, dInRaw-dCached)
				prevCodexTotal = u.TotalTokens
				prevCodexIn = u.InputTokens
				prevCodexCached = u.CachedTokens
				prevCodexOut = u.OutputTokens
				codexDeltas = append(codexDeltas, stepSample{
					ts: ts,
					u: UsageBreakdown{
						TotalTokens:  dTot,
						InputTokens:  dUncachedIn,
						CachedTokens: dCached,
						OutputTokens: dOut,
						Turns:        1,
					},
				})
			} else {
				// AGY emits two kinds of usage events:
				// 1) Per-step usage with item_id ("step-XXXX") -> exact token delta for that step
				// 2) Turn-end summary with empty item_id -> lifetime cumulative conversation total (skip to avoid attributing old multi-week history to today)
				if agent == "agy" && strings.TrimSpace(ev.ItemID) == "" {
					continue
				}
				stepKey := ev.ItemID
				if stepKey == "" {
					stepKey = ev.Timestamp
				}
				tot := u.InputTokens + u.CachedTokens + u.OutputTokens
				if tot < u.TotalTokens {
					tot = u.TotalTokens
				}
				if tot <= 0 {
					continue
				}
				sample := stepSample{
					ts: ts,
					u: UsageBreakdown{
						TotalTokens:  tot,
						InputTokens:  u.InputTokens,
						CachedTokens: u.CachedTokens,
						OutputTokens: u.OutputTokens,
					},
				}
				prev, exists := agySteps[stepKey]
				if !exists || sample.u.TotalTokens >= prev.u.TotalTokens {
					agySteps[stepKey] = sample
				}
			}
		}
		_ = f.Close()

		if agent == "" {
			continue
		}
		if agent == "codex" && sessionID != "" && seenCodex[sessionID] {
			continue
		}
		if agent == "claude" && sessionID != "" && seenClaude[sessionID] {
			continue
		}
		if agent == "agy" && sessionID != "" {
			seenAGY[sessionID] = true
		}

		sessKey, taskID, projectID, title, projName := resolve(sessionID, runID, run.WorktreePath, agent)
		if agent == "codex" {
			for _, d := range codexDeltas {
				record(d.ts, agent, d.u, sessKey, taskID, projectID, title, projName)
			}
			continue
		}

		// Record AGY/other step tokens
		for _, sample := range agySteps {
			record(sample.ts, agent, sample.u, sessKey, taskID, projectID, title, projName)
		}
		// Record turn_complete counts
		for dayKey, cnt := range turnsByDay {
			if t, err := time.ParseInLocation("2006-01-02", dayKey, time.Local); err == nil {
				record(t.Add(12*time.Hour), agent, UsageBreakdown{Turns: cnt}, sessKey, taskID, projectID, title, projName)
			}
		}
	}
	return seenAGY
}

// scanAGYBrainTurns counts recent AGY CLI conversation turns from ~/.gemini/antigravity-cli/brain/*/logs/transcript.jsonl
// for conversations not already captured in AIO structured run events.
func scanAGYBrainTurns(root string, since time.Time, seenAGY map[string]bool, resolve sessionResolverFunc, record usageRecorderFunc) {
	if root == "" {
		return
	}
	entries, err := os.ReadDir(root)
	if err != nil {
		return
	}
	for _, entry := range entries {
		if !entry.IsDir() {
			continue
		}
		convID := entry.Name()
		if seenAGY[convID] {
			continue
		}
		tPath := filepath.Join(root, convID, ".system_generated", "logs", "transcript.jsonl")
		fi, err := os.Stat(tPath)
		if err != nil || fi.ModTime().Before(since.Add(-24*time.Hour)) {
			continue
		}
		f, err := os.Open(tPath)
		if err != nil {
			continue
		}
		sc := bufio.NewScanner(f)
		sc.Buffer(make([]byte, 64*1024), 2*1024*1024)
		sessKey, taskID, projectID, title, projName := resolve(convID, "", "", "agy")
		for sc.Scan() {
			line := sc.Bytes()
			if !strings.Contains(string(line), `"USER_INPUT"`) {
				continue
			}
			var row struct {
				Type      string `json:"type"`
				CreatedAt string `json:"created_at"`
			}
			if json.Unmarshal(line, &row) != nil || row.Type != "USER_INPUT" {
				continue
			}
			ts, err := time.Parse(time.RFC3339Nano, row.CreatedAt)
			if err != nil {
				continue
			}
			record(ts, "agy", UsageBreakdown{Turns: 1}, sessKey, taskID, projectID, title, projName)
		}
		_ = f.Close()
	}
}

func extractUUIDFromFilename(name string) string {
	base := strings.TrimSuffix(name, ".jsonl")
	// Format: rollout-2026-12-11T23-50-50-01a265cc-bbd9-7761-8931-b4a3cdd7884e
	if len(base) >= 36 {
		cand := base[len(base)-36:]
		if strings.Count(cand, "-") == 4 {
			return cand
		}
	}
	return base
}

func max64(a, b int64) int64 {
	if a > b {
		return a
	}
	return b
}
