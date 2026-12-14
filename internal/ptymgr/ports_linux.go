//go:build linux

package ptymgr

import (
	"bufio"
	"fmt"
	"os"
	"path/filepath"
	"sort"
	"strconv"
	"strings"
)

// scanProcessTreeListeningPorts inspects /proc without spawning any subprocesses to
// return all TCP listening ports owned by rootPID and its entire descendant tree.
func scanProcessTreeListeningPorts(rootPID int) []int {
	if rootPID <= 0 {
		return nil
	}
	pids := collectDescendantPIDsLinux(rootPID)
	inodes := make(map[string]struct{})
	for _, pid := range pids {
		fdDir := fmt.Sprintf("/proc/%d/fd", pid)
		entries, err := os.ReadDir(fdDir)
		if err != nil {
			continue
		}
		for _, e := range entries {
			target, err := os.Readlink(filepath.Join(fdDir, e.Name()))
			if err != nil {
				continue
			}
			if strings.HasPrefix(target, "socket:[") && strings.HasSuffix(target, "]") {
				inode := target[len("socket:[") : len(target)-1]
				if inode != "" {
					inodes[inode] = struct{}{}
				}
			}
		}
	}
	if len(inodes) == 0 {
		return nil
	}

	portSet := make(map[int]struct{})
	for _, procNetFile := range []string{"/proc/net/tcp", "/proc/net/tcp6"} {
		for _, p := range parseProcNetListeningPorts(procNetFile, inodes) {
			portSet[p] = struct{}{}
		}
	}
	if len(portSet) == 0 {
		return nil
	}
	ports := make([]int, 0, len(portSet))
	for p := range portSet {
		ports = append(ports, p)
	}
	sort.Ints(ports)
	return ports
}

func collectDescendantPIDsLinux(rootPID int) []int {
	seen := map[int]struct{}{rootPID: {}}
	queue := []int{rootPID}
	out := []int{rootPID}

	for len(queue) > 0 && len(out) < 256 {
		pid := queue[0]
		queue = queue[1:]
		taskDir := fmt.Sprintf("/proc/%d/task", pid)
		tasks, err := os.ReadDir(taskDir)
		if err != nil {
			continue
		}
		for _, t := range tasks {
			raw, err := os.ReadFile(filepath.Join(taskDir, t.Name(), "children"))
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
	}
	return out
}

func parseProcNetListeningPorts(path string, inodes map[string]struct{}) []int {
	f, err := os.Open(path)
	if err != nil {
		return nil
	}
	defer f.Close()

	var ports []int
	sc := bufio.NewScanner(f)
	first := true
	for sc.Scan() {
		if first {
			first = false
			continue
		}
		fields := strings.Fields(sc.Text())
		// Format: sl local_address rem_address st tx_queue:rx_queue tr:tm->when retrnsmt uid timeout inode ...
		if len(fields) < 10 {
			continue
		}
		// 0A == TCP_LISTEN
		if fields[3] != "0A" {
			continue
		}
		if _, ok := inodes[fields[9]]; !ok {
			continue
		}
		colon := strings.LastIndex(fields[1], ":")
		if colon < 0 {
			continue
		}
		port64, err := strconv.ParseInt(fields[1][colon+1:], 16, 32)
		if err != nil || port64 <= 0 || port64 > 65535 {
			continue
		}
		ports = append(ports, int(port64))
	}
	return ports
}
