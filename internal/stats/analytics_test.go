package stats

import (
	"testing"
	"time"

	"github.com/loucongV/all-in-one/internal/protocol"
)

func TestBuildReportAggregatesProjectsAgentsAnd7DayTrend(t *testing.T) {
	now := time.Date(2026, 11, 26, 12, 0, 0, 0, time.Local)
	fin := now.Add(-10 * time.Minute)
	snap := protocol.StateSnapshot{
		Projects: []protocol.Project{
			{ID: "p1", Name: "alpha"},
			{ID: "p2", Name: "beta"},
		},
		Tasks: []protocol.Task{
			{ID: "t1", ProjectID: "p1", Title: "feat"},
			{ID: "t2", ProjectID: "p2", Title: "fix"},
		},
		Runs: []protocol.Run{
			{ID: "r1", ProjectID: "p1", TaskID: "t1", Agent: "claude", Status: protocol.StatusDone, StartedAt: now.Add(-30 * time.Minute), FinishedAt: &fin},
			{ID: "r2", ProjectID: "p1", TaskID: "t1", Agent: "codex", Status: protocol.StatusRunning, StartedAt: now.Add(-5 * time.Minute)},
			{ID: "r3", ProjectID: "p2", TaskID: "t2", Agent: "claude", Status: protocol.StatusWaitingInput, StartedAt: now.AddDate(0, 0, -2)},
		},
	}

	rep := BuildReport(snap, now)
	if rep.TotalProjects != 2 || rep.TotalTasks != 2 || rep.TotalRuns != 3 {
		t.Fatalf("unexpected totals: %+v", rep)
	}
	if rep.ActiveRuns != 1 || rep.WaitingRuns != 1 || rep.DoneRuns != 1 {
		t.Fatalf("unexpected status counts: %+v", rep)
	}
	if len(rep.ByAgent) != 2 || rep.ByAgent[0].Agent != "claude" || rep.ByAgent[0].TotalRuns != 2 {
		t.Fatalf("unexpected ByAgent: %+v", rep.ByAgent)
	}
	if rep.Last7Days[6].RunCount != 2 || rep.Last7Days[4].RunCount != 1 {
		t.Fatalf("unexpected Last7Days trend: %+v", rep.Last7Days)
	}
}
