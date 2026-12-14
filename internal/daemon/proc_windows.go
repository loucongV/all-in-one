//go:build windows

package daemon

import (
	"os"
	"os/exec"
	"syscall"
)

func processAlive(pid int) bool {
	// On Windows, rely on HTTP health probe rather than POSIX kill(pid, 0).
	return false
}

func detachDaemonCmd(cmd *exec.Cmd) {
	cmd.SysProcAttr = &syscall.SysProcAttr{
		CreationFlags: syscall.CREATE_NEW_PROCESS_GROUP,
	}
}

func flockExclusive(f *os.File) {}
func flockUnlock(f *os.File)    {}

func isolateBoardCommand(cmd *exec.Cmd) { detachDaemonCmd(cmd) }
