package main

import (
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"time"

	"github.com/loucongV/all-in-one/internal/adapter"
	"github.com/loucongV/all-in-one/internal/daemon"
	"github.com/loucongV/all-in-one/internal/store"
	"github.com/loucongV/all-in-one/internal/version"
	"github.com/loucongV/all-in-one/internal/webui"
)

func runDoctor() {
	fmt.Printf("aio doctor · %s\n", version.Short())
	fmt.Println(strings.Repeat("─", 60))

	// 1. Daemon & Web UI status
	fmt.Println("\n[1] 后台 Daemon 与 Web UI")
	homeDir, err := store.HomeDir()
	if err != nil {
		printDocLine("FAIL", "AIO 主目录", err.Error())
	} else {
		client := daemon.NewClient(store.SocketPath(homeDir))
		if info, hErr := client.HealthInfo(); hErr == nil {
			dv := info.Version
			if dv == "" {
				dv = "legacy"
			}
			status := "OK"
			note := fmt.Sprintf("运行中 (pid %d, version %s, active PTYs: %d)", info.PID, dv, info.ActiveRuns)
			if exe, eErr := os.Executable(); eErr == nil {
				if fp := daemon.BinFingerprint(exe); fp != "" && info.BinFingerprint != "" && info.BinFingerprint != fp {
					status = "WARN"
					note += " — 与当前二进制版本不一致，可执行 aio reload-daemon 热升级"
				}
			}
			printDocLine(status, "Daemon 进程", note)
		} else {
			printDocLine("INFO", "Daemon 进程", "当前未运行（执行 `aio` 会自动拉起）")
		}

		if ep, epErr := waitDesktopEndpoint(homeDir, 200*time.Millisecond); epErr == nil {
			printDocLine("OK", "Web UI 地址", ep.URL)
		} else {
			printDocLine("INFO", "Web UI 地址", "尚未写入 desktop-endpoint.json")
		}

		hotDist := filepath.Join(homeDir, "web-dist", "index.html")
		if _, stErr := os.Stat(hotDist); stErr == nil {
			printDocLine("OK", "前端资源", "热更新目录就绪 ("+filepath.Join(homeDir, "web-dist")+")")
		} else if webui.HasBundle() {
			printDocLine("OK", "前端资源", "已内嵌 Web UI 静态资源")
		} else {
			printDocLine("WARN", "前端资源", "未检测到 Web UI 构建产物，请执行 `make build-web`")
		}
	}

	// 2. Git toolchain
	fmt.Println("\n[2] Git 工具链")
	if gitOut, err := exec.Command("git", "--version").CombinedOutput(); err == nil {
		printDocLine("OK", "Git 版本", strings.TrimSpace(string(gitOut)))
	} else {
		printDocLine("WARN", "Git 版本", "未找到 git（仅能使用普通目录模式，无法使用 Worktree 与 Diff）")
	}

	// 3. Agent CLIs
	fmt.Println("\n[3] Agent CLI 检测")
	reg := adapter.DefaultRegistry()
	ready := 0
	for _, a := range reg.ListInfo() {
		if a.Available {
			ready++
			printDocLine("OK", a.Label, a.Path)
		} else {
			printDocLine("MISS", a.Label, "未安装")
		}
	}

	fmt.Println(strings.Repeat("─", 60))
	fmt.Printf("诊断完成：已就绪 %d 个 Agent CLI。运行 `aio` 即可打开 Web UI。\n", ready)
}

func printDocLine(level, label, detail string) {
	tag := "[INFO]"
	switch level {
	case "OK":
		tag = "[ OK ]"
	case "WARN":
		tag = "[WARN]"
	case "FAIL":
		tag = "[FAIL]"
	case "MISS":
		tag = "[MISS]"
	}
	fmt.Printf("  %s %-16s %s\n", tag, label, detail)
}
