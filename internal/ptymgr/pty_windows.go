//go:build windows

package ptymgr

import (
	"context"
	"fmt"
	"io"
	"strings"
	"syscall"

	"github.com/UserExistsError/conpty"
)

type ptyHandle interface {
	io.ReadWriteCloser
	Resize(cols, rows int) error
	Wait() (int, error)
	Stop(doneCh <-chan struct{}) error
	PID() int
}

type windowsPTYHandle struct {
	cpty *conpty.ConPty
}

func buildWindowsCommandLine(binary string, args []string) string {
	parts := make([]string, 0, 1+len(args))
	parts = append(parts, syscall.EscapeArg(binary))
	for _, a := range args {
		parts = append(parts, syscall.EscapeArg(a))
	}
	return strings.Join(parts, " ")
}

func startPlatformPTY(binary string, args []string, dir string, env []string, cols, rows int) (ptyHandle, error) {
	cmdLine := buildWindowsCommandLine(binary, args)
	opts := []conpty.ConPtyOption{
		conpty.ConPtyDimensions(cols, rows),
	}
	if dir != "" {
		opts = append(opts, conpty.ConPtyWorkDir(dir))
	}
	if len(env) > 0 {
		opts = append(opts, conpty.ConPtyEnv(env))
	}
	cpty, err := conpty.Start(cmdLine, opts...)
	if err != nil {
		return nil, fmt.Errorf("start conpty %s: %w", binary, err)
	}
	return &windowsPTYHandle{cpty: cpty}, nil
}

func (h *windowsPTYHandle) Read(p []byte) (int, error)  { return h.cpty.Read(p) }
func (h *windowsPTYHandle) Write(p []byte) (int, error) { return h.cpty.Write(p) }
func (h *windowsPTYHandle) Close() error                { return h.cpty.Close() }
func (h *windowsPTYHandle) PID() int                    { return 0 }

func (h *windowsPTYHandle) Resize(cols, rows int) error {
	return h.cpty.Resize(cols, rows)
}

func (h *windowsPTYHandle) Wait() (int, error) {
	code, err := h.cpty.Wait(context.Background())
	return int(code), err
}

func (h *windowsPTYHandle) Stop(doneCh <-chan struct{}) error {
	_ = h.cpty.Close()
	<-doneCh
	return nil
}
