package agentproto

import (
	"encoding/json"
	"testing"

	"github.com/loucongV/all-in-one/internal/protocol"
)

func TestCodexYOLOResolvesCurrentAndSubsequentToolApprovals(t *testing.T) {
	wire := &inputRecorder{}
	var cards int
	driver, err := (&CodexDriver{}).Open(LaunchConfig{PermMode: protocol.PermDefault}, func(e Event) {
		if e.Type == EventApprovalRequest {
			cards++
		}
	})
	if err != nil {
		t.Fatal(err)
	}
	s := driver.(*codexSession)
	s.stdin, s.procAlive = wire, true
	command := []byte(`{"id":"cmd","method":"item/commandExecution/requestApproval","params":{"turnId":"t","command":"write_stdin --session-id 3"}}`)
	s.handleJSONRPCMessage(command)
	if cards != 1 || wire.Len() != 0 {
		t.Fatal("default approval did not wait")
	}
	s.UpdateConfig(protocol.PermYolo, "")
	expect := func(id, result string) {
		t.Helper()
		var r struct {
			ID     string
			Result json.RawMessage
		}
		if err := json.Unmarshal(wire.Bytes(), &r); err != nil || r.ID != id || string(r.Result) != result {
			t.Fatalf("wire reply %s", wire)
		}
		wire.Reset()
	}
	expect("cmd", `{"decision":"accept"}`)
	s.handleJSONRPCMessage(command)
	expect("cmd", `{"decision":"accept"}`)
	s.handleJSONRPCMessage([]byte(`{"id":"edit","method":"item/fileChange/requestApproval","params":{"turnId":"t","itemId":"file"}}`))
	expect("edit", `{"decision":"accept"}`)
	s.handleJSONRPCMessage([]byte(`{"id":"grant","method":"item/permissions/requestApproval","params":{"permissions":{"network":{"enabled":true}}}}`))
	expect("grant", `{"permissions":{"network":{"enabled":true}},"scope":"turn"}`)
	if cards != 1 || len(s.pendingApprovals) != 0 {
		t.Fatal("YOLO left an interactive tool approval")
	}
	s.handleJSONRPCMessage([]byte(`{"id":"ask","method":"item/tool/requestUserInput","params":{"questions":[{"id":"name","question":"What name?"}]}}`))
	s.handleJSONRPCMessage([]byte(`{"id":"restricted","method":"item/commandExecution/requestApproval","params":{"turnId":"t","availableDecisions":["decline","cancel"]}}`))
	if cards != 3 || wire.Len() != 0 {
		t.Fatal("user input or restricted decisions auto-answered")
	}
	s.UpdateConfig(protocol.PermPlan, "")
	s.handleJSONRPCMessage(command)
	if cards != 4 || wire.Len() != 0 {
		t.Fatal("YOLO survived a downgrade")
	}
}
