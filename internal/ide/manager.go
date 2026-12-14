package ide

import (
	"archive/tar"
	"bytes"
	"compress/gzip"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"html"
	"io"
	"net"
	"net/http"
	"net/http/httputil"
	"net/url"
	"os"
	"os/exec"
	"path/filepath"
	"regexp"
	"runtime"
	"strconv"
	"strings"
	"sync"
	"time"
)

const (
	// OpenVSCodeVersion is the pinned Gitpod openvscode-server release (>= v1.97.2 for --server-base-path).
	OpenVSCodeVersion = "1.98.2"
	BasePath          = "/ide"
)

// Status describes the current installation & runtime state of OpenVSCode Server.
type Status struct {
	Supported      bool     `json:"supported"`
	Version        string   `json:"version"`
	Installed      bool     `json:"installed"`
	Installing     bool     `json:"installing"`
	InstallStage   string   `json:"install_stage,omitempty"`
	InstallPct     int      `json:"install_pct,omitempty"`
	Running        bool     `json:"running"`
	Starting       bool     `json:"starting"`
	Port           int      `json:"port,omitempty"`
	BasePath       string   `json:"base_path"`
	BinaryPath     string   `json:"binary_path,omitempty"`
	InstallDir     string   `json:"install_dir"`
	LastError      string   `json:"last_error,omitempty"`
	InstalledExts  []string `json:"installed_extensions,omitempty"`
	InstallingExts []string `json:"installing_extensions,omitempty"`
}

// ExtensionPreset describes a curated 1-click Open VSX extension pack.
type ExtensionPreset struct {
	ID          string   `json:"id"`
	Name        string   `json:"name"`
	Description string   `json:"description"`
	Extensions  []string `json:"extensions"`
	Installed   bool     `json:"installed"`
	Installing  bool     `json:"installing"`
}

type presetDef struct {
	ID          string
	Name        string
	Description string
	Extensions  []string
}

var curatedPresets = []presetDef{
	{
		ID:          "java",
		Name:        "Java & Maven",
		Description: "Eclipse JDT.LS + Maven 依赖/源码跳转与重构",
		Extensions:  []string{"redhat.java", "vscjava.vscode-maven"},
	},
	{
		ID:          "spring",
		Name:        "Spring Boot",
		Description: "Spring Boot 注解、Bean 与配置智能补全",
		Extensions:  []string{"vmware.vscode-spring-boot"},
	},
	{
		ID:          "go",
		Name:        "Go",
		Description: "官方 Go 扩展 (gopls 跳转、重构、测试)",
		Extensions:  []string{"golang.go"},
	},
	{
		ID:          "python",
		Name:        "Python",
		Description: "Python 语法、虚拟环境与类型跳转",
		Extensions:  []string{"ms-python.python"},
	},
	{
		ID:          "rust",
		Name:        "Rust Analyzer",
		Description: "Rust 类型推导、宏展开与 Cargo 集成",
		Extensions:  []string{"rust-lang.rust-analyzer"},
	},
	{
		ID:          "icons",
		Name:        "Material Icon Theme",
		Description: "全语言文件与目录语义图标主题",
		Extensions:  []string{"pkief.material-icon-theme"},
	},
}

// Manager manages the isolated ~/.aio/ide/ openvscode-server installation, lifecycle,
// extensions, and reverse-proxy target.
type Manager struct {
	homeDir string

	mu             sync.Mutex
	installing     bool
	installStage   string
	installPct     int
	starting       bool
	running        bool
	port           int
	token          string
	cmd            *exec.Cmd
	lastError      string
	proxy          *httputil.ReverseProxy
	installingExts map[string]bool
	cachedExts     []string
	cachedExtsAt   time.Time
}

func NewManager(homeDir string) *Manager {
	if strings.TrimSpace(homeDir) == "" {
		h, _ := os.UserHomeDir()
		homeDir = filepath.Join(h, ".aio")
	}
	return &Manager{
		homeDir:        homeDir,
		installingExts: make(map[string]bool),
	}
}

func (m *Manager) ideRoot() string       { return filepath.Join(m.homeDir, "ide") }
func (m *Manager) serverDir() string     { return filepath.Join(m.ideRoot(), "openvscode-server") }
func (m *Manager) userDataDir() string   { return filepath.Join(m.ideRoot(), "user-data") }
func (m *Manager) extensionsDir() string { return filepath.Join(m.ideRoot(), "extensions") }

func platformSuffix() (string, error) {
	switch runtime.GOOS {
	case "linux":
		switch runtime.GOARCH {
		case "amd64":
			return "linux-x64", nil
		case "arm64":
			return "linux-arm64", nil
		}
	case "darwin":
		switch runtime.GOARCH {
		case "amd64":
			return "darwin-x64", nil
		case "arm64":
			return "darwin-arm64", nil
		}
	}
	return "", fmt.Errorf("openvscode-server 暂不支持当前平台 %s/%s（Windows 请通过 WSL2 网关连接 Linux 引擎）", runtime.GOOS, runtime.GOARCH)
}

func (m *Manager) findBinary() string {
	if override := strings.TrimSpace(os.Getenv("OPENVSCODE_SERVER_BIN")); override != "" {
		if fi, err := os.Stat(override); err == nil && !fi.IsDir() {
			return override
		}
	}
	local := filepath.Join(m.serverDir(), "bin", "openvscode-server")
	if fi, err := os.Stat(local); err == nil && !fi.IsDir() {
		return local
	}
	if p, err := exec.LookPath("openvscode-server"); err == nil {
		return p
	}
	return ""
}

// Status returns the current IDE installation & running status.
func (m *Manager) Status() Status {
	_, platErr := platformSuffix()
	bin := m.findBinary()

	m.mu.Lock()
	st := Status{
		Supported:    platErr == nil || bin != "",
		Version:      OpenVSCodeVersion,
		Installed:    bin != "",
		Installing:   m.installing,
		InstallStage: m.installStage,
		InstallPct:   m.installPct,
		Running:      m.running,
		Starting:     m.starting,
		Port:         m.port,
		BasePath:     BasePath,
		BinaryPath:   bin,
		InstallDir:   m.serverDir(),
		LastError:    m.lastError,
	}
	if !st.Supported && st.LastError == "" && platErr != nil {
		st.LastError = platErr.Error()
	}
	for id := range m.installingExts {
		st.InstallingExts = append(st.InstallingExts, id)
	}
	m.mu.Unlock()

	if bin != "" {
		st.InstalledExts = m.listInstalledExtensions(bin)
	}
	return st
}

// Presets returns curated 1-click extension presets with live installed/installing status.
func (m *Manager) Presets() []ExtensionPreset {
	bin := m.findBinary()
	installedSet := make(map[string]bool)
	if bin != "" {
		for _, id := range m.listInstalledExtensions(bin) {
			installedSet[strings.ToLower(id)] = true
		}
	}

	m.mu.Lock()
	installingMap := make(map[string]bool, len(m.installingExts))
	for k, v := range m.installingExts {
		installingMap[strings.ToLower(k)] = v
	}
	m.mu.Unlock()

	out := make([]ExtensionPreset, 0, len(curatedPresets))
	for _, p := range curatedPresets {
		allInstalled := len(p.Extensions) > 0
		anyInstalling := false
		for _, ext := range p.Extensions {
			low := strings.ToLower(ext)
			if !installedSet[low] {
				allInstalled = false
			}
			if installingMap[low] {
				anyInstalling = true
			}
		}
		out = append(out, ExtensionPreset{
			ID:          p.ID,
			Name:        p.Name,
			Description: p.Description,
			Extensions:  p.Extensions,
			Installed:   allInstalled,
			Installing:  anyInstalling,
		})
	}
	return out
}

func (m *Manager) listInstalledExtensions(bin string) []string {
	m.mu.Lock()
	if time.Since(m.cachedExtsAt) < 5*time.Second && m.cachedExts != nil {
		cp := append([]string(nil), m.cachedExts...)
		m.mu.Unlock()
		return cp
	}
	m.mu.Unlock()

	// Fast read directly from ~/.aio/ide/extensions/extensions.json if present (avoids spawning node).
	extJSON := filepath.Join(m.extensionsDir(), "extensions.json")
	var found []string
	if raw, err := os.ReadFile(extJSON); err == nil {
		var entries []struct {
			Identifier struct {
				ID string `json:"id"`
			} `json:"identifier"`
		}
		if json.Unmarshal(raw, &entries) == nil {
			for _, e := range entries {
				if id := strings.TrimSpace(e.Identifier.ID); id != "" {
					found = append(found, id)
				}
			}
		}
	}
	if len(found) == 0 {
		// Fallback: scan directory names (publisher.name-version)
		if dirEntries, err := os.ReadDir(m.extensionsDir()); err == nil {
			for _, de := range dirEntries {
				if !de.IsDir() {
					continue
				}
				name := de.Name()
				if idx := strings.LastIndex(name, "-"); idx > 0 {
					found = append(found, name[:idx])
				}
			}
		}
	}
	_ = bin

	m.mu.Lock()
	m.cachedExts = found
	m.cachedExtsAt = time.Now()
	m.mu.Unlock()
	return found
}

// InstallAsync downloads and extracts openvscode-server into ~/.aio/ide/openvscode-server,
// and optionally starts it automatically once installed.
func (m *Manager) InstallAsync(autoStart bool, token string) error {
	suffix, err := platformSuffix()
	if err != nil {
		return err
	}

	m.mu.Lock()
	if m.installing {
		m.mu.Unlock()
		return nil
	}
	m.installing = true
	m.installStage = "准备下载 OpenVSCode Server…"
	m.installPct = 0
	m.lastError = ""
	m.mu.Unlock()

	go func() {
		err := m.doInstall(suffix)
		m.mu.Lock()
		m.installing = false
		if err != nil {
			m.lastError = err.Error()
			m.installStage = ""
		} else {
			m.installStage = "安装完成"
			m.installPct = 100
		}
		m.mu.Unlock()

		if err == nil && autoStart {
			_ = m.EnsureStarted(token)
		}
	}()
	return nil
}

func (m *Manager) doInstall(suffix string) error {
	tag := fmt.Sprintf("openvscode-server-v%s", OpenVSCodeVersion)
	fileName := fmt.Sprintf("%s-%s.tar.gz", tag, suffix)
	dlURL := fmt.Sprintf("https://github.com/gitpod-io/openvscode-server/releases/download/%s/%s", tag, fileName)
	if mirror := strings.TrimSpace(os.Getenv("AIO_OPENVSCODE_URL")); mirror != "" {
		dlURL = mirror
	}

	if err := os.MkdirAll(m.ideRoot(), 0o755); err != nil {
		return err
	}
	tmpFile := filepath.Join(m.ideRoot(), fileName+".downloading")
	_ = os.Remove(tmpFile)
	defer os.Remove(tmpFile)

	client := &http.Client{Timeout: 15 * time.Minute}
	req, err := http.NewRequest(http.MethodGet, dlURL, nil)
	if err != nil {
		return err
	}
	req.Header.Set("User-Agent", "all-in-one-ide/1.0")
	resp, err := client.Do(req)
	if err != nil {
		return fmt.Errorf("下载 OpenVSCode 失败: %w", err)
	}
	defer resp.Body.Close()
	if resp.StatusCode != http.StatusOK {
		return fmt.Errorf("下载 OpenVSCode 返回 HTTP %d (%s)", resp.StatusCode, dlURL)
	}

	out, err := os.Create(tmpFile)
	if err != nil {
		return err
	}
	total := resp.ContentLength
	var written int64
	buf := make([]byte, 64*1024)
	lastReport := time.Time{}
	for {
		n, readErr := resp.Body.Read(buf)
		if n > 0 {
			if _, wErr := out.Write(buf[:n]); wErr != nil {
				out.Close()
				return wErr
			}
			written += int64(n)
			if time.Since(lastReport) > 250*time.Millisecond {
				lastReport = time.Now()
				pct := 0
				stage := fmt.Sprintf("下载中 %.1f MB…", float64(written)/(1024*1024))
				if total > 0 {
					pct = int((written * 85) / total)
					stage = fmt.Sprintf("下载中 %.1f / %.1f MB…", float64(written)/(1024*1024), float64(total)/(1024*1024))
				}
				m.mu.Lock()
				m.installStage = stage
				m.installPct = pct
				m.mu.Unlock()
			}
		}
		if readErr == io.EOF {
			break
		}
		if readErr != nil {
			out.Close()
			return fmt.Errorf("读取下载流失败: %w", readErr)
		}
	}
	if err := out.Close(); err != nil {
		return err
	}

	m.mu.Lock()
	m.installStage = "正在解压 OpenVSCode Server…"
	m.installPct = 90
	m.mu.Unlock()

	stageDir := filepath.Join(m.ideRoot(), "openvscode-server.staging")
	_ = os.RemoveAll(stageDir)
	if err := os.MkdirAll(stageDir, 0o755); err != nil {
		return err
	}
	if err := extractTarGzStripTop(tmpFile, stageDir); err != nil {
		_ = os.RemoveAll(stageDir)
		return fmt.Errorf("解压失败: %w", err)
	}

	// Atomically swap into ~/.aio/ide/openvscode-server
	m.Stop()
	_ = os.RemoveAll(m.serverDir())
	if err := os.Rename(stageDir, m.serverDir()); err != nil {
		_ = os.RemoveAll(stageDir)
		return err
	}

	if m.findBinary() == "" {
		return errors.New("解压后未找到 bin/openvscode-server")
	}
	return nil
}

func extractTarGzStripTop(archivePath, destDir string) error {
	f, err := os.Open(archivePath)
	if err != nil {
		return err
	}
	defer f.Close()
	gz, err := gzip.NewReader(f)
	if err != nil {
		return err
	}
	defer gz.Close()

	tr := tar.NewReader(gz)
	cleanDest := filepath.Clean(destDir) + string(os.PathSeparator)

	for {
		hdr, err := tr.Next()
		if err == io.EOF {
			break
		}
		if err != nil {
			return err
		}
		// Strip top-level folder (e.g. openvscode-server-v1.98.2-linux-x64/)
		parts := strings.SplitN(strings.TrimPrefix(filepath.ToSlash(hdr.Name), "./"), "/", 2)
		if len(parts) < 2 || strings.TrimSpace(parts[1]) == "" {
			continue
		}
		rel := filepath.FromSlash(parts[1])
		target := filepath.Join(destDir, rel)
		if !strings.HasPrefix(filepath.Clean(target), cleanDest) {
			continue
		}
		switch hdr.Typeflag {
		case tar.TypeDir:
			if err := os.MkdirAll(target, os.FileMode(hdr.Mode)&0o777); err != nil {
				return err
			}
		case tar.TypeReg:
			if err := os.MkdirAll(filepath.Dir(target), 0o755); err != nil {
				return err
			}
			mode := os.FileMode(hdr.Mode) & 0o777
			if mode == 0 {
				mode = 0o644
			}
			wf, err := os.OpenFile(target, os.O_CREATE|os.O_WRONLY|os.O_TRUNC, mode)
			if err != nil {
				return err
			}
			if _, err := io.Copy(wf, tr); err != nil {
				wf.Close()
				return err
			}
			if err := wf.Close(); err != nil {
				return err
			}
		case tar.TypeSymlink:
			if err := os.MkdirAll(filepath.Dir(target), 0o755); err != nil {
				return err
			}
			_ = os.Remove(target)
			_ = os.Symlink(hdr.Linkname, target)
		}
	}
	return nil
}

func (m *Manager) seedDefaultSettings() {
	userDir := filepath.Join(m.userDataDir(), "User")
	machineDir := filepath.Join(m.userDataDir(), "Machine")
	_ = os.MkdirAll(userDir, 0o755)
	_ = os.MkdirAll(machineDir, 0o755)
	_ = os.MkdirAll(m.extensionsDir(), 0o755)

	defaults := map[string]any{
		"workbench.startupEditor":                          "none",
		"workbench.welcomePage.walkthroughs.openOnInstall": false,
		"workbench.tips.enabled":                           false,
		"security.workspace.trust.enabled":                 false,
		"window.menuBarVisibility":                         "compact",
		"window.commandCenter":                             false,
		"workbench.layoutControl.enabled":                  false,
		"telemetry.telemetryLevel":                         "off",
		"git.autoRepositoryDetection":                      "subFolders",
		"git.repositoryScanMaxDepth":                       3,
		"editor.fontSize":                                  13,
		"editor.minimap.enabled":                           false,
		"editor.smoothScrolling":                           true,
		"workbench.colorTheme":                             "Default Dark Modern",
	}
	if jdk21 := detectJDK21Home(); jdk21 != "" {
		defaults["java.jdt.ls.java.home"] = jdk21
	}

	// Write both User/settings.json and Machine/settings.json (VS Code Web remote server reads Machine/settings.json!).
	for _, dir := range []string{userDir, machineDir} {
		settingsPath := filepath.Join(dir, "settings.json")
		if _, err := os.Stat(settingsPath); err == nil {
			continue
		}
		if raw, err := json.MarshalIndent(defaults, "", "  "); err == nil {
			_ = os.WriteFile(settingsPath, raw, 0o644)
		}
	}
}

func detectJDK21Home() string {
	home, _ := os.UserHomeDir()
	candidates := []string{
		filepath.Join(home, ".sdkman", "candidates", "java"),
		"/usr/lib/jvm",
		"/Library/Java/JavaVirtualMachines",
	}
	for _, root := range candidates {
		entries, err := os.ReadDir(root)
		if err != nil {
			continue
		}
		for _, e := range entries {
			name := strings.ToLower(e.Name())
			if !strings.Contains(name, "21") && !strings.Contains(name, "22") && !strings.Contains(name, "23") && !strings.Contains(name, "24") && !strings.Contains(name, "25") {
				continue
			}
			dir := filepath.Join(root, e.Name())
			if runtime.GOOS == "darwin" {
				if fi, err := os.Stat(filepath.Join(dir, "Contents", "Home", "bin", "java")); err == nil && !fi.IsDir() {
					return filepath.Join(dir, "Contents", "Home")
				}
			}
			if fi, err := os.Stat(filepath.Join(dir, "bin", "java")); err == nil && !fi.IsDir() {
				return dir
			}
		}
	}
	return ""
}

func findFreeLoopbackPort() (int, error) {
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		return 0, err
	}
	defer ln.Close()
	addr, ok := ln.Addr().(*net.TCPAddr)
	if !ok {
		return 0, errors.New("unable to resolve free loopback port")
	}
	return addr.Port, nil
}

// EnsureStarted launches openvscode-server on a loopback port if it is not already running.
func (m *Manager) EnsureStarted(token string) error {
	bin := m.findBinary()
	if bin == "" {
		return errors.New("OpenVSCode Server 尚未安装")
	}

	m.mu.Lock()
	if m.running && m.cmd != nil && m.cmd.Process != nil {
		m.mu.Unlock()
		return nil
	}
	if m.starting {
		m.mu.Unlock()
		return nil
	}
	m.starting = true
	m.lastError = ""
	m.mu.Unlock()

	m.seedDefaultSettings()

	port, err := findFreeLoopbackPort()
	if err != nil {
		m.mu.Lock()
		m.starting = false
		m.lastError = err.Error()
		m.mu.Unlock()
		return err
	}

	args := []string{
		"--host", "127.0.0.1",
		"--port", fmt.Sprintf("%d", port),
		"--server-base-path", BasePath,
		"--user-data-dir", m.userDataDir(),
		"--extensions-dir", m.extensionsDir(),
		"--accept-server-license-terms",
		"--telemetry-level", "off",
	}
	if strings.TrimSpace(token) != "" {
		args = append(args, "--connection-token", token)
	} else {
		args = append(args, "--without-connection-token")
	}

	cmd := exec.Command(bin, args...)
	cmd.Env = os.Environ()
	logPath := filepath.Join(m.ideRoot(), "openvscode.log")
	if lf, err := os.OpenFile(logPath, os.O_CREATE|os.O_WRONLY|os.O_TRUNC, 0o644); err == nil {
		cmd.Stdout = lf
		cmd.Stderr = lf
	}
	if err := cmd.Start(); err != nil {
		m.mu.Lock()
		m.starting = false
		m.lastError = fmt.Sprintf("启动 OpenVSCode 失败: %v", err)
		m.mu.Unlock()
		return err
	}

	// Wait until loopback port accepts TCP connections (up to 15s).
	ready := false
	deadline := time.Now().Add(15 * time.Second)
	for time.Now().Before(deadline) {
		conn, dErr := net.DialTimeout("tcp", fmt.Sprintf("127.0.0.1:%d", port), 250*time.Millisecond)
		if dErr == nil {
			_ = conn.Close()
			ready = true
			break
		}
		time.Sleep(150 * time.Millisecond)
	}

	if !ready {
		_ = cmd.Process.Kill()
		m.mu.Lock()
		m.starting = false
		m.lastError = "OpenVSCode Server 启动超时，请查看 ~/.aio/ide/openvscode.log"
		m.mu.Unlock()
		return errors.New("openvscode-server startup timeout")
	}

	targetURL, _ := url.Parse(fmt.Sprintf("http://127.0.0.1:%d", port))
	rp := httputil.NewSingleHostReverseProxy(targetURL)
	origDirector := rp.Director
	rp.Director = func(req *http.Request) {
		origDirector(req)
		// Request uncompressed HTML for the workbench entry page so ModifyResponse can inject
		// AIO-matched theme & layout defaults cleanly without touching static asset compression.
		if req.URL.Path == BasePath || req.URL.Path == BasePath+"/" {
			req.Header.Del("Accept-Encoding")
		}
	}
	rp.ModifyResponse = func(resp *http.Response) error {
		// Allow embedding inside AIO Desktop/Web iframe (same-machine Electron or Vite dev origin).
		resp.Header.Del("X-Frame-Options")
		if csp := resp.Header.Get("Content-Security-Policy"); csp != "" {
			resp.Header.Set("Content-Security-Policy", stripFrameAncestors(csp))
		}
		ct := strings.ToLower(resp.Header.Get("Content-Type"))
		if resp.StatusCode == http.StatusOK && strings.Contains(ct, "text/html") && resp.Request != nil {
			aioTheme := resp.Request.URL.Query().Get("aio_theme")
			raw, err := io.ReadAll(resp.Body)
			_ = resp.Body.Close()
			if err != nil {
				return err
			}
			patched := patchWorkbenchHTML(raw, aioTheme)
			resp.Body = io.NopCloser(bytes.NewReader(patched))
			resp.ContentLength = int64(len(patched))
			resp.Header.Set("Content-Length", strconv.Itoa(len(patched)))
			resp.Header.Del("Content-Encoding")
		}
		return nil
	}
	rp.ErrorHandler = func(w http.ResponseWriter, r *http.Request, err error) {
		http.Error(w, "OpenVSCode proxy error: "+err.Error(), http.StatusBadGateway)
	}

	m.mu.Lock()
	m.cmd = cmd
	m.port = port
	m.token = token
	m.proxy = rp
	m.running = true
	m.starting = false
	m.mu.Unlock()

	go func(c *exec.Cmd, p int) {
		_ = c.Wait()
		m.mu.Lock()
		if m.cmd == c && m.port == p {
			m.running = false
			m.port = 0
			m.cmd = nil
			m.proxy = nil
		}
		m.mu.Unlock()
	}(cmd, port)

	return nil
}

func stripFrameAncestors(csp string) string {
	parts := strings.Split(csp, ";")
	out := make([]string, 0, len(parts))
	for _, p := range parts {
		trim := strings.TrimSpace(p)
		if trim == "" {
			continue
		}
		if strings.HasPrefix(strings.ToLower(trim), "frame-ancestors ") {
			continue
		}
		out = append(out, trim)
	}
	return strings.Join(out, "; ")
}

type ideThemeProfile struct {
	vsCodeTheme string
	canvas      string
	chrome      string
	panel       string
	elevated    string
	border      string
	accent      string
	hover       string
	active      string
	fg          string
	fgMuted     string
}

func themeProfileForAIO(name string) ideThemeProfile {
	switch strings.ToLower(strings.TrimSpace(name)) {
	case "zed":
		return ideThemeProfile{
			vsCodeTheme: "Default Dark Modern",
			canvas:      "#21242b",
			chrome:      "#1b1e24",
			panel:       "#282c34",
			elevated:    "#2f343e",
			border:      "#2d323b",
			accent:      "#61afef",
			hover:       "#2c313c",
			active:      "#2c3a4d",
			fg:          "#e5e9f0",
			fgMuted:     "#8b92a1",
		}
	case "tokyo":
		return ideThemeProfile{
			vsCodeTheme: "Default Dark Modern",
			canvas:      "#16161e",
			chrome:      "#1a1b26",
			panel:       "#1f2335",
			elevated:    "#24283b",
			border:      "#282d42",
			accent:      "#7aa2f7",
			hover:       "#24283b",
			active:      "#283457",
			fg:          "#c0caf5",
			fgMuted:     "#737aa2",
		}
	case "multica-light":
		return ideThemeProfile{
			vsCodeTheme: "Default Light Modern",
			canvas:      "#fafafa",
			chrome:      "#f4f4f5",
			panel:       "#ffffff",
			elevated:    "#ffffff",
			border:      "#e4e4e7",
			accent:      "#18181b",
			hover:       "#f0f0f2",
			active:      "#e4e4e7",
			fg:          "#18181b",
			fgMuted:     "#71717a",
		}
	case "multica-dark":
		return ideThemeProfile{
			vsCodeTheme: "Default Dark Modern",
			canvas:      "#131316",
			chrome:      "#101013",
			panel:       "#19191d",
			elevated:    "#202025",
			border:      "#27272d",
			accent:      "#e4e4e7",
			hover:       "#222228",
			active:      "#2c2c34",
			fg:          "#fafafa",
			fgMuted:     "#8e9099",
		}
	case "paper", "light":
		return ideThemeProfile{
			vsCodeTheme: "Default Light Modern",
			canvas:      "#ffffff",
			chrome:      "#f6f7f9",
			panel:       "#ffffff",
			elevated:    "#f1f3f6",
			border:      "#e5e7ec",
			accent:      "#4f5bd5",
			hover:       "#eef0f4",
			active:      "#e8eafb",
			fg:          "#111318",
			fgMuted:     "#687082",
		}
	default: // linear / Obsidian
		return ideThemeProfile{
			vsCodeTheme: "Default Dark Modern",
			canvas:      "#0a0b0d",
			chrome:      "#0f1013",
			panel:       "#15171b",
			elevated:    "#1a1c22",
			border:      "#1f2229",
			accent:      "#7b87f5",
			hover:       "#1a1c22",
			active:      "#21253a",
			fg:          "#f2f3f5",
			fgMuted:     "#8a8f9c",
		}
	}
}

var workbenchMetaRe = regexp.MustCompile(`(<meta\s+id="vscode-workbench-web-configuration"\s+data-settings=")([^"]*)(")`)

// patchWorkbenchHTML injects AIO's exact theme palette and clean embedded defaults into
// OpenVSCode's workbench HTML meta configuration so it blends seamlessly with AIO's shell.
func patchWorkbenchHTML(raw []byte, aioTheme string) []byte {
	prof := themeProfileForAIO(aioTheme)
	s := string(raw)

	s = workbenchMetaRe.ReplaceAllStringFunc(s, func(match string) string {
		sub := workbenchMetaRe.FindStringSubmatch(match)
		if len(sub) != 4 {
			return match
		}
		decoded := html.UnescapeString(sub[2])
		var cfg map[string]any
		if err := json.Unmarshal([]byte(decoded), &cfg); err != nil {
			return match
		}
		defaults, _ := cfg["configurationDefaults"].(map[string]any)
		if defaults == nil {
			defaults = map[string]any{}
		}
		defaults["workbench.colorTheme"] = prof.vsCodeTheme
		defaults["window.autoDetectColorScheme"] = false
		defaults["window.commandCenter"] = false
		defaults["window.menuBarVisibility"] = "compact"
		defaults["workbench.layoutControl.enabled"] = false
		defaults["workbench.startupEditor"] = "none"
		defaults["workbench.welcomePage.walkthroughs.openOnInstall"] = false
		defaults["workbench.tips.enabled"] = false
		defaults["security.workspace.trust.enabled"] = false
		defaults["editor.minimap.enabled"] = false
		defaults["editor.fontSize"] = 13
		defaults["editor.smoothScrolling"] = true
		defaults["git.autoRepositoryDetection"] = "subFolders"
		defaults["git.repositoryScanMaxDepth"] = 3
		defaults["workbench.colorCustomizations"] = map[string]string{
			"editor.background":                prof.canvas,
			"editorGutter.background":          prof.canvas,
			"sideBar.background":               prof.chrome,
			"sideBar.border":                   prof.border,
			"sideBarSectionHeader.background":  prof.chrome,
			"sideBarSectionHeader.border":      prof.border,
			"activityBar.background":           prof.chrome,
			"activityBar.border":               prof.border,
			"activityBar.activeBorder":         prof.accent,
			"activityBar.foreground":           prof.fg,
			"activityBar.inactiveForeground":   prof.fgMuted,
			"activityBarBadge.background":      prof.accent,
			"titleBar.activeBackground":        prof.chrome,
			"titleBar.inactiveBackground":      prof.chrome,
			"titleBar.border":                  prof.border,
			"editorGroupHeader.tabsBackground": prof.chrome,
			"editorGroupHeader.tabsBorder":     prof.border,
			"tab.activeBackground":             prof.canvas,
			"tab.inactiveBackground":           prof.chrome,
			"tab.border":                       prof.border,
			"tab.activeBorderTop":              prof.accent,
			"panel.background":                 prof.chrome,
			"panel.border":                     prof.border,
			"statusBar.background":             prof.chrome,
			"statusBar.noFolderBackground":     prof.chrome,
			"statusBar.border":                 prof.border,
			"statusBar.foreground":             prof.fgMuted,
			"focusBorder":                      prof.accent,
			"list.hoverBackground":             prof.hover,
			"list.activeSelectionBackground":   prof.active,
			"list.inactiveSelectionBackground": prof.hover,
			"input.background":                 prof.panel,
			"input.border":                     prof.border,
			"dropdown.background":              prof.panel,
			"dropdown.border":                  prof.border,
			"breadcrumb.background":            prof.canvas,
			"editorWidget.background":          prof.panel,
			"editorWidget.border":              prof.border,
			"menu.background":                  prof.panel,
			"menu.border":                      prof.border,
			"notifications.background":         prof.panel,
			"notifications.border":             prof.border,
		}
		cfg["configurationDefaults"] = defaults

		encoded, err := json.Marshal(cfg)
		if err != nil {
			return match
		}
		return sub[1] + html.EscapeString(string(encoded)) + sub[3]
	})

	// Eliminate white flash before workbench JS paints.
	bootStyle := fmt.Sprintf(`<style>html,body{background:%s !important;color:%s !important;}</style></head>`, prof.canvas, prof.fg)
	s = strings.Replace(s, "</head>", bootStyle, 1)
	return []byte(s)
}

// Stop terminates the running openvscode-server instance if active.
func (m *Manager) Stop() {
	m.mu.Lock()
	cmd := m.cmd
	m.cmd = nil
	m.running = false
	m.starting = false
	m.port = 0
	m.proxy = nil
	m.mu.Unlock()

	if cmd != nil && cmd.Process != nil {
		_ = cmd.Process.Kill()
	}
}

// Uninstall stops openvscode-server and removes ~/.aio/ide/openvscode-server (keeps user-data & extensions).
func (m *Manager) Uninstall() error {
	m.Stop()
	return os.RemoveAll(m.serverDir())
}

// InstallExtensionsAsync installs one or more Open VSX extension IDs via openvscode-server CLI.
func (m *Manager) InstallExtensionsAsync(extIDs []string) error {
	bin := m.findBinary()
	if bin == "" {
		return errors.New("请先安装 OpenVSCode Server")
	}
	cleaned := make([]string, 0, len(extIDs))
	for _, id := range extIDs {
		id = strings.TrimSpace(id)
		if id != "" {
			cleaned = append(cleaned, id)
		}
	}
	if len(cleaned) == 0 {
		return errors.New("至少指定一个扩展 ID")
	}

	m.mu.Lock()
	for _, id := range cleaned {
		m.installingExts[id] = true
	}
	m.mu.Unlock()

	go func() {
		for _, id := range cleaned {
			ctx, cancel := context.WithTimeout(context.Background(), 5*time.Minute)
			cmd := exec.CommandContext(ctx, bin,
				"--extensions-dir", m.extensionsDir(),
				"--user-data-dir", m.userDataDir(),
				"--install-extension", id,
			)
			cmd.Env = os.Environ()
			out, err := cmd.CombinedOutput()
			cancel()

			m.mu.Lock()
			delete(m.installingExts, id)
			m.cachedExtsAt = time.Time{} // invalidate cache
			if err != nil {
				msg := strings.TrimSpace(string(out))
				if len(msg) > 220 {
					msg = msg[len(msg)-220:]
				}
				m.lastError = fmt.Sprintf("安装扩展 %s 失败: %v (%s)", id, err, msg)
			}
			m.mu.Unlock()
		}
	}()
	return nil
}

// ServeProxy proxies HTTP and WebSocket traffic for /ide/* to the running openvscode-server.
func (m *Manager) ServeProxy(w http.ResponseWriter, r *http.Request) {
	m.mu.Lock()
	rp := m.proxy
	running := m.running
	m.mu.Unlock()

	if !running || rp == nil {
		http.Error(w, "OpenVSCode Server is not running", http.StatusServiceUnavailable)
		return
	}
	rp.ServeHTTP(w, r)
}
