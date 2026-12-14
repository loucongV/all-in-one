package stats

import (
	"bytes"
	"context"
	"os/exec"
	"sort"
	"strings"
	"time"

	"github.com/charmbracelet/x/ansi"
	"github.com/loucongV/all-in-one/internal/adapter"
	"github.com/loucongV/all-in-one/internal/protocol"
)

// AgentStat aggregates task run counts and elapsed time for one Agent.
type AgentStat struct {
	Agent        string
	TotalRuns    int
	ActiveRuns   int
	DoneRuns     int
	ErrorRuns    int
	TotalSeconds int64
}

// ProjectStat aggregates activity for one Project.
type ProjectStat struct {
	ProjectID    string
	ProjectName  string
	TaskCount    int
	RunCount     int
	ActiveCount  int
	TotalSeconds int64
}

// DayBucket counts runs started on a given calendar day.
type DayBucket struct {
	DateLabel string // e.g. "11-25"
	Weekday   string // e.g. "周三"
	RunCount  int
}

// Report is the aggregated analytics snapshot rendered in the Stats modal.
type Report struct {
	TotalProjects int
	TotalTasks    int
	TotalRuns     int
	ActiveRuns    int
	WaitingRuns   int
	DoneRuns      int
	TotalSeconds  int64

	ByAgent   []AgentStat
	ByProject []ProjectStat
	Last7Days []DayBucket
}

// BuildReport computes project, agent, and 7-day trend metrics from a StateSnapshot.
func BuildReport(snap protocol.StateSnapshot, now time.Time) Report {
	if now.IsZero() {
		now = time.Now()
	}
	rep := Report{
		TotalProjects: len(snap.Projects),
		TotalTasks:    len(snap.Tasks),
		TotalRuns:     len(snap.Runs),
	}

	agentMap := make(map[string]*AgentStat)
	projMap := make(map[string]*ProjectStat)
	for _, p := range snap.Projects {
		projMap[p.ID] = &ProjectStat{
			ProjectID:   p.ID,
			ProjectName: p.Name,
		}
	}
	for _, t := range snap.Tasks {
		if ps, ok := projMap[t.ProjectID]; ok {
			ps.TaskCount++
		}
	}

	// Build last 7 calendar days buckets (oldest -> today)
	today := time.Date(now.Year(), now.Month(), now.Day(), 0, 0, 0, 0, now.Location())
	dayIdx := make(map[string]int, 7)
	weekdays := []string{"周日", "周一", "周二", "周三", "周四", "周五", "周六"}
	rep.Last7Days = make([]DayBucket, 7)
	for i := 0; i < 7; i++ {
		d := today.AddDate(0, 0, -(6 - i))
		key := d.Format("2006-01-02")
		dayIdx[key] = i
		rep.Last7Days[i] = DayBucket{
			DateLabel: d.Format("01-02"),
			Weekday:   weekdays[d.Weekday()],
		}
	}

	for _, r := range snap.Runs {
		dur := runDurationSeconds(r, now)
		rep.TotalSeconds += dur

		as, ok := agentMap[r.Agent]
		if !ok {
			as = &AgentStat{Agent: r.Agent}
			agentMap[r.Agent] = as
		}
		as.TotalRuns++
		as.TotalSeconds += dur

		switch r.Status {
		case protocol.StatusRunning, protocol.StatusStarting:
			rep.ActiveRuns++
			as.ActiveRuns++
		case protocol.StatusWaitingInput:
			rep.WaitingRuns++
			as.ActiveRuns++
		case protocol.StatusDone:
			rep.DoneRuns++
			as.DoneRuns++
		case protocol.StatusError:
			as.ErrorRuns++
		}

		if ps, ok := projMap[r.ProjectID]; ok {
			ps.RunCount++
			ps.TotalSeconds += dur
			if r.Status == protocol.StatusRunning || r.Status == protocol.StatusStarting || r.Status == protocol.StatusWaitingInput {
				ps.ActiveCount++
			}
		}

		if !r.StartedAt.IsZero() {
			k := r.StartedAt.In(now.Location()).Format("2006-01-02")
			if idx, ok := dayIdx[k]; ok {
				rep.Last7Days[idx].RunCount++
			}
		}
	}

	for _, as := range agentMap {
		rep.ByAgent = append(rep.ByAgent, *as)
	}
	sort.Slice(rep.ByAgent, func(i, j int) bool {
		if rep.ByAgent[i].TotalRuns != rep.ByAgent[j].TotalRuns {
			return rep.ByAgent[i].TotalRuns > rep.ByAgent[j].TotalRuns
		}
		return rep.ByAgent[i].Agent < rep.ByAgent[j].Agent
	})

	for _, ps := range projMap {
		rep.ByProject = append(rep.ByProject, *ps)
	}
	sort.Slice(rep.ByProject, func(i, j int) bool {
		if rep.ByProject[i].RunCount != rep.ByProject[j].RunCount {
			return rep.ByProject[i].RunCount > rep.ByProject[j].RunCount
		}
		return rep.ByProject[i].ProjectName < rep.ByProject[j].ProjectName
	})

	return rep
}

func runDurationSeconds(r protocol.Run, now time.Time) int64 {
	if r.StartedAt.IsZero() {
		return 0
	}
	end := now
	if r.FinishedAt != nil && !r.FinishedAt.IsZero() {
		end = *r.FinishedAt
	} else if r.Status != protocol.StatusRunning && r.Status != protocol.StatusStarting && !r.UpdatedAt.IsZero() {
		end = r.UpdatedAt
	}
	if end.Before(r.StartedAt) {
		return 0
	}
	sec := int64(end.Sub(r.StartedAt).Seconds())
	// Cap runaway idle durations at 24h per single run for realistic aggregation.
	if sec > 24*3600 {
		sec = 24 * 3600
	}
	return sec
}

// MagpieUsageText optionally queries `magpie usage 7d` when Magpie is installed.
func MagpieUsageText(ctx context.Context, window string) (string, bool) {
	bin, ok := adapter.ResolveMagpie()
	if !ok {
		return "", false
	}
	if window == "" {
		window = "7d"
	}
	cctx, cancel := context.WithTimeout(ctx, 5*time.Second)
	defer cancel()
	cmd := exec.CommandContext(cctx, bin, "usage", window)
	var out bytes.Buffer
	cmd.Stdout = &out
	cmd.Stderr = &out
	if err := cmd.Run(); err != nil {
		return "", true
	}
	return strings.TrimSpace(ansi.Strip(out.String())), true
}
