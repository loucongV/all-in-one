package daemon

import (
	"bufio"
	"crypto/md5"
	"crypto/rand"
	"encoding/hex"
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"strings"
	"time"

	"github.com/loucongV/all-in-one/internal/protocol"
)

// newUUIDv4 generates an RFC 4122 version 4 UUID string (used to deterministically
// pre-bind Claude Code sessions via `--session-id <uuid>`).
func newUUIDv4() string {
	var b [16]byte
	_, _ = rand.Read(b[:])
	b[6] = (b[6] & 0x0f) | 0x40
	b[8] = (b[8] & 0x3f) | 0x80
	return fmt.Sprintf("%08x-%04x-%04x-%04x-%012x",
		b[0:4], b[4:6], b[6:8], b[8:10], b[10:16])
}

// preAssignSessionID returns an upfront session ID for agents that accept deterministic
// session IDs on creation (currently Claude Code via --session-id).
func preAssignSessionID(agent string) string {
	if agent == "claude" {
		return newUUIDv4()
	}
	return ""
}

// snapshotSessionIDs captures currently known on-disk session IDs for a given agent+workDir
// right before launching a new PTY so watchAndBindSession can identify the newly created one.
func snapshotSessionIDs(agent, workDir, userHome string) map[string]struct{} {
	if userHome == "" {
		userHome, _ = os.UserHomeDir()
	}
	out := make(map[string]struct{})
	switch agent {
	case "codex":
		for _, id := range listCodexSessionIDs(userHome, workDir) {
			out[id] = struct{}{}
		}
	case "cursor":
		for _, id := range listCursorChatIDs(userHome, workDir) {
			out[id] = struct{}{}
		}
	}
	return out
}

// watchAndBindSession asynchronously watches for the newly created on-disk session ID
// (for Codex rollouts and Cursor chat directories) and binds it to the Run record so
// future auto-resumes always reconnect to this task's exact conversation.
func (s *Server) watchAndBindSession(runID, agent, workDir string, existing map[string]struct{}) {
	if agent != "codex" && agent != "cursor" {
		return
	}
	userHome, err := os.UserHomeDir()
	if err != nil || userHome == "" {
		return
	}

	go func() {
		ticker := time.NewTicker(1500 * time.Millisecond)
		defer ticker.Stop()
		deadline := time.Now().Add(45 * time.Second)

		for time.Now().Before(deadline) {
			<-ticker.C
			run, ok := s.store.GetRun(runID)
			if !ok || run.SessionID != "" {
				return
			}
			if sess, ok := s.pty.Get(runID); !ok || sess.IsClosed() {
				return
			}

			var candidates []string
			switch agent {
			case "codex":
				candidates = listCodexSessionIDs(userHome, workDir)
			case "cursor":
				candidates = listCursorChatIDs(userHome, workDir)
			}

			for _, id := range candidates {
				if _, existed := existing[id]; existed {
					continue
				}
				if s.bindSessionID(runID, id) {
					return
				}
			}
		}
	}()
}

func (s *Server) bindSessionID(runID, sessionID string) bool {
	sid := strings.TrimSpace(sessionID)
	if sid == "" {
		return false
	}
	run, ok := s.store.GetRun(runID)
	if !ok {
		return false
	}
	if run.SessionID == sid {
		return true
	}
	run.SessionID = sid
	run.UpdatedAt = time.Now()
	if err := s.store.UpdateRun(run); err != nil {
		return false
	}
	s.broadcast(protocol.DaemonEvent{
		Type:  "run_status",
		RunID: runID,
		Run:   &run,
		At:    run.UpdatedAt,
	})
	return true
}

// listCodexSessionIDs inspects today's and yesterday's ~/.codex/sessions/YYYY/MM/DD/rollout-*.jsonl
// files and returns session IDs whose session_meta.payload.cwd matches workDir.
func listCodexSessionIDs(userHome, workDir string) []string {
	absWork := cleanAbs(workDir)
	now := time.Now()
	days := []time.Time{now, now.AddDate(0, 0, -1)}

	var ids []string
	seen := make(map[string]struct{})
	for _, day := range days {
		dir := filepath.Join(userHome, ".codex", "sessions",
			day.Format("2006"), day.Format("01"), day.Format("02"))
		entries, err := os.ReadDir(dir)
		if err != nil {
			continue
		}
		for _, e := range entries {
			if e.IsDir() || !strings.HasPrefix(e.Name(), "rollout-") || !strings.HasSuffix(e.Name(), ".jsonl") {
				continue
			}
			sid, cwd := readCodexRolloutMeta(filepath.Join(dir, e.Name()))
			if sid == "" {
				continue
			}
			if absWork != "" && cleanAbs(cwd) != absWork {
				continue
			}
			if _, dup := seen[sid]; !dup {
				seen[sid] = struct{}{}
				ids = append(ids, sid)
			}
		}
	}
	return ids
}

func readCodexRolloutMeta(path string) (sessionID, cwd string) {
	f, err := os.Open(path)
	if err != nil {
		return "", ""
	}
	defer f.Close()

	sc := bufio.NewScanner(f)
	sc.Buffer(make([]byte, 64*1024), 512*1024)
	if !sc.Scan() {
		return "", ""
	}
	var line struct {
		Type    string `json:"type"`
		Payload struct {
			SessionID string `json:"session_id"`
			ID        string `json:"id"`
			CWD       string `json:"cwd"`
		} `json:"payload"`
	}
	if err := json.Unmarshal(sc.Bytes(), &line); err != nil {
		return "", ""
	}
	if line.Type != "session_meta" {
		return "", ""
	}
	sid := strings.TrimSpace(line.Payload.SessionID)
	if sid == "" {
		sid = strings.TrimSpace(line.Payload.ID)
	}
	return sid, strings.TrimSpace(line.Payload.CWD)
}

// listCursorChatIDs lists chat UUID directories under ~/.cursor/chats/<md5(absWorkDir)>/.
func listCursorChatIDs(userHome, workDir string) []string {
	absWork := cleanAbs(workDir)
	if absWork == "" {
		return nil
	}
	sum := md5.Sum([]byte(absWork))
	wsHash := hex.EncodeToString(sum[:])
	dir := filepath.Join(userHome, ".cursor", "chats", wsHash)
	entries, err := os.ReadDir(dir)
	if err != nil {
		return nil
	}
	var ids []string
	for _, e := range entries {
		if e.IsDir() && len(e.Name()) >= 8 {
			ids = append(ids, e.Name())
		}
	}
	return ids
}

func cleanAbs(p string) string {
	p = strings.TrimSpace(p)
	if p == "" {
		return ""
	}
	if abs, err := filepath.Abs(p); err == nil {
		return filepath.Clean(abs)
	}
	return filepath.Clean(p)
}
