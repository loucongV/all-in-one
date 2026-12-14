//go:build !windows

package ptymgr

import (
	"encoding/binary"
	"encoding/json"
	"errors"
	"flag"
	"fmt"
	"io"
	"net"
	"os"
	"os/exec"
	"os/signal"
	"path/filepath"
	"sync"
	"syscall"
	"time"

	"github.com/creack/pty"
)

type hostClient struct {
	conn net.Conn
	send chan hostOutFrame
	done chan struct{}
	once sync.Once
}

type hostOutFrame struct {
	msgType byte
	payload []byte
}

func (c *hostClient) close() {
	c.once.Do(func() {
		close(c.done)
		_ = c.conn.Close()
	})
}

type ptyHostServer struct {
	id       string
	sockPath string
	metaPath string

	cmd  *exec.Cmd
	ptmx *os.File

	mu       sync.Mutex
	cols     int
	rows     int
	rawRing  []byte
	exited   bool
	exitCode int
	client   *hostClient

	stopOnce sync.Once
	exitedCh chan struct{}
}

// RunPTYHost runs a detached, minimal single-session PTY host process (`aio pty-host`).
// It owns the real OS PTY and child process independently of `aio daemon`, so upgrading
// or restarting `aio daemon` never interrupts or kills running Agent/Shell sessions.
func RunPTYHost(args []string) error {
	fs := flag.NewFlagSet("pty-host", flag.ContinueOnError)
	sockPath := fs.String("sock", "", "Unix socket path")
	metaPath := fs.String("meta", "", "Metadata JSON path")
	if err := fs.Parse(args); err != nil {
		return err
	}
	if *sockPath == "" || *metaPath == "" {
		return errors.New("pty-host requires --sock and --meta")
	}

	rawSpec, err := io.ReadAll(os.Stdin)
	if err != nil {
		return fmt.Errorf("read start spec: %w", err)
	}
	var spec HostStartSpec
	if err := json.Unmarshal(rawSpec, &spec); err != nil {
		return fmt.Errorf("decode start spec: %w", err)
	}
	if spec.Binary == "" {
		return errors.New("empty binary in start spec")
	}
	if spec.Cols < 10 {
		spec.Cols = defaultCols
	}
	if spec.Rows < 4 {
		spec.Rows = defaultRows
	}

	// Ignore SIGHUP so closing parent shell/daemon never terminates the hosted child.
	signal.Ignore(syscall.SIGHUP, syscall.SIGPIPE)

	if err := os.MkdirAll(filepath.Dir(*sockPath), 0o700); err != nil {
		return err
	}
	_ = os.Remove(*sockPath)

	ln, err := net.Listen("unix", *sockPath)
	if err != nil {
		return fmt.Errorf("listen %s: %w", *sockPath, err)
	}
	_ = os.Chmod(*sockPath, 0o600)

	cmd := exec.Command(spec.Binary, spec.Args...)
	cmd.Dir = spec.Dir
	cmd.Env = spec.Env
	ptmx, err := pty.StartWithSize(cmd, &pty.Winsize{
		Cols: uint16(spec.Cols),
		Rows: uint16(spec.Rows),
	})
	if err != nil {
		_ = ln.Close()
		_ = os.Remove(*sockPath)
		return fmt.Errorf("start pty %s: %w", spec.Binary, err)
	}

	h := &ptyHostServer{
		id:       spec.ID,
		sockPath: *sockPath,
		metaPath: *metaPath,
		cmd:      cmd,
		ptmx:     ptmx,
		cols:     spec.Cols,
		rows:     spec.Rows,
		exitedCh: make(chan struct{}),
	}

	childPID := 0
	if cmd.Process != nil {
		childPID = cmd.Process.Pid
	}
	meta := HostMeta{
		ID:        spec.ID,
		HostPID:   os.Getpid(),
		ChildPID:  childPID,
		Cols:      spec.Cols,
		Rows:      spec.Rows,
		SockPath:  *sockPath,
		StartedAt: time.Now(),
	}
	if rawMeta, err := json.MarshalIndent(meta, "", "  "); err == nil {
		_ = os.WriteFile(*metaPath, rawMeta, 0o600)
	}

	defer func() {
		_ = ln.Close()
		_ = os.Remove(*sockPath)
		_ = os.Remove(*metaPath)
		_ = ptmx.Close()
	}()

	// 1. Continuously drain PTY stdout into rawRing + live client (NEVER blocks child PTY).
	readDone := make(chan struct{})
	go func() {
		defer close(readDone)
		buf := make([]byte, 32*1024)
		for {
			n, rerr := ptmx.Read(buf)
			if n > 0 {
				chunk := append([]byte(nil), buf[:n]...)
				h.broadcastOutput(chunk)
			}
			if rerr != nil {
				return
			}
		}
	}()

	// 2. Accept daemon attach/reattach connections.
	go func() {
		for {
			conn, aerr := ln.Accept()
			if aerr != nil {
				return
			}
			h.attachClient(conn)
		}
	}()

	// 3. Wait for child process exit.
	waitErr := cmd.Wait()
	code := 0
	if waitErr != nil {
		var exitErr *exec.ExitError
		if errors.As(waitErr, &exitErr) {
			code = exitErr.ExitCode()
		} else {
			code = 1
		}
	}
	// Allow final PTY output drain to flush into ring & client before sending exit frame.
	_ = ptmx.Close()
	select {
	case <-readDone:
	case <-time.After(300 * time.Millisecond):
	}

	var exitPayload [4]byte
	binary.BigEndian.PutUint32(exitPayload[:], uint32(int32(code)))

	h.mu.Lock()
	h.exited = true
	h.exitCode = code
	cl := h.client
	h.mu.Unlock()
	close(h.exitedCh)

	if cl != nil {
		select {
		case cl.send <- hostOutFrame{msgType: hostMsgExit, payload: exitPayload[:]}:
		case <-time.After(300 * time.Millisecond):
		}
		time.Sleep(100 * time.Millisecond)
		cl.close()
	}
	return nil
}

func (h *ptyHostServer) broadcastOutput(chunk []byte) {
	h.mu.Lock()
	h.rawRing = append(h.rawRing, chunk...)
	if len(h.rawRing) > maxRawRingSize {
		h.rawRing = append([]byte(nil), h.rawRing[len(h.rawRing)-maxRawRingSize:]...)
	}
	cl := h.client
	h.mu.Unlock()

	if cl != nil {
		select {
		case cl.send <- hostOutFrame{msgType: hostMsgOutput, payload: chunk}:
		default:
			// Slow/dead client: drop connection instead of ever stalling the child PTY.
			cl.close()
		}
	}
}

func (h *ptyHostServer) attachClient(conn net.Conn) {
	cl := &hostClient{
		conn: conn,
		send: make(chan hostOutFrame, 256),
		done: make(chan struct{}),
	}

	childPID := 0
	if h.cmd != nil && h.cmd.Process != nil {
		childPID = h.cmd.Process.Pid
	}

	// Atomically swap active client & capture exact ring snapshot so zero bytes are lost or duplicated.
	h.mu.Lock()
	prev := h.client
	h.client = cl
	hello := HostHello{
		ID:       h.id,
		HostPID:  os.Getpid(),
		ChildPID: childPID,
		Cols:     h.cols,
		Rows:     h.rows,
		Exited:   h.exited,
		ExitCode: h.exitCode,
	}
	replay := append([]byte(nil), h.rawRing...)
	h.mu.Unlock()

	if prev != nil {
		prev.close()
	}

	helloBytes, _ := json.Marshal(hello)
	cl.send <- hostOutFrame{msgType: hostMsgHello, payload: helloBytes}
	if len(replay) > 0 {
		cl.send <- hostOutFrame{msgType: hostMsgReplay, payload: replay}
	}
	if hello.Exited {
		var exitPayload [4]byte
		binary.BigEndian.PutUint32(exitPayload[:], uint32(int32(hello.ExitCode)))
		cl.send <- hostOutFrame{msgType: hostMsgExit, payload: exitPayload[:]}
	}

	// Writer goroutine
	go func() {
		defer cl.close()
		for {
			select {
			case <-cl.done:
				return
			case f := <-cl.send:
				if err := writeHostFrame(cl.conn, f.msgType, f.payload); err != nil {
					return
				}
			}
		}
	}()

	// Reader goroutine (daemon commands -> PTY)
	go func() {
		defer func() {
			cl.close()
			h.mu.Lock()
			if h.client == cl {
				h.client = nil
			}
			h.mu.Unlock()
		}()
		for {
			msgType, payload, err := readHostFrame(cl.conn)
			if err != nil {
				return
			}
			switch msgType {
			case hostMsgInput:
				if len(payload) > 0 {
					_, _ = h.ptmx.Write(payload)
				}
			case hostMsgResize:
				if len(payload) == 4 {
					cols := int(binary.BigEndian.Uint16(payload[0:2]))
					rows := int(binary.BigEndian.Uint16(payload[2:4]))
					if cols >= 10 && rows >= 4 {
						h.mu.Lock()
						h.cols = cols
						h.rows = rows
						h.mu.Unlock()
						_ = pty.Setsize(h.ptmx, &pty.Winsize{
							Cols: uint16(cols),
							Rows: uint16(rows),
						})
					}
				}
			case hostMsgDetach:
				// Cleanly disconnect daemon while leaving child process & pty-host alive!
				return
			case hostMsgStop:
				go h.terminateChild()
				return
			}
		}
	}()
}

func (h *ptyHostServer) terminateChild() {
	h.stopOnce.Do(func() {
		if h.cmd == nil || h.cmd.Process == nil {
			return
		}
		pid := h.cmd.Process.Pid
		signalProcessTree(pid, syscall.SIGTERM)
		select {
		case <-h.exitedCh:
			signalProcessTree(pid, syscall.SIGKILL)
		case <-time.After(1500 * time.Millisecond):
			signalProcessTree(pid, syscall.SIGKILL)
			_ = h.cmd.Process.Kill()
		}
	})
}
