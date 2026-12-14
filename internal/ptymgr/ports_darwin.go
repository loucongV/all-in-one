//go:build darwin

package ptymgr

import (
	"context"
	"os/exec"
	"sort"
	"strconv"
	"strings"
	"time"
)

func scanProcessTreeListeningPorts(rootPID int) []int {
	if rootPID <= 0 {
		return nil
	}
	pids := collectDescendantPIDsDarwin(rootPID)
	pidStrs := make([]string, 0, len(pids))
	for _, p := range pids {
		pidStrs = append(pidStrs, strconv.Itoa(p))
	}
	ctx, cancel := context.WithTimeout(context.Background(), 500*time.Millisecond)
	defer cancel()
	out, err := exec.CommandContext(ctx, "lsof", "-nP", "-a", "-p", strings.Join(pidStrs, ","), "-iTCP", "-sTCP:LISTEN", "-Fn").Output()
	if err != nil {
		return nil
	}
	portSet := make(map[int]struct{})
	for _, line := range strings.Split(string(out), "\n") {
		if !strings.HasPrefix(line, "n") {
			continue
		}
		colon := strings.LastIndex(line, ":")
		if colon < 0 {
			continue
		}
		p, err := strconv.Atoi(strings.TrimSpace(line[colon+1:]))
		if err == nil && p > 0 && p <= 65535 {
			portSet[p] = struct{}{}
		}
	}
	ports := make([]int, 0, len(portSet))
	for p := range portSet {
		ports = append(ports, p)
	}
	sort.Ints(ports)
	return ports
}

func collectDescendantPIDsDarwin(rootPID int) []int {
	seen := map[int]struct{}{rootPID: {}}
	queue := []int{rootPID}
	out := []int{rootPID}
	for len(queue) > 0 && len(out) < 128 {
		pid := queue[0]
		queue = queue[1:]
		ctx, cancel := context.WithTimeout(context.Background(), 200*time.Millisecond)
		raw, err := exec.CommandContext(ctx, "pgrep", "-P", strconv.Itoa(pid)).Output()
		cancel()
		if err != nil {
			continue
		}
		for _, field := range strings.Fields(string(raw)) {
			cpid, err := strconv.Atoi(field)
			if err != nil || cpid <= 0 {
				continue
			}
			if _, ok := seen[cpid]; !ok {
				seen[cpid] = struct{}{}
				queue = append(queue, cpid)
				out = append(out, cpid)
			}
		}
	}
	return out
}
