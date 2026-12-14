package daemon

import (
	"bytes"
	"crypto/rand"
	"encoding/base64"
	"encoding/hex"
	"encoding/json"
	"errors"
	"net/http"
	"regexp"
	"strconv"
	"strings"
	"time"

	"github.com/loucongV/all-in-one/internal/protocol"
	"github.com/loucongV/all-in-one/internal/ptymgr"
)

func (s *Server) handleEventsWS(w http.ResponseWriter, r *http.Request) {
	conn, err := upgrader.Upgrade(w, r, nil)
	if err != nil {
		return
	}
	defer conn.Close()

	ch := make(chan protocol.DaemonEvent, 32)
	s.evMu.Lock()
	s.evSubs[ch] = struct{}{}
	s.evMu.Unlock()
	defer func() {
		s.evMu.Lock()
		delete(s.evSubs, ch)
		s.evMu.Unlock()
	}()

	done := make(chan struct{})
	go func() {
		defer close(done)
		for {
			if _, _, err := conn.ReadMessage(); err != nil {
				return
			}
		}
	}()

	for {
		select {
		case <-done:
			return
		case ev := <-ch:
			if err := conn.WriteJSON(ev); err != nil {
				return
			}
		}
	}
}

func (s *Server) handleRunPTYWS(w http.ResponseWriter, r *http.Request) {
	id := r.PathValue("id")
	sess, ok := s.pty.Get(id)
	isInstall := strings.HasPrefix(id, "install-")
	if !ok || (sess.IsClosed() && !isInstall) {
		writeErr(w, http.StatusNotFound, errors.New("pty session not active"))
		return
	}
	rawMode := r.URL.Query().Get("mode") == "raw"
	fullMode := r.URL.Query().Get("full") == "1"

	conn, err := upgrader.Upgrade(w, r, nil)
	if err != nil {
		return
	}
	defer conn.Close()

	// Align PTY dimensions with the connecting xterm.js client before snapshotting
	// so the initial emulated frame matches the browser viewport 1:1.
	if rawMode {
		qCols, _ := strconv.Atoi(strings.TrimSpace(r.URL.Query().Get("cols")))
		qRows, _ := strconv.Atoi(strings.TrimSpace(r.URL.Query().Get("rows")))
		if qCols >= 10 && qRows >= 4 {
			_ = sess.Resize(qCols, qRows)
		}
	}

	sub := sess.Subscribe(rawMode)
	defer sub.Close()

	// Send initial screen snapshot (TUI viewport, full mobile scrollback, or clean VT snapshot for xterm.js).
	if rawMode {
		if initRaw := sess.SnapshotInitialRaw(600); len(initRaw) > 0 {
			_ = conn.WriteJSON(protocol.PTYMessage{
				Type: "raw",
				Data: base64.StdEncoding.EncodeToString(initRaw),
			})
		} else if hist := sess.RawHistory(); len(hist) > 0 {
			_ = conn.WriteJSON(protocol.PTYMessage{
				Type: "raw",
				Data: base64.StdEncoding.EncodeToString(hist),
			})
		}
	} else if fullMode {
		frame := sess.SnapshotFullScreen(800)
		_ = conn.WriteJSON(protocol.PTYMessage{
			Type:      "screen",
			Data:      frame.ANSI,
			ScrollMax: frame.ScrollMax,
			Cursor:    &frame.Cursor,
		})
	} else {
		frame := sess.SnapshotScreen()
		_ = conn.WriteJSON(protocol.PTYMessage{
			Type:         "screen",
			Data:         frame.ANSI,
			ScrollOffset: frame.ScrollOffset,
			ScrollMax:    frame.ScrollMax,
			Cursor:       &frame.Cursor,
			Links:        frame.Links,
		})
	}
	if sess.IsClosed() {
		_ = conn.WriteJSON(protocol.PTYMessage{Type: "closed"})
		return
	}

	readDone := make(chan struct{})
	go func() {
		defer close(readDone)
		var inputBuf ptyInputTracker
		for {
			var msg protocol.PTYMessage
			if err := conn.ReadJSON(&msg); err != nil {
				return
			}
			switch msg.Type {
			case "input":
				raw, err := base64.StdEncoding.DecodeString(msg.Data)
				if err == nil && len(raw) > 0 {
					_ = sess.WriteInput(raw)
					submitted, hasEnter, isCancel, isEscapeSeq, isConfirmKey := inputBuf.Feed(raw)
					if run, ok := s.store.GetRun(id); ok {
						if run.Status == protocol.StatusWaitingInput {
							if isEscapeSeq {
								// Ignore pure escape sequences (arrows, focus in/out, mouse events).
							} else if isCancel || run.Agent == "cursor" {
								// Let Cursor's native OSC title ("⏳ Working") drive running state;
								// cancelling a prompt also returns cleanly to idle/done.
								if isCancel || hasEnter {
									s.handleRunStatusChange(id, protocol.StatusDone, "ready", nil)
								}
							} else if hasNativeRunningSignal(run.Agent) {
								// Claude & Antigravity emit native running hooks (UserPromptSubmit/PreToolUse/agy:working).
								// Only flip to running on explicit confirmation of an actionable approval prompt;
								// otherwise clear back to idle/done so typing never gets stuck in running.
								if hasEnter || isConfirmKey {
									if isActionableWaitingDetail(run.StatusDetail) {
										s.handleRunStatusChange(id, protocol.StatusRunning, "user confirm", nil)
									} else {
										s.handleRunStatusChange(id, protocol.StatusDone, "ready", nil)
									}
								}
							} else if hasEnter || isConfirmKey {
								s.handleRunStatusChange(id, protocol.StatusRunning, "user input", nil)
							}
						} else if run.Status == protocol.StatusDone && hasEnter && !hasNativeRunningSignal(run.Agent) {
							// For CLIs without native "turn started" hooks (e.g. Codex/Kimi/OpenCode),
							// flip idle -> running only when a real non-slash prompt was submitted.
							if isRealPromptSubmission(submitted) {
								s.handleRunStatusChange(id, protocol.StatusRunning, "user prompt", nil)
							}
						}
					}
				}
			case "paste":
				raw, err := base64.StdEncoding.DecodeString(msg.Data)
				if err == nil && len(raw) > 0 {
					_ = sess.Paste(string(raw))
					inputBuf.AppendPaste(string(raw))
					if run, ok := s.store.GetRun(id); ok && run.Status == protocol.StatusWaitingInput && !hasNativeRunningSignal(run.Agent) {
						s.handleRunStatusChange(id, protocol.StatusRunning, "user paste", nil)
					}
				}
			case "scroll":
				if msg.Delta == 0 {
					sess.ResetScroll()
				} else {
					sess.Scroll(msg.Delta, msg.X, msg.Y)
				}
			case "resize":
				if msg.Cols > 0 && msg.Rows > 0 {
					s.pty.SetDefaultSize(msg.Cols, msg.Rows)
					_ = sess.Resize(msg.Cols, msg.Rows)
				}
			}
		}
	}()

	for {
		if rawMode {
			select {
			case <-readDone:
				return
			case <-sess.Done():
				_ = conn.WriteJSON(protocol.PTYMessage{Type: "closed"})
				return
			case chunk := <-sub.Ch:
				if err := conn.WriteJSON(protocol.PTYMessage{
					Type: "raw",
					Data: base64.StdEncoding.EncodeToString(chunk),
				}); err != nil {
					return
				}
			}
		} else {
			select {
			case <-readDone:
				return
			case <-sess.Done():
				// Push the final screen snapshot before notifying closed so exit messages stay readable.
				var frame ptymgr.ScreenFrame
				if fullMode {
					frame = sess.SnapshotFullScreen(800)
				} else {
					frame = sess.SnapshotScreen()
				}
				_ = conn.WriteJSON(protocol.PTYMessage{
					Type:   "screen",
					Data:   frame.ANSI,
					Cursor: &frame.Cursor,
				})
				_ = conn.WriteJSON(protocol.PTYMessage{Type: "closed"})
				return
			case frame := <-sub.Screen:
				if fullMode {
					frame = sess.SnapshotFullScreen(800)
				}
				if err := conn.WriteJSON(protocol.PTYMessage{
					Type:         "screen",
					Data:         frame.ANSI,
					ScrollOffset: frame.ScrollOffset,
					ScrollMax:    frame.ScrollMax,
					Cursor:       &frame.Cursor,
					Links:        frame.Links,
				}); err != nil {
					return
				}
			}
		}
	}
}

// ptyInputTracker tracks the user's current unsent line in a PTY WebSocket session so
// empty Enter keystrokes or slash commands (/usage, /status, /model) do not falsely
// transition an idle agent into StatusRunning.
type ptyInputTracker struct {
	buf []rune
}

func (t *ptyInputTracker) AppendPaste(s string) {
	for _, r := range s {
		if r == '\r' || r == '\n' {
			continue
		}
		if r >= 0x20 {
			t.buf = append(t.buf, r)
		}
	}
	if len(t.buf) > 512 {
		t.buf = t.buf[len(t.buf)-512:]
	}
}

func (t *ptyInputTracker) Feed(raw []byte) (submitted string, hasEnter, isCancel, isEscapeSeq, isConfirmKey bool) {
	if bytes.Equal(raw, []byte{0x1b}) || bytes.Contains(raw, []byte{0x03}) {
		t.buf = nil
		return "", false, true, false, false
	}
	// Ignore pure ANSI escape sequences (arrow keys, focus in/out, mouse events, PgUp/PgDown, etc.).
	if len(raw) >= 2 && raw[0] == 0x1b {
		return "", false, false, true, false
	}
	wasEmpty := len(t.buf) == 0
	if wasEmpty && len(raw) == 1 {
		b := raw[0]
		if b == 'y' || b == 'Y' || b == 'n' || b == 'N' || (b >= '1' && b <= '9') {
			isConfirmKey = true
		}
	}
	for _, r := range string(raw) {
		switch r {
		case '\r', '\n':
			hasEnter = true
			submitted = string(t.buf)
			t.buf = nil
		case 0x7f, 0x08: // Backspace / Ctrl+H
			if len(t.buf) > 0 {
				t.buf = t.buf[:len(t.buf)-1]
			}
		case 0x15: // Ctrl+U (clear line)
			t.buf = nil
		default:
			if r >= 0x20 {
				t.buf = append(t.buf, r)
				if len(t.buf) > 512 {
					t.buf = t.buf[len(t.buf)-512:]
				}
			}
		}
	}
	return submitted, hasEnter, false, false, isConfirmKey
}

// hasNativeRunningSignal reports whether the agent CLI emits its own authoritative
// turn-start/turn-end lifecycle signals (hooks or OSC window titles) so PTY keystrokes
// should not speculatively force StatusRunning.
func hasNativeRunningSignal(agent string) bool {
	switch agent {
	case "claude", "agy", "cursor":
		return true
	default:
		return false
	}
}

func isActionableWaitingDetail(detail string) bool {
	d := strings.ToLower(strings.TrimSpace(detail))
	if d == "" || d == "terminal bell" {
		return false
	}
	return strings.Contains(d, "permission") ||
		strings.Contains(d, "confirm") ||
		strings.Contains(d, "elicitation") ||
		strings.Contains(d, "approval") ||
		strings.Contains(d, "reviewing") ||
		d == "hook:waiting"
}

func isRealPromptSubmission(line string) bool {
	s := strings.TrimSpace(line)
	if s == "" {
		return false
	}
	if strings.HasPrefix(s, "/") {
		return false
	}
	return true
}

func writeJSON(w http.ResponseWriter, code int, v any) {
	w.Header().Set("Content-Type", "application/json")
	w.WriteHeader(code)
	_ = json.NewEncoder(w).Encode(v)
}

func writeErr(w http.ResponseWriter, code int, err error) {
	writeJSON(w, code, map[string]string{"error": err.Error()})
}

func shortID() string {
	b := make([]byte, 4)
	_, _ = rand.Read(b)
	return hex.EncodeToString(b)
}

var nonSlugRe = regexp.MustCompile(`[^a-z0-9]+`)
var resumeBannerSIDRe = regexp.MustCompile(`(?i)(?:codex\s+resume|claude\s+--resume|agy\s+--conversation|cursor-agent\s+--resume)\s+([0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12})`)
var codexWorkedForRe = regexp.MustCompile(`^Worked for \d+[hms]`)

// reconcileCodexStatusFromScreen provides bidirectional screen-based state reconciliation
// for Codex CLI (which lacks native turn-start hooks and whose legacy `notify` hook can fail
// with E2BIG on pasted images/large text).
//   - Done/Waiting -> Running when bottom viewport shows active "esc to interrupt" working spinner
//     (catches ↑ history-recall Enter, slash skills like /plan or /review, reconnects, etc.).
//   - Running -> WaitingInput when bottom viewport shows an explicit approval prompt.
//   - Running -> Done when bottom viewport shows "Worked for ..." immediately above idle "› ".
func (s *Server) reconcileCodexStatusFromScreen(run protocol.Run, plainScreen string) {
	if run.Agent != "codex" {
		return
	}
	if detectCodexWaitingApproval(plainScreen) {
		if run.Status == protocol.StatusRunning {
			s.handleRunStatusChange(run.ID, protocol.StatusWaitingInput, "screen:approval", nil)
		}
		return
	}
	if detectCodexWorking(plainScreen) {
		if run.Status == protocol.StatusDone || run.Status == protocol.StatusStarting ||
			(run.Status == protocol.StatusWaitingInput && time.Since(run.UpdatedAt) >= 2*time.Second) {
			s.handleRunStatusChange(run.ID, protocol.StatusRunning, "screen:working", nil)
		}
		return
	}
	if run.Status != protocol.StatusRunning {
		return
	}
	if time.Since(run.UpdatedAt) < 3*time.Second {
		return
	}
	if detectCodexTurnDone(plainScreen) {
		s.handleRunStatusChange(run.ID, protocol.StatusDone, "screen:worked", nil)
	}
}

func codexBottomNonEmptyLines(plainScreen string, maxLines int) []string {
	rawLines := strings.Split(plainScreen, "\n")
	nonEmpty := make([]string, 0, len(rawLines))
	for _, l := range rawLines {
		t := strings.TrimSpace(l)
		if t != "" {
			nonEmpty = append(nonEmpty, t)
		}
	}
	if len(nonEmpty) > maxLines {
		return nonEmpty[len(nonEmpty)-maxLines:]
	}
	return nonEmpty
}

func detectCodexWaitingApproval(plainScreen string) bool {
	for _, l := range codexBottomNonEmptyLines(plainScreen, 10) {
		low := strings.ToLower(l)
		if strings.Contains(low, "press enter to confirm") ||
			strings.Contains(low, "would you like to run") ||
			strings.Contains(low, "approve this command") {
			return true
		}
	}
	return false
}

func detectCodexWorking(plainScreen string) bool {
	if detectCodexWaitingApproval(plainScreen) {
		return false
	}
	for _, l := range codexBottomNonEmptyLines(plainScreen, 8) {
		low := strings.ToLower(l)
		if strings.Contains(low, "esc to interrupt") || strings.Contains(low, "ctrl+c to interrupt") {
			return true
		}
	}
	return false
}

func detectCodexTurnDone(plainScreen string) bool {
	rawLines := strings.Split(plainScreen, "\n")
	nonEmpty := make([]string, 0, len(rawLines))
	for _, l := range rawLines {
		t := strings.TrimSpace(l)
		if t != "" {
			nonEmpty = append(nonEmpty, t)
		}
	}
	if len(nonEmpty) < 2 {
		return false
	}

	// Inspect the bottom window of the terminal viewport.
	tailStart := max(0, len(nonEmpty)-12)
	tail := nonEmpty[tailStart:]
	for _, l := range tail {
		low := strings.ToLower(l)
		if strings.Contains(low, "esc to interrupt") ||
			strings.Contains(low, "ctrl+c to interrupt") ||
			strings.Contains(low, "press enter to confirm") ||
			strings.Contains(low, "would you like to run") {
			return false
		}
	}

	// Find the last idle Codex input prompt line ("› ..." or bare "›") near the bottom
	// (allowing 1-2 footer/status lines underneath it).
	promptIdx := -1
	for i := len(tail) - 1; i >= max(0, len(tail)-4); i-- {
		if tail[i] == "›" || strings.HasPrefix(tail[i], "› ") {
			promptIdx = i
			break
		}
	}
	if promptIdx <= 0 {
		return false
	}

	// Verify a "Worked for <duration>" completion banner appears immediately above the idle
	// prompt (allowing at most 2 minor hint/tip lines, and NO new prompt/tool lines in between).
	for i := promptIdx - 1; i >= max(0, promptIdx-3); i-- {
		line := tail[i]
		if codexWorkedForRe.MatchString(line) {
			return true
		}
		if strings.HasPrefix(line, "›") || strings.HasPrefix(line, "• ") || strings.HasPrefix(line, "└") {
			return false
		}
	}
	return false
}

func extractResumeSessionID(plain string) string {
	if m := resumeBannerSIDRe.FindStringSubmatch(plain); len(m) > 1 {
		return strings.TrimSpace(m[1])
	}
	return ""
}

func slugify(s string) string {
	s = strings.ToLower(strings.TrimSpace(s))
	s = nonSlugRe.ReplaceAllString(s, "-")
	s = strings.Trim(s, "-")
	if s == "" {
		return "task"
	}
	if len(s) > 28 {
		s = s[:28]
		s = strings.TrimRight(s, "-")
	}
	return s
}
