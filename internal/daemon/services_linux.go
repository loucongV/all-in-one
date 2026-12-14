package daemon

import (
	"bytes"
	"context"
	"errors"
	"fmt"
	"net/http"
	"os"
	"os/exec"
	"strconv"
	"strings"
	"syscall"
	"time"
)

func (s *Server) handleStopService(w http.ResponseWriter, r *http.Request) {
	pidStr := strings.TrimSpace(r.PathValue("pid"))
	pid, err := strconv.Atoi(pidStr)
	if err != nil || pid <= 1 || pid == os.Getpid() {
		writeErr(w, http.StatusBadRequest, errors.New("无效的进程 PID"))
		return
	}

	ctx, cancel := context.WithTimeout(r.Context(), 2*time.Second)
	defer cancel()
	svcs := discoverRunningServices(ctx, "")
	var target *RunningService
	for i := range svcs {
		if svcs[i].PID == pid {
			target = &svcs[i]
			break
		}
	}
	if target == nil {
		writeErr(w, http.StatusNotFound, errors.New("未找到对应运行中的开发服务，或该进程不允许停止"))
		return
	}

	// Never signal a process if its ownership can no longer be verified.
	fi, err := os.Stat(fmt.Sprintf("/proc/%d", pid))
	if err != nil {
		writeErr(w, http.StatusNotFound, errors.New("无法确认服务进程，可能已退出"))
		return
	}
	st, ok := fi.Sys().(*syscall.Stat_t)
	if !ok || int(st.Uid) != os.Getuid() {
		writeErr(w, http.StatusForbidden, errors.New("无权停止非当前用户的进程"))
		return
	}

	if err := syscall.Kill(pid, syscall.SIGTERM); err != nil {
		writeErr(w, http.StatusInternalServerError, fmt.Errorf("停止服务失败: %w", err))
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{
		"ok":   true,
		"pid":  pid,
		"port": target.Port,
		"name": target.Name,
	})
}

func discoverRunningServices(ctx context.Context, workspaceRoot string) []RunningService {
	cmd := exec.CommandContext(ctx, "ss", "-tlnp")
	var out bytes.Buffer
	cmd.Stdout = &out
	if err := cmd.Run(); err != nil {
		return []RunningService{}
	}
	return parseSSListeners(out.String(), workspaceRoot, readProcMeta)
}

func readProcMeta(pid int) procMeta {
	cwd, _ := os.Readlink(fmt.Sprintf("/proc/%d/cwd", pid))
	rawCmd, _ := os.ReadFile(fmt.Sprintf("/proc/%d/cmdline", pid))
	var cmdline string
	if len(rawCmd) > 0 {
		parts := bytes.Split(bytes.TrimRight(rawCmd, "\x00"), []byte{0})
		strParts := make([]string, 0, len(parts))
		for _, p := range parts {
			if len(p) > 0 {
				strParts = append(strParts, string(p))
			}
		}
		cmdline = strings.Join(strParts, " ")
	}
	return procMeta{cwd: cwd, cmdline: cmdline}
}
