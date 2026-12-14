//go:build !windows

package ptymgr

import (
	"bytes"
	"encoding/binary"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"sync"
	"sync/atomic"
	"syscall"
	"time"
)

// remotePTYHandle implements ptyHandle over a Unix domain socket to a detached `aio pty-host`.
type remotePTYHandle struct {
	conn     net.Conn
	sockPath string
	metaPath string
	childPID int
	hostPID  int

	writeMu  sync.Mutex
	outR     *io.PipeReader
	outW     *io.PipeWriter
	exitCh   chan int
	exitOnce sync.Once
	exitCode int
	detached atomic.Bool
	closed   atomic.Bool
}

func startDetachedHostPTY(hostDir, selfBin, sessionID, binaryName string, args []string, dir string, env []string, cols, rows int) (*remotePTYHandle, HostHello, []byte, error) {
	if err := os.MkdirAll(hostDir, 0o700); err != nil {
		return nil, HostHello{}, nil, err
	}
	sockPath := hostSockPath(hostDir, sessionID)
	metaPath := hostMetaPath(hostDir, sessionID)
	_ = os.Remove(sockPath)
	_ = os.Remove(metaPath)

	spec := HostStartSpec{
		ID:     sessionID,
		Binary: binaryName,
		Args:   args,
		Dir:    dir,
		Env:    env,
		Cols:   cols,
		Rows:   rows,
	}
	specJSON, err := json.Marshal(spec)
	if err != nil {
		return nil, HostHello{}, nil, err
	}

	cmd := exec.Command(selfBin, "pty-host", "--sock", sockPath, "--meta", metaPath)
	cmd.Stdin = bytes.NewReader(specJSON)
	cmd.Stdout = nil
	cmd.Stderr = nil
	cmd.SysProcAttr = &syscall.SysProcAttr{Setsid: true}
	if err := cmd.Start(); err != nil {
		return nil, HostHello{}, nil, fmt.Errorf("spawn pty-host: %w", err)
	}
	// Release child so daemon never holds zombie wait state or signals it on daemon exit.
	go func() { _ = cmd.Wait() }()

	// Wait briefly for pty-host to bind its Unix socket.
	deadline := time.Now().Add(4 * time.Second)
	var lastErr error
	for time.Now().Before(deadline) {
		handle, hello, replay, err := attachDetachedHostPTY(sockPath, metaPath)
		if err == nil {
			return handle, hello, replay, nil
		}
		lastErr = err
		time.Sleep(25 * time.Millisecond)
	}
	return nil, HostHello{}, nil, fmt.Errorf("connect to pty-host %s: %w", sessionID, lastErr)
}

func attachDetachedHostPTY(sockPath, metaPath string) (*remotePTYHandle, HostHello, []byte, error) {
	conn, err := net.DialTimeout("unix", sockPath, 1500*time.Millisecond)
	if err != nil {
		return nil, HostHello{}, nil, err
	}

	// Read mandatory initial hello frame.
	_ = conn.SetReadDeadline(time.Now().Add(2 * time.Second))
	mType, payload, err := readHostFrame(conn)
	if err != nil || mType != hostMsgHello {
		_ = conn.Close()
		if err == nil {
			err = fmt.Errorf("unexpected first frame 0x%x", mType)
		}
		return nil, HostHello{}, nil, err
	}
	var hello HostHello
	if err := json.Unmarshal(payload, &hello); err != nil {
		_ = conn.Close()
		return nil, HostHello{}, nil, err
	}
	_ = conn.SetReadDeadline(time.Time{})

	pr, pw := io.Pipe()
	h := &remotePTYHandle{
		conn:     conn,
		sockPath: sockPath,
		metaPath: metaPath,
		childPID: hello.ChildPID,
		hostPID:  hello.HostPID,
		outR:     pr,
		outW:     pw,
		exitCh:   make(chan int, 1),
	}

	// Check if host immediately followed hello with a replay frame (short non-blocking peek window
	// isn't needed: our reader goroutine routes MsgReplay + MsgOutput seamlessly, OR we can read
	// initial replay synchronously if host sent it right after hello!).
	// Because pty-host pushes hello, then optional replay before returning to accept/read,
	// let's peek with a brief 40ms deadline for an immediate replay frame so Attach() can hydrate
	// vt.SafeEmulator silently before broadcasting live output!
	var replay []byte
	_ = conn.SetReadDeadline(time.Now().Add(40 * time.Millisecond))
	t2, p2, err2 := readHostFrame(conn)
	_ = conn.SetReadDeadline(time.Time{})
	if err2 == nil {
		switch t2 {
		case hostMsgReplay:
			replay = p2
		case hostMsgOutput:
			replay = p2
		case hostMsgExit:
			code := 0
			if len(p2) == 4 {
				code = int(int32(binary.BigEndian.Uint32(p2)))
			}
			h.finishExit(code)
		}
	} else {
		var ne net.Error
		if !errors.As(err2, &ne) || !ne.Timeout() {
			_ = conn.Close()
			return nil, HostHello{}, nil, err2
		}
	}

	if hello.Exited {
		h.finishExit(hello.ExitCode)
	}

	go h.pumpLoop()
	return h, hello, replay, nil
}

func (h *remotePTYHandle) pumpLoop() {
	defer func() {
		_ = h.outW.Close()
		h.finishExit(h.exitCode)
	}()
	for {
		msgType, payload, err := readHostFrame(h.conn)
		if err != nil {
			return
		}
		switch msgType {
		case hostMsgReplay, hostMsgOutput:
			if len(payload) > 0 {
				if _, werr := h.outW.Write(payload); werr != nil {
					return
				}
			}
		case hostMsgExit:
			code := 0
			if len(payload) == 4 {
				code = int(int32(binary.BigEndian.Uint32(payload)))
			}
			h.finishExit(code)
			return
		}
	}
}

func (h *remotePTYHandle) finishExit(code int) {
	h.exitOnce.Do(func() {
		h.exitCode = code
		h.exitCh <- code
		close(h.exitCh)
	})
}

func (h *remotePTYHandle) Read(p []byte) (int, error) {
	return h.outR.Read(p)
}

func (h *remotePTYHandle) Write(p []byte) (int, error) {
	h.writeMu.Lock()
	defer h.writeMu.Unlock()
	if h.closed.Load() {
		return 0, io.ErrClosedPipe
	}
	if err := writeHostFrame(h.conn, hostMsgInput, p); err != nil {
		return 0, err
	}
	return len(p), nil
}

func (h *remotePTYHandle) Resize(cols, rows int) error {
	h.writeMu.Lock()
	defer h.writeMu.Unlock()
	if h.closed.Load() {
		return nil
	}
	var buf [4]byte
	binary.BigEndian.PutUint16(buf[0:2], uint16(cols))
	binary.BigEndian.PutUint16(buf[2:4], uint16(rows))
	return writeHostFrame(h.conn, hostMsgResize, buf[:])
}

func (h *remotePTYHandle) PID() int {
	return h.childPID
}

func (h *remotePTYHandle) Wait() (int, error) {
	code, ok := <-h.exitCh
	if !ok {
		return h.exitCode, nil
	}
	return code, nil
}

// Detach cleanly disconnects from pty-host WITHOUT stopping the child process.
func (h *remotePTYHandle) Detach() error {
	h.detached.Store(true)
	h.writeMu.Lock()
	if !h.closed.Load() {
		_ = writeHostFrame(h.conn, hostMsgDetach, nil)
	}
	h.writeMu.Unlock()
	return h.Close()
}

// Stop instructs pty-host to terminate the hosted child process tree and exit.
func (h *remotePTYHandle) Stop(doneCh <-chan struct{}) error {
	h.writeMu.Lock()
	if !h.closed.Load() {
		_ = writeHostFrame(h.conn, hostMsgStop, nil)
	}
	h.writeMu.Unlock()

	select {
	case <-doneCh:
		return nil
	case <-time.After(2500 * time.Millisecond):
		// Fallback hard kill if host is unresponsive.
		if h.childPID > 0 {
			signalProcessTree(h.childPID, syscall.SIGKILL)
		}
		if h.hostPID > 0 {
			_ = syscall.Kill(h.hostPID, syscall.SIGKILL)
		}
		_ = h.Close()
		select {
		case <-doneCh:
		case <-time.After(300 * time.Millisecond):
		}
		return nil
	}
}

func (h *remotePTYHandle) Close() error {
	if h.closed.Swap(true) {
		return nil
	}
	_ = h.outW.Close()
	return h.conn.Close()
}

// DiscoverHostMetas scans hostDir for live pty-host metadata files and removes stale dead files.
func DiscoverHostMetas(hostDir string) []HostMeta {
	entries, err := os.ReadDir(hostDir)
	if err != nil {
		return nil
	}
	var live []HostMeta
	for _, e := range entries {
		if e.IsDir() || !strings.HasSuffix(e.Name(), ".json") {
			continue
		}
		metaPath := filepath.Join(hostDir, e.Name())
		raw, err := os.ReadFile(metaPath)
		if err != nil {
			continue
		}
		var meta HostMeta
		if json.Unmarshal(raw, &meta) != nil || meta.ID == "" || meta.SockPath == "" {
			_ = os.Remove(metaPath)
			continue
		}
		// Quick liveness check: host PID exists and socket exists.
		if meta.HostPID > 0 && syscall.Kill(meta.HostPID, 0) != nil {
			_ = os.Remove(metaPath)
			_ = os.Remove(meta.SockPath)
			continue
		}
		if _, statErr := os.Stat(meta.SockPath); statErr != nil {
			_ = os.Remove(metaPath)
			continue
		}
		live = append(live, meta)
	}
	return live
}
