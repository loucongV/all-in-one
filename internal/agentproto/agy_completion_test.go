package agentproto

import (
	"bytes"
	"context"
	"io"
	"os/exec"
	"strings"
	"testing"
)

func TestAgyStreamCompletion(t *testing.T) {
	shell, err := exec.LookPath("sh")
	if err != nil {
		t.Skip("requires sh to simulate CLI exit codes")
	}
	const (
		progress = `{"event":"step_update","step_update":{"step_type":"agent_response","step_index":1,"text_delta":"正在检查构建。"}}` + "\n"
		start    = `{"event":"step_update","step_update":{"step_type":"tool","step_index":2,"state":"ACTIVE","tool_name":"run_command"}}` + "\n"
		done     = `{"event":"step_update","step_update":{"step_type":"tool","step_index":2,"state":"DONE","tool_name":"run_command","tool_info":{"output":"ok"}}}` + "\n"
		denied   = `{"event":"step_update","step_update":{"step_type":"tool","step_index":2,"state":"DENIED","tool_name":"run_command"}}` + "\n"
		answer   = `{"event":"step_update","step_update":{"step_type":"agent_response","step_index":3,"text_delta":"构建通过。"}}` + "\n"
		success  = `{"event":"result","result":{"conversation_id":"sid","status":"SUCCESS","response":"正在检查构建。","usage":{"input_tokens":240000}}}` + "\n"
	)
	for _, test := range []struct {
		name, stream, want string
		fail, stop         bool
	}{
		{"progress followed by unconfirmed build", progress + start + success, "incomplete", false, false},
		{"tool returns but no final answer", progress + start + done + success, "incomplete", false, false},
		{"process fails after tools", progress + start + done + answer + success, "incomplete", true, false},
		{"error after tools", progress + start + done + `{"event":"result","result":{"status":"ERROR","error":"private diagnostic"}}`, "incomplete", false, false},
		{"empty reply after empty command result", start + `{"event":"step_update","step_update":{"step_type":"tool","step_index":2,"state":"DONE","tool_name":"run_command"}}` + "\n" + `{"event":"result","result":{"status":"SUCCESS"}}`, "incomplete", false, false},
		{"empty successful result", `{"event":"result","result":{"status":"SUCCESS","response":""}}`, "incomplete", false, false},
		{"tool denial", progress + start + denied + success, "incomplete", false, false},
		{"closed without result", progress + start, "incomplete", false, false},
		{"truncated result", progress + answer + `{"event":"result"`, "incomplete", false, false},
		{"CLI cancellation", progress + `{"event":"result","result":{"status":"CANCELLED"}}`, "incomplete", false, false},
		{"unknown result", progress + `{"event":"result","result":{"status":"OTHER"}}`, "incomplete", false, false},
		{"exit failure overrides success", progress + answer + success, "error", true, false},
		{"CLI error", `{"event":"result","result":{"status":"ERROR","error":"failed"}}`, "error", false, false},
		{"user stopped", progress + start + success, "interrupted", false, true},
		{"earlier missing receipt followed by final reply", progress + start + answer + success, "success", false, false},
		{"normal completion", progress + start + done + answer + success, "success", false, false},
		{"final reply only in result", start + done + `{"event":"result","result":{"status":"SUCCESS","response":"完成"}}`, "success", false, false},
	} {
		t.Run(test.name, func(t *testing.T) {
			var finished []Event
			s := &agySession{busy: true, cfg: LaunchConfig{RunID: "r"}, emit: func(e Event) {
				if e.Type == EventTurnComplete {
					finished = append(finished, e)
				}
			}}
			ctx, cancel := context.WithCancel(context.Background())
			defer cancel()
			exit := "exit 0"
			if test.fail {
				exit = "exit 1"
			}
			cmd := exec.Command(shell, "-c", exit)
			s.activeCmd = cmd
			if err := cmd.Start(); err != nil {
				t.Fatal(err)
			}
			if test.stop {
				cancel()
			}
			s.streamTurn(ctx, cancel, cmd, io.NopCloser(strings.NewReader(test.stream)), &bytes.Buffer{}, "t")
			if s.IsBusy() || len(finished) != 1 || finished[0].Status != test.want {
				t.Fatalf("want %s, got %+v", test.want, finished)
			}
			if test.want == "incomplete" && (finished[0].Error == "" || (strings.HasPrefix(test.stream, progress) && !strings.Contains(finished[0].Text, "正在检查构建"))) {
				t.Fatalf("missing reason or progress: %+v", finished)
			}
			if strings.Contains(finished[0].Error, "private diagnostic") {
				t.Fatal("raw CLI error leaked into a shared progress message")
			}
		})
	}
}

func TestAgyCommandExitStatusStaysOnTheStep(t *testing.T) {
	var results []Event
	s := &agySession{emit: func(e Event) { results = append(results, e) }}
	var turn agyTurn
	s.handleAgyLine([]byte(`{"event":"step_update","step_update":{"step_type":"tool","step_index":1,"state":"DONE","tool_name":"run_command","tool_info":{"output":"Duration: 3s\nCommand exited with code 2.\n\nCommand output:\nTS2308"}}}`), "t", &turn)
	s.handleAgyLine([]byte(`{"event":"step_update","step_update":{"step_type":"tool","step_index":2,"state":"DONE","tool_name":"run_command","tool_info":{"output":"Command exited with code 0.\n\nCommand output:\nCommand exited with code 2."}}}`), "t", &turn)
	if len(results) != 2 || !results[0].IsError || results[1].IsError {
		t.Fatalf("invalid command results: %+v", results)
	}
}
