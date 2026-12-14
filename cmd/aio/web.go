package main

import (
	"encoding/json"
	"flag"
	"fmt"
	"net/url"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"strings"
	"time"

	"github.com/loucongV/all-in-one/internal/daemon"
	"github.com/loucongV/all-in-one/internal/protocol"
	"github.com/loucongV/all-in-one/internal/store"
	"github.com/loucongV/all-in-one/internal/webui"
)

func runWeb(args []string) {
	fs := flag.NewFlagSet("web", flag.ExitOnError)
	noOpen := fs.Bool("no-open", false, "Print the Web Cockpit URL without launching a browser")
	port := fs.Int("port", 0, "Fixed loopback port when starting a new daemon (e.g. 18900 for stable PWA install)")
	_ = fs.Parse(args)

	if !webui.HasBundle() {
		fatalf("当前二进制未内嵌 Web Cockpit 静态资源，请先运行 `make build-web` 构建。")
	}

	homeDir, err := store.HomeDir()
	if err != nil {
		fatalf("resolve home dir: %v", err)
	}
	if *port > 0 && *port < 65536 {
		_ = os.Setenv("AIO_LISTEN", fmt.Sprintf("127.0.0.1:%d", *port))
	}

	sockPath := store.SocketPath(homeDir)
	client := daemon.NewClient(sockPath)
	if err := client.EnsureDaemon(homeDir); err != nil {
		fatalf("failed to connect/start aio daemon: %v", err)
	}
	_ = client.SyncProxyEnv()

	ep, err := waitDesktopEndpoint(homeDir, 3*time.Second)
	if err != nil {
		fatalf("无法读取 daemon HTTP 监听地址 (%v)。若 daemon 是旧版本或禁用了 TCP，请先执行 `aio stop-daemon` 后重试。", err)
	}

	targetURL := strings.TrimRight(ep.URL, "/") + "/"
	if ep.Token != "" {
		targetURL += "?token=" + url.QueryEscape(ep.Token)
	}

	fmt.Printf("AIO Web Cockpit 已就绪：\n  %s\n", targetURL)
	if u, parseErr := url.Parse(ep.URL); parseErr == nil && u.Port() != "" {
		fmt.Printf("\n远程 SSH 转发命令：\n  ssh -N -L %s:127.0.0.1:%s <your-ssh-host>\n", u.Port(), u.Port())
	}
	fmt.Println("\n提示：可在 Chrome / Edge 地址栏右侧点击「安装应用」，将其作为独立桌面窗口运行。")

	if !*noOpen {
		if openErr := openHostBrowser(targetURL); openErr != nil {
			fmt.Printf("\n未能自动唤起浏览器 (%v)，请手动复制上方链接打开。\n", openErr)
		}
	}
}

func waitDesktopEndpoint(homeDir string, timeout time.Duration) (protocol.DesktopEndpointInfo, error) {
	path := filepath.Join(homeDir, "desktop-endpoint.json")
	deadline := time.Now().Add(timeout)
	var lastErr error
	for time.Now().Before(deadline) {
		raw, err := os.ReadFile(path)
		if err == nil && len(raw) > 0 {
			var info protocol.DesktopEndpointInfo
			if jErr := json.Unmarshal(raw, &info); jErr == nil && strings.TrimSpace(info.URL) != "" {
				return info, nil
			} else if jErr != nil {
				lastErr = jErr
			}
		} else if err != nil {
			lastErr = err
		}
		time.Sleep(120 * time.Millisecond)
	}
	if lastErr == nil {
		lastErr = fmt.Errorf("desktop-endpoint.json empty")
	}
	return protocol.DesktopEndpointInfo{}, lastErr
}

func openHostBrowser(targetURL string) error {
	var cmds [][]string
	switch runtime.GOOS {
	case "darwin":
		cmds = [][]string{{"open", targetURL}}
	case "windows":
		cmds = [][]string{{"cmd.exe", "/c", "start", "", targetURL}}
	default:
		if isWSLHost() {
			cmds = [][]string{
				{"wslview", targetURL},
				{"cmd.exe", "/c", "start", "", strings.ReplaceAll(targetURL, "&", "^&")},
				{"explorer.exe", targetURL},
			}
		} else {
			cmds = [][]string{
				{"xdg-open", targetURL},
				{"sensible-browser", targetURL},
			}
		}
	}
	var lastErr error
	for _, c := range cmds {
		if _, err := exec.LookPath(c[0]); err != nil {
			lastErr = err
			continue
		}
		cmd := exec.Command(c[0], c[1:]...)
		if err := cmd.Start(); err != nil {
			lastErr = err
			continue
		}
		go func() { _ = cmd.Wait() }()
		return nil
	}
	if lastErr == nil {
		lastErr = fmt.Errorf("no browser launcher found")
	}
	return lastErr
}

func isWSLHost() bool {
	if os.Getenv("WSL_DISTRO_NAME") != "" || os.Getenv("WSL_INTEROP") != "" {
		return true
	}
	if raw, err := os.ReadFile("/proc/version"); err == nil {
		low := strings.ToLower(string(raw))
		return strings.Contains(low, "microsoft") || strings.Contains(low, "wsl")
	}
	return false
}
