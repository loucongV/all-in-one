//go:build !windows

package ptymgr

import (
	"errors"
	"fmt"
	"io"
	"os"
	"os/exec"
	"syscall"
	"time"

	"github.com/creack/pty"
)

type ptyHandle interface {
	io.ReadWriteCloser
	Resize(cols, rows int) error
	Wait() (int, error)
	Stop(doneCh <-chan struct{}) error
	PID() int
}

type unixPTYHandle struct {
	cmd  *exec.Cmd
	ptmx *os.File
}

func startPlatformPTY(binary string, args []string, dir string, env []string, cols, rows int) (ptyHandle, error) {
	cmd := exec.Command(binary, args...)
	cmd.Dir = dir
	cmd.Env = env
	ptmx, err := pty.StartWithSize(cmd, &pty.Winsize{
		Cols: uint16(cols),
		Rows: uint16(rows),
	})
	if err != nil {
		return nil, fmt.Errorf("start pty %s: %w", binary, err)
	}
	return &unixPTYHandle{cmd: cmd, ptmx: ptmx}, nil
}

func (h *unixPTYHandle) Read(p []byte) (int, error)  { return h.ptmx.Read(p) }
func (h *unixPTYHandle) Write(p []byte) (int, error) { return h.ptmx.Write(p) }
func (h *unixPTYHandle) Close() error                { return h.ptmx.Close() }
func (h *unixPTYHandle) PID() int {
	if h.cmd != nil && h.cmd.Process != nil {
		return h.cmd.Process.Pid
	}
	return 0
}

func (h *unixPTYHandle) Resize(cols, rows int) error {
	return pty.Setsize(h.ptmx, &pty.Winsize{
		Cols: uint16(cols),
		Rows: uint16(rows),
	})
}

func (h *unixPTYHandle) Wait() (int, error) {
	err := h.cmd.Wait()
	if err == nil {
		return 0, nil
	}
	var exitErr *exec.ExitError
	if errors.As(err, &exitErr) {
		return exitErr.ExitCode(), err
	}
	return 1, err
}

func (h *unixPTYHandle) Stop(doneCh <-chan struct{}) error {
	proc := h.cmd.Process
	if proc == nil {
		return nil
	}
	signalProcessTree(proc.Pid, syscall.SIGTERM)
	select {
	case <-doneCh:
		signalProcessTree(proc.Pid, syscall.SIGKILL)
		return nil
	case <-time.After(1500 * time.Millisecond):
		signalProcessTree(proc.Pid, syscall.SIGKILL)
		_ = proc.Kill()
		<-doneCh
		return nil
	}
}
