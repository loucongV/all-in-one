package ptymgr

import (
	"bytes"
	"strings"
	"testing"

	"github.com/charmbracelet/x/vt"
)

func TestSnapshotInitialRawNormalizesCRLF(t *testing.T) {
	emu := vt.NewSafeEmulator(80, 10)
	_, _ = emu.Write([]byte("line-one\r\nline-two\r\n> Auto mode: edits\r\n"))

	sess := &Session{emu: emu}
	raw := sess.SnapshotInitialRaw(100)
	if len(raw) == 0 {
		t.Fatal("expected non-empty snapshot")
	}
	// Every '\n' must be preceded by '\r' so xterm.js never renders a staircase.
	for i := 0; i < len(raw); i++ {
		if raw[i] == '\n' && (i == 0 || raw[i-1] != '\r') {
			t.Fatalf("found bare LF at byte %d in snapshot: %q", i, string(raw))
		}
	}
	if !bytes.Contains(raw, []byte("line-one\r\nline-two\r\n> Auto mode: edits")) {
		t.Fatalf("expected clean CRLF-joined lines in snapshot, got: %q", string(raw))
	}
	if !strings.Contains(string(raw), "\x1b[4;1H") {
		t.Fatalf("expected cursor restore sequence \\x1b[4;1H, got: %q", string(raw))
	}
}
