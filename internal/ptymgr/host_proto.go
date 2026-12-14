package ptymgr

import (
	"crypto/sha1"
	"encoding/binary"
	"encoding/hex"
	"errors"
	"fmt"
	"io"
	"path/filepath"
	"strings"
	"time"
)

// Binary framed protocol over Unix domain socket between `aio daemon` (control plane)
// and detached `aio pty-host` (session host).
// Wire format: [1 byte type][4 bytes big-endian uint32 payload length][payload bytes].
const (
	// Host -> Daemon messages
	hostMsgHello  byte = 0x01 // JSON HostHello
	hostMsgReplay byte = 0x02 // Raw buffered PTY bytes (up to maxRawRingSize)
	hostMsgOutput byte = 0x03 // Live raw PTY output bytes
	hostMsgExit   byte = 0x04 // 4-byte int32 exit code

	// Daemon -> Host messages
	hostMsgInput  byte = 0x11 // Raw stdin bytes
	hostMsgResize byte = 0x12 // 2-byte cols + 2-byte rows (big-endian uint16)
	hostMsgStop   byte = 0x13 // Gracefully terminate child process tree & shut down host
	hostMsgDetach byte = 0x14 // Cleanly detach daemon WITHOUT harming child process

	maxHostFrameBytes = 4 * 1024 * 1024
)

// HostStartSpec is piped over stdin to `aio pty-host` so command args and env vars
// (including API keys / tokens) never appear in process argv (`ps`).
type HostStartSpec struct {
	ID     string   `json:"id"`
	Binary string   `json:"binary"`
	Args   []string `json:"args,omitempty"`
	Dir    string   `json:"dir,omitempty"`
	Env    []string `json:"env,omitempty"`
	Cols   int      `json:"cols"`
	Rows   int      `json:"rows"`
}

// HostMeta is written to ~/.aio/ptys/<safe-id>.json while a pty-host is alive.
type HostMeta struct {
	ID        string    `json:"id"`
	HostPID   int       `json:"host_pid"`
	ChildPID  int       `json:"child_pid"`
	Cols      int       `json:"cols"`
	Rows      int       `json:"rows"`
	SockPath  string    `json:"sock_path"`
	StartedAt time.Time `json:"started_at"`
}

// HostHello is sent immediately when a daemon connects to a live pty-host socket.
type HostHello struct {
	ID       string `json:"id"`
	HostPID  int    `json:"host_pid"`
	ChildPID int    `json:"child_pid"`
	Cols     int    `json:"cols"`
	Rows     int    `json:"rows"`
	Exited   bool   `json:"exited"`
	ExitCode int    `json:"exit_code"`
}

func writeHostFrame(w io.Writer, msgType byte, payload []byte) error {
	if len(payload) > maxHostFrameBytes {
		return fmt.Errorf("pty-host frame too large: %d", len(payload))
	}
	var hdr [5]byte
	hdr[0] = msgType
	binary.BigEndian.PutUint32(hdr[1:5], uint32(len(payload)))
	if _, err := w.Write(hdr[:]); err != nil {
		return err
	}
	if len(payload) > 0 {
		if _, err := w.Write(payload); err != nil {
			return err
		}
	}
	return nil
}

func readHostFrame(r io.Reader) (byte, []byte, error) {
	var hdr [5]byte
	if _, err := io.ReadFull(r, hdr[:]); err != nil {
		return 0, nil, err
	}
	msgType := hdr[0]
	n := binary.BigEndian.Uint32(hdr[1:5])
	if n > maxHostFrameBytes {
		return 0, nil, errors.New("pty-host frame exceeds max size")
	}
	if n == 0 {
		return msgType, nil, nil
	}
	buf := make([]byte, n)
	if _, err := io.ReadFull(r, buf); err != nil {
		return 0, nil, err
	}
	return msgType, buf, nil
}

// hostFileStem derives a compact, filesystem-safe filename stem for a session ID,
// keeping Unix socket paths comfortably under SUN_LEN (104 bytes on macOS / 108 on Linux).
func hostFileStem(sessionID string) string {
	var b strings.Builder
	for _, r := range strings.TrimSpace(sessionID) {
		if (r >= 'a' && r <= 'z') || (r >= 'A' && r <= 'Z') || (r >= '0' && r <= '9') || r == '-' || r == '_' {
			b.WriteRune(r)
		}
	}
	clean := b.String()
	if clean == "" {
		clean = "sess"
	}
	if len(clean) > 32 {
		sum := sha1.Sum([]byte(sessionID))
		clean = clean[:20] + "-" + hex.EncodeToString(sum[:5])
	}
	return clean
}

func hostSockPath(hostDir, sessionID string) string {
	return filepath.Join(hostDir, hostFileStem(sessionID)+".sock")
}

func hostMetaPath(hostDir, sessionID string) string {
	return filepath.Join(hostDir, hostFileStem(sessionID)+".json")
}
