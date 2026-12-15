package agentproto

import (
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/loucongV/all-in-one/internal/protocol"
)

func TestAgyResumeAcrossTurnsAndReload(t *testing.T) {
	if _, err := exec.LookPath("sh"); err != nil {
		t.Skip("requires sh to simulate agy")
	}
	dir := t.TempDir()
	bin := filepath.Join(dir, "fake-agy")
	// Record exactly what agy would receive, including failed resumes.
	const script = `#!/bin/sh
sid=fresh
while [ "$#" -gt 0 ]; do
  case "$1" in
    --conversation) shift; sid=$1 ;;
    -p) shift; prompt=$1 ;;
  esac
  shift
done
echo "$sid" >> calls
if [ "$prompt" = fail ]; then exit 1; fi
if [ "$prompt" = mismatch ]; then
  echo '{"event":"init","conversation_id":"unexpected"}'
  exit 0
fi
echo '{"event":"init","conversation_id":"original"}'
echo '{"event":"step_update","step_update":{"step_type":"agent_response","step_index":2,"usage":{"input_tokens":3403,"output_tokens":892,"cache_read_tokens":67577}}}'
echo '{"event":"result","result":{"status":"SUCCESS","conversation_id":"original","response":"ok","usage":{"total_tokens":212074}}}'
`
	if err := os.WriteFile(bin, []byte(script), 0700); err != nil {
		t.Fatal(err)
	}
	done := make(chan Event, 1)
	cb := Callbacks{OnTurnComplete: func(ev Event, _ string) { done <- ev }}
	manager := NewManager(dir, cb)
	cfg := LaunchConfig{Agent: "agy", RunID: "run-agy", Binary: bin, WorkDir: dir}
	send := func(prompt, want string) {
		t.Helper()
		if err := manager.SendTurn(t.Context(), cfg, TurnOptions{Prompt: prompt}); err != nil {
			t.Fatal(err)
		}
		select {
		case ev := <-done:
			if ev.Status != want {
				t.Fatalf("%s: %+v", prompt, ev)
			}
			if want == "success" && (ev.Usage == nil || ev.Usage.TotalTokens != 212074 || ev.Usage.ContextTokens != 71872) {
				t.Fatalf("unexpected usage: %+v", ev.Usage)
			}
		case <-time.After(3 * time.Second):
			t.Fatalf("no completion for %s", prompt)
		}
	}
	send("start", "success")
	cfg.Model, cfg.PermMode = "other", protocol.PermPlan
	send("followup", "success")
	if err := manager.Close(cfg.RunID); err != nil {
		t.Fatal(err)
	}

	// A legacy reset could clear state.json. The run log is the recovery source.
	manager = NewManager(dir, cb)
	send("reload", "success")
	send("fail", "error")
	send("mismatch", TurnIncomplete)
	send("continue", "success")
	snap := manager.Snapshot(protocol.Run{ID: cfg.RunID, Agent: cfg.Agent}, 0)
	for _, ev := range snap.Events {
		if ev.ExternalSessionID != "" && ev.ExternalSessionID != "original" {
			t.Fatalf("event rebound conversation: %+v", ev)
		}
	}
	calls, err := os.ReadFile(filepath.Join(dir, "calls"))
	if err != nil || string(calls) != "fresh\n"+strings.Repeat("original\n", 5) {
		t.Fatalf("unexpected agy invocations: %q (%v)", calls, err)
	}
}

func TestAgyReplaySeparatesLegacyTotalsFromContext(t *testing.T) {
	m := NewManager(t.TempDir(), Callbacks{})
	run := protocol.Run{ID: "legacy", Agent: "agy"}
	path := m.runEventsPath(run.ID)
	appendEventToFile(path, Event{Agent: "agy", Type: EventUsage, Seq: 1, TurnID: "a", ItemID: "step-2",
		Usage: &Usage{InputTokens: 100, CachedTokens: 80, OutputTokens: 10, ContextTokens: 110}})
	appendEventToFile(path, Event{Agent: "agy", Type: EventTurnComplete, Seq: 2, TurnID: "a",
		Usage: &Usage{TotalTokens: 500000, ContextTokens: 500000}})
	appendEventToFile(path, Event{Agent: "agy", Type: EventTurnComplete, Seq: 3, TurnID: "b",
		Usage: &Usage{TotalTokens: 600000, ContextTokens: 600000}})
	snap := m.Snapshot(run, 0)
	if len(snap.Events) != 3 || snap.Events[1].Usage.ContextTokens != 190 || snap.Events[1].Usage.TotalTokens != 500000 ||
		snap.Usage.ContextTokens != 0 || snap.Usage.TotalTokens != 600000 {
		t.Fatalf("wrong replayed context: %+v", snap)
	}
}
