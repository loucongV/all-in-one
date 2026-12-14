package stats

import (
	"os"
	"path/filepath"
	"testing"
	"time"

	"github.com/loucongV/all-in-one/internal/protocol"
)

func TestBuildUsageTrendReport(t *testing.T) {
	tmp := t.TempDir()
	codexDir := filepath.Join(tmp, "codex", "2026", "12", "11")
	claudeDir := filepath.Join(tmp, "claude", "-proj-a")
	aioRunsDir := filepath.Join(tmp, "aio-runs")
	agyBrainDir := filepath.Join(tmp, "agy-brain")
	for _, d := range []string{codexDir, claudeDir, filepath.Join(aioRunsDir, "run-agy-1"), filepath.Join(aioRunsDir, "run-codex-1"), agyBrainDir} {
		if err := os.MkdirAll(d, 0o755); err != nil {
			t.Fatal(err)
		}
	}

	loc := time.FixedZone("CST", 8*3600)
	now := time.Date(2026, 12, 12, 10, 0, 0, 0, loc)

	// 1. Codex rollout with 2 cumulative token_count snapshots (plus 1 prev-period snapshot 8 days ago)
	codexLines := `{"timestamp":"2026-12-03T10:00:00+08:00","type":"session_meta","payload":{"id":"codex-sess-1","cwd":"/work/finance"}}
{"timestamp":"2026-12-03T10:01:00+08:00","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":10000,"cached_input_tokens":5000,"output_tokens":500,"total_tokens":10500}}}}
{"timestamp":"2026-12-11T15:00:00+08:00","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":30000,"cached_input_tokens":20000,"output_tokens":1500,"total_tokens":31500}}}}
{"timestamp":"2026-12-11T15:05:00+08:00","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":30000,"cached_input_tokens":20000,"output_tokens":1500,"total_tokens":31500}}}}
{"timestamp":"2026-12-12T09:00:00+08:00","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":40000,"cached_input_tokens":28000,"output_tokens":2000,"total_tokens":42000}}}}
`
	if err := os.WriteFile(filepath.Join(codexDir, "rollout-2026-12-11T15-00-00-codex-sess-1.jsonl"), []byte(codexLines), 0o644); err != nil {
		t.Fatal(err)
	}

	// 2. Duplicate Codex AIO events.jsonl (should be skipped since codex-sess-1 already scanned)
	aioCodexEv := `{"seq":1,"type":"usage","timestamp":"2026-12-12T09:00:00+08:00","agent":"codex","external_session_id":"codex-sess-1","usage":{"input_tokens":40000,"cached_tokens":28000,"output_tokens":2000,"total_tokens":42000}}
`
	if err := os.WriteFile(filepath.Join(aioRunsDir, "run-codex-1", "events.jsonl"), []byte(aioCodexEv), 0o644); err != nil {
		t.Fatal(err)
	}

	// 3. AGY AIO events.jsonl with 2 distinct steps (1 updated duplicate for step-2 + 1 lifetime summary with empty item_id that must be ignored)
	aioAgyEv := `{"seq":1,"item_id":"step-1","type":"usage","timestamp":"2026-12-12T08:00:00+08:00","agent":"agy","usage":{"input_tokens":2000,"cached_tokens":8000,"output_tokens":500,"total_tokens":2500}}
{"seq":2,"item_id":"step-2","type":"usage","timestamp":"2026-12-12T08:05:00+08:00","agent":"agy","usage":{"input_tokens":1000,"cached_tokens":4000,"output_tokens":100,"total_tokens":1100}}
{"seq":3,"item_id":"step-2","type":"usage","timestamp":"2026-12-12T08:06:00+08:00","agent":"agy","usage":{"input_tokens":1000,"cached_tokens":9000,"output_tokens":300,"total_tokens":1300}}
{"seq":4,"type":"usage","timestamp":"2026-12-12T08:07:00+08:00","agent":"agy","usage":{"input_tokens":9999999,"cached_tokens":99999999,"output_tokens":50000,"total_tokens":10049999}}
{"seq":5,"type":"turn_complete","timestamp":"2026-12-12T08:07:00+08:00","agent":"agy"}
`
	if err := os.WriteFile(filepath.Join(aioRunsDir, "run-agy-1", "events.jsonl"), []byte(aioAgyEv), 0o644); err != nil {
		t.Fatal(err)
	}

	// 4. Claude session with streaming duplicate message.id
	claudeLines := `{"timestamp":"2026-12-10T11:00:00+08:00","cwd":"/work/finance","sessionId":"claude-sess-1","message":{"id":"msg_1","usage":{"input_tokens":1000,"cache_creation_input_tokens":500,"cache_read_input_tokens":5000,"output_tokens":50}}}
{"timestamp":"2026-12-10T11:00:05+08:00","cwd":"/work/finance","sessionId":"claude-sess-1","message":{"id":"msg_1","usage":{"input_tokens":1000,"cache_creation_input_tokens":500,"cache_read_input_tokens":5000,"output_tokens":200}}}
`
	if err := os.WriteFile(filepath.Join(claudeDir, "claude-sess-1.jsonl"), []byte(claudeLines), 0o644); err != nil {
		t.Fatal(err)
	}

	snap := protocol.StateSnapshot{
		Projects: []protocol.Project{{ID: "proj-fin", Name: "finance", RepoPath: "/work/finance"}},
		Tasks:    []protocol.Task{{ID: "task-1", ProjectID: "proj-fin", Title: "产品讨论"}},
		Runs: []protocol.Run{
			{ID: "run-codex-1", TaskID: "task-1", ProjectID: "proj-fin", Agent: "codex", SessionID: "codex-sess-1"},
			{ID: "run-agy-1", TaskID: "task-1", ProjectID: "proj-fin", Agent: "agy", SessionID: "agy-sess-1"},
		},
	}

	rep := BuildUsageTrendReport(snap, 7, now, UsageScanDirs{
		CodexSessionsDir: filepath.Join(tmp, "codex"),
		ClaudeProjDir:    filepath.Join(tmp, "claude"),
		AIORunsDir:       aioRunsDir,
		AGYBrainDir:      agyBrainDir,
	})

	// Expected totals in 7d window (2026-12-06 .. 2026-12-12):
	// - Codex: Dec 11 delta = 31500 - 10500 = 21000; Dec 12 delta = 42000 - 31500 = 10500 => 31500 (no double count from AIO!)
	// - AGY: step-1 (2000+8000+500=10500) + step-2 max (1000+9000+300=10300) => 20800
	// - Claude: msg_1 max (1000+500+5000+200=6700)
	// Total = 31500 + 20800 + 6700 = 59000
	if rep.TotalTokens != 59000 {
		t.Fatalf("expected TotalTokens=59000, got %d (byAgent=%+v)", rep.TotalTokens, rep.ByAgent)
	}
	// Prev period (2026-11-29 .. 2026-12-05) had Codex Dec 3 = 10500
	if rep.PrevPeriodTotal != 10500 {
		t.Fatalf("expected PrevPeriodTotal=10500, got %d", rep.PrevPeriodTotal)
	}
	if rep.DeltaPct == nil || *rep.DeltaPct <= 0 {
		t.Fatalf("expected positive DeltaPct, got %v", rep.DeltaPct)
	}
	if rep.ActiveDays != 3 {
		t.Fatalf("expected ActiveDays=3, got %d", rep.ActiveDays)
	}
	if rep.TopAgent != "codex" {
		t.Fatalf("expected TopAgent=codex, got %q", rep.TopAgent)
	}
	if len(rep.TopSessions) == 0 || rep.TopSessions[0].TaskID != "task-1" || rep.TopSessions[0].Title != "产品讨论" {
		t.Fatalf("expected top session linked to task-1/产品讨论, got %+v", rep.TopSessions)
	}
}
