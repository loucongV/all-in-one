package daemon

import (
	"context"
	"fmt"
	"net/http"
	"os"
	"path/filepath"
	"regexp"
	"sort"
	"strconv"
	"strings"
	"time"
)

// RunningService describes a live listening TCP service (e.g. Vite, Next.js, Go, Java, Python)
// started by an Agent or terminal inside the workspace or local machine.
type RunningService struct {
	PID         int    `json:"pid"`
	Port        int    `json:"port"`
	Address     string `json:"address"`
	URL         string `json:"url"`
	Name        string `json:"name"`
	ProcessName string `json:"process_name"`
	Command     string `json:"command"`
	WorkDir     string `json:"work_dir,omitempty"`
	ProjectName string `json:"project_name,omitempty"`
	InProject   bool   `json:"in_project"`
}

var (
	ssUserRe = regexp.MustCompile(`"([^"]+)",pid=(\d+)`)
)

// internal/infrastructure processes we never expose as user dev services (nor allow stopping).
var ignoredServiceProcs = map[string]bool{
	"aio":              true,
	"agy":              true,
	"codex":            true,
	"claude":           true,
	"cursor":           true,
	"systemd":          true,
	"systemd-resolve":  true,
	"sshd":             true,
	"dockerd":          true,
	"containerd":       true,
	"wsl-pro-service":  true,
	"grok2api":         true,
	"code-server":      true,
	"openvscode-serve": true,
}

func (s *Server) handleListServices(w http.ResponseWriter, r *http.Request) {
	root := cleanAbs(r.URL.Query().Get("root"))
	ctx, cancel := context.WithTimeout(r.Context(), 2*time.Second)
	defer cancel()

	svcs := discoverRunningServices(ctx, root)
	writeJSON(w, http.StatusOK, map[string]any{
		"services": svcs,
	})
}

type procMeta struct {
	cwd     string
	cmdline string
}

func parseSSListeners(raw string, workspaceRoot string, lookup func(pid int) procMeta) []RunningService {
	cleanRoot := ""
	if strings.TrimSpace(workspaceRoot) != "" {
		cleanRoot = filepath.Clean(workspaceRoot)
	}

	type portKey struct {
		pid  int
		port int
	}
	seen := make(map[portKey]bool)
	var out []RunningService

	for _, line := range strings.Split(raw, "\n") {
		fields := strings.Fields(line)
		if len(fields) < 5 || fields[0] != "LISTEN" {
			continue
		}
		localAddr := fields[3]
		addr, port, ok := splitSSAddrPort(localAddr)
		if !ok || port <= 0 || port == 53 || port == 22 {
			continue
		}

		// Extract process name & pid from trailing users:(("node",pid=1234,fd=20))
		rest := strings.Join(fields[5:], " ")
		m := ssUserRe.FindStringSubmatch(rest)
		if m == nil {
			continue
		}
		procName := strings.TrimSpace(m[1])
		pid, err := strconv.Atoi(m[2])
		if err != nil || pid <= 1 || pid == os.Getpid() {
			continue
		}
		if ignoredServiceProcs[strings.ToLower(procName)] {
			continue
		}
		// Skip internal AIO port range (18900) & ephemeral RPC ports without recognizable dev cmdline
		if port == 18900 {
			continue
		}

		pk := portKey{pid: pid, port: port}
		if seen[pk] {
			continue
		}
		seen[pk] = true

		meta := lookup(pid)
		// Skip internal agent/language-server processes disguised under node/go/python
		cmdLow := strings.ToLower(meta.cmdline)
		if strings.Contains(cmdLow, "mcp-remote") ||
			strings.Contains(cmdLow, "language-server") ||
			strings.Contains(cmdLow, "typescript-language-server") ||
			strings.Contains(cmdLow, "gopls") ||
			strings.Contains(cmdLow, "aio daemon") {
			continue
		}

		inProject := false
		if cleanRoot != "" {
			if meta.cwd != "" {
				cCwd := filepath.Clean(meta.cwd)
				if cCwd == cleanRoot || strings.HasPrefix(cCwd, cleanRoot+string(filepath.Separator)) {
					inProject = true
				}
			}
			if !inProject && meta.cmdline != "" && strings.Contains(meta.cmdline, cleanRoot) {
				inProject = true
			}
		}

		projName := ""
		if meta.cwd != "" {
			projName = filepath.Base(filepath.Clean(meta.cwd))
		}
		friendly := detectFriendlyServiceName(procName, meta.cmdline, port)
		compactCmd := meta.cmdline
		if len(compactCmd) > 120 {
			compactCmd = compactCmd[:117] + "..."
		}

		out = append(out, RunningService{
			PID:         pid,
			Port:        port,
			Address:     addr,
			URL:         fmt.Sprintf("http://localhost:%d", port),
			Name:        friendly,
			ProcessName: procName,
			Command:     compactCmd,
			WorkDir:     meta.cwd,
			ProjectName: projName,
			InProject:   inProject,
		})
	}

	sort.Slice(out, func(i, j int) bool {
		if out[i].InProject != out[j].InProject {
			return out[i].InProject
		}
		if out[i].Port != out[j].Port {
			return out[i].Port < out[j].Port
		}
		return out[i].PID < out[j].PID
	})
	return out
}

func splitSSAddrPort(s string) (string, int, bool) {
	idx := strings.LastIndex(s, ":")
	if idx < 0 || idx == len(s)-1 {
		return "", 0, false
	}
	addr := strings.Trim(s[:idx], "[]")
	if addr == "*" || addr == "::" || addr == "" {
		addr = "0.0.0.0"
	}
	port, err := strconv.Atoi(s[idx+1:])
	if err != nil {
		return "", 0, false
	}
	return addr, port, true
}

func detectFriendlyServiceName(procName, cmdline string, port int) string {
	low := strings.ToLower(cmdline + " " + procName)
	switch {
	case strings.Contains(low, "vite"):
		return "Vite"
	case strings.Contains(low, "next-server") || strings.Contains(low, "/next "):
		return "Next.js"
	case strings.Contains(low, "nuxt"):
		return "Nuxt"
	case strings.Contains(low, "webpack"):
		return "Webpack"
	case strings.Contains(low, "uvicorn"):
		return "Uvicorn"
	case strings.Contains(low, "gunicorn"):
		return "Gunicorn"
	case strings.Contains(low, "flask"):
		return "Flask"
	case strings.Contains(low, "django") || strings.Contains(low, "manage.py"):
		return "Django"
	case strings.Contains(low, "spring") || strings.Contains(low, ".jar"):
		// Try extracting jar name (e.g. sample-demo.jar -> sample-demo)
		for _, tok := range strings.Fields(cmdline) {
			if strings.HasSuffix(strings.ToLower(tok), ".jar") {
				return strings.TrimSuffix(filepath.Base(tok), filepath.Ext(tok))
			}
		}
		return "Java"
	case strings.Contains(low, "nginx"):
		return "Nginx"
	case strings.Contains(low, "redis"):
		return "Redis"
	case strings.Contains(low, "postgres"):
		return "PostgreSQL"
	case strings.Contains(low, "mysql"):
		return "MySQL"
	case strings.Contains(low, "node") || strings.Contains(low, "bun") || strings.Contains(low, "deno"):
		return "Node"
	case strings.Contains(low, "python"):
		return "Python"
	case strings.Contains(low, "java"):
		return "Java"
	default:
		if procName != "" {
			return procName
		}
		return fmt.Sprintf("Port %d", port)
	}
}
