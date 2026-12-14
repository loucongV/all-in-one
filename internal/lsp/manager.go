package lsp

import (
	"bytes"
	"context"
	"crypto/md5"
	"encoding/hex"
	"errors"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"regexp"
	"runtime"
	"sort"
	"strconv"
	"strings"
	"sync"
)

// ExtensionInfo describes a lightweight, on-demand language extension managed in ~/.aio/lsp/.
type ExtensionInfo struct {
	ID          string   `json:"id"`
	Name        string   `json:"name"`
	Languages   []string `json:"languages"`
	Binary      string   `json:"binary"`
	Description string   `json:"description"`
	Footprint   string   `json:"footprint"`
	Prereq      string   `json:"prereq"`
	Installed   bool     `json:"installed"`
	Source      string   `json:"source,omitempty"` // "managed" | "system" | ""
	BinaryPath  string   `json:"binary_path,omitempty"`
	Installing  bool     `json:"installing,omitempty"`
	LastLog     string   `json:"last_log,omitempty"`
	LastError   string   `json:"last_error,omitempty"`
}

type extensionDef struct {
	ID          string
	Name        string
	Languages   []string
	Binary      string
	Args        []string
	Description string
	Footprint   string
	Prereq      string
	RootMarkers []string
	ManagedRel  []string // candidate relative paths under ~/.aio/lsp/
}

var catalog = []extensionDef{
	{
		ID:          "go",
		Name:        "Go 语言支持 (gopls)",
		Languages:   []string{"go"},
		Binary:      "gopls",
		Args:        []string{"serve"},
		Description: "官方 Go 语言服务器：精准跨包跳定义、实时编译报错、悬停文档与补全",
		Footprint:   "~25MB · 按需启动",
		Prereq:      "go",
		RootMarkers: []string{"go.work", "go.mod"},
		ManagedRel:  []string{filepath.Join("go", "bin", "gopls")},
	},
	{
		ID:          "typescript",
		Name:        "TypeScript / JS 支持",
		Languages:   []string{"typescript", "javascript"},
		Binary:      "typescript-language-server",
		Args:        []string{"--stdio"},
		Description: "轻量 TS/JS/JSX/TSX 语义分析、类型诊断与跨模块跳转",
		Footprint:   "~45MB · 按需启动",
		Prereq:      "npm",
		RootMarkers: []string{"tsconfig.json", "jsconfig.json", "package.json"},
		ManagedRel:  []string{filepath.Join("typescript", "node_modules", ".bin", "typescript-language-server")},
	},
	{
		ID:          "java",
		Name:        "Java 轻量扩展 (JDT.LS)",
		Languages:   []string{"java"},
		Binary:      "jdtls",
		Args:        nil,
		Description: "Eclipse JDT.LS 轻量 Java/Maven/Gradle 索引、类型跳转与报错提示（无重型 IDE 进程）",
		Footprint:   "~55MB · 仅打开 .java 时按需启动",
		Prereq:      "java",
		RootMarkers: []string{"pom.xml", "build.gradle", "build.gradle.kts", "settings.gradle"},
		ManagedRel:  []string{filepath.Join("java", "bin", "jdtls")},
	},
	{
		ID:          "python",
		Name:        "Python 支持 (Pyright)",
		Languages:   []string{"python"},
		Binary:      "pyright-langserver",
		Args:        []string{"--stdio"},
		Description: "微软 Pyright 静态类型检查、跨模块跳转与快速补全",
		Footprint:   "~20MB · 按需启动",
		Prereq:      "npm",
		RootMarkers: []string{"pyproject.toml", "pyrightconfig.json", "requirements.txt", "setup.py"},
		ManagedRel:  []string{filepath.Join("python", "node_modules", ".bin", "pyright-langserver")},
	},
	{
		ID:          "rust",
		Name:        "Rust 支持 (rust-analyzer)",
		Languages:   []string{"rust"},
		Binary:      "rust-analyzer",
		Args:        nil,
		Description: "官方 rust-analyzer 语义跳转、宏展开与借用检查提示",
		Footprint:   "~35MB · 按需启动",
		Prereq:      "rustup",
		RootMarkers: []string{"Cargo.toml"},
		ManagedRel:  []string{filepath.Join("rust", "bin", "rust-analyzer")},
	},
}

// Manager installs, isolates, and resolves lightweight LSP language extensions in <aioHome>/lsp/.
type Manager struct {
	baseDir string

	mu    sync.Mutex
	state map[string]*installState
}

type installState struct {
	installing bool
	log        string
	err        string
}

func NewManager(aioHome string) *Manager {
	return &Manager{
		baseDir: filepath.Join(aioHome, "lsp"),
		state:   make(map[string]*installState),
	}
}

func (m *Manager) BaseDir() string {
	return m.baseDir
}

func exeSuffix(p string) string {
	if runtime.GOOS == "windows" && !strings.HasSuffix(strings.ToLower(p), ".exe") && !strings.HasSuffix(strings.ToLower(p), ".cmd") {
		return p + ".exe"
	}
	return p
}

func (m *Manager) resolveDef(def extensionDef) (binPath, source string) {
	// 1. Prefer isolated extension installed under ~/.aio/lsp/
	for _, rel := range def.ManagedRel {
		cand := filepath.Join(m.baseDir, rel)
		if runtime.GOOS == "windows" {
			for _, ext := range []string{".cmd", ".exe", ""} {
				if fi, err := os.Stat(cand + ext); err == nil && !fi.IsDir() {
					return cand + ext, "managed"
				}
			}
		} else {
			if fi, err := os.Stat(cand); err == nil && !fi.IsDir() {
				return cand, "managed"
			}
		}
	}
	// 2. Fallback to system PATH
	if p, err := exec.LookPath(def.Binary); err == nil {
		return p, "system"
	}
	return "", ""
}

// List returns all curated lightweight language extensions with live installation status.
func (m *Manager) List() []ExtensionInfo {
	m.mu.Lock()
	defer m.mu.Unlock()

	out := make([]ExtensionInfo, 0, len(catalog))
	for _, def := range catalog {
		binPath, source := m.resolveDef(def)
		st := m.state[def.ID]
		info := ExtensionInfo{
			ID:          def.ID,
			Name:        def.Name,
			Languages:   append([]string(nil), def.Languages...),
			Binary:      def.Binary,
			Description: def.Description,
			Footprint:   def.Footprint,
			Prereq:      def.Prereq,
			Installed:   binPath != "",
			Source:      source,
			BinaryPath:  binPath,
		}
		if st != nil {
			info.Installing = st.installing
			info.LastLog = st.log
			info.LastError = st.err
		}
		out = append(out, info)
	}
	return out
}

// LookupForLanguage resolves the installed LSP executable, args, and root markers for a Monaco language ID.
func (m *Manager) LookupForLanguage(lang string) (binPath string, args []string, markers []string, err error) {
	key := strings.ToLower(strings.TrimSpace(lang))
	for _, def := range catalog {
		for _, l := range def.Languages {
			if l == key {
				p, _ := m.resolveDef(def)
				if p == "" {
					return "", nil, def.RootMarkers, fmt.Errorf("语言扩展 %q 尚未安装", def.Name)
				}
				return p, def.Args, def.RootMarkers, nil
			}
		}
	}
	return "", nil, nil, fmt.Errorf("no language extension registered for %q", lang)
}

// FindProjectRoot walks up from workspaceRoot/fileRel to find the best module/project root
// inside workspaceRoot. For Maven/Gradle multi-module repositories (where child and parent both
// have pom.xml inside a multi-repo parent like erp/), it climbs to the highest contiguous ancestor
// containing a marker without escaping above workspaceRoot.
func FindProjectRoot(workspaceRoot, fileRel string, markers []string) string {
	absRoot, err := filepath.Abs(workspaceRoot)
	if err != nil {
		return workspaceRoot
	}
	absRoot = filepath.Clean(absRoot)
	if strings.TrimSpace(fileRel) == "" || len(markers) == 0 {
		return absRoot
	}
	cur := filepath.Clean(filepath.Join(absRoot, filepath.FromSlash(fileRel)))
	if fi, err := os.Stat(cur); err == nil && !fi.IsDir() {
		cur = filepath.Dir(cur)
	}
	if cur != absRoot && !strings.HasPrefix(cur, absRoot+string(os.PathSeparator)) {
		return absRoot
	}
	hasMarker := func(dir string) bool {
		for _, mk := range markers {
			if _, err := os.Stat(filepath.Join(dir, mk)); err == nil {
				return true
			}
		}
		return false
	}

	best := ""
	for {
		if hasMarker(cur) {
			best = cur
		} else if best != "" {
			// Stop once we've left a contiguous multi-module tree (e.g. climbed out of sample-backend into erp/).
			break
		}
		if cur == absRoot {
			break
		}
		parent := filepath.Dir(cur)
		if parent == cur {
			break
		}
		cur = parent
	}
	if best != "" {
		return best
	}
	return absRoot
}

// ResolveProjectRoot resolves the exact LSP root directory and optional Maven settings path for a file.
func (m *Manager) ResolveProjectRoot(workspaceRoot, fileRel, lang string) (projectRoot, mavenSettings string) {
	_, _, markers, _ := m.LookupForLanguage(lang)
	if len(markers) == 0 {
		key := strings.ToLower(strings.TrimSpace(lang))
		for _, def := range catalog {
			for _, l := range def.Languages {
				if l == key {
					markers = def.RootMarkers
				}
			}
		}
	}
	projectRoot = FindProjectRoot(workspaceRoot, fileRel, markers)
	if strings.EqualFold(strings.TrimSpace(lang), "java") {
		if home, err := os.UserHomeDir(); err == nil {
			cand := filepath.Join(home, ".m2", "settings.xml")
			if fi, err := os.Stat(cand); err == nil && !fi.IsDir() {
				mavenSettings = cand
			}
		}
	}
	return projectRoot, mavenSettings
}

// LaunchArgs builds language-specific runtime arguments (e.g. jdtls -data workspace cache + JDK 21+ executable).
func (m *Manager) LaunchArgs(lang, projectRoot string, baseArgs []string) []string {
	args := append([]string(nil), baseArgs...)
	if !strings.EqualFold(strings.TrimSpace(lang), "java") {
		return args
	}
	sum := md5.Sum([]byte(filepath.Clean(projectRoot)))
	dataDir := filepath.Join(m.baseDir, "workspaces", "java-"+hex.EncodeToString(sum[:6]))
	_ = os.MkdirAll(dataDir, 0o755)
	args = append(args, "-data", dataDir)
	if java21 := findJavaExecutableMinVersion(21); java21 != "" {
		args = append(args, "--java-executable", java21)
	}
	return args
}

var javaMajorRe = regexp.MustCompile(`version "(\d+)`)

func javaMajorVersion(javaBin string) int {
	out, err := exec.Command(javaBin, "-version").CombinedOutput()
	if err != nil && len(out) == 0 {
		return 0
	}
	m := javaMajorRe.FindSubmatch(out)
	if len(m) < 2 {
		return 0
	}
	n, _ := strconv.Atoi(string(m[1]))
	return n
}

// findJavaExecutableMinVersion searches PATH, JAVA_HOME, SDKMAN, and standard JVM folders for a JDK >= minMajor.
// Prefers the lowest matching LTS (e.g. JDK 21 over 25) for maximum JDT.LS stability.
func findJavaExecutableMinVersion(minMajor int) string {
	type cand struct {
		path  string
		major int
	}
	seen := make(map[string]bool)
	var list []cand
	check := func(bin string) {
		bin = filepath.Clean(bin)
		if seen[bin] {
			return
		}
		seen[bin] = true
		fi, err := os.Stat(bin)
		if err != nil || fi.IsDir() {
			return
		}
		if v := javaMajorVersion(bin); v >= minMajor {
			list = append(list, cand{path: bin, major: v})
		}
	}

	exeName := "java"
	if runtime.GOOS == "windows" {
		exeName = "java.exe"
	}
	if jh := strings.TrimSpace(os.Getenv("JAVA_HOME")); jh != "" {
		check(filepath.Join(jh, "bin", exeName))
	}
	if p, err := exec.LookPath(exeName); err == nil {
		check(p)
	}
	if home, err := os.UserHomeDir(); err == nil {
		globs := []string{
			filepath.Join(home, ".sdkman", "candidates", "java", "*", "bin", exeName),
			filepath.Join(home, ".jdks", "*", "bin", exeName),
			"/usr/lib/jvm/*/bin/" + exeName,
			"/Library/Java/JavaVirtualMachines/*/Contents/Home/bin/" + exeName,
		}
		for _, g := range globs {
			matches, _ := filepath.Glob(g)
			for _, m := range matches {
				check(m)
			}
		}
	}
	if len(list) == 0 {
		return ""
	}
	sort.Slice(list, func(i, j int) bool {
		return list[i].major < list[j].major
	})
	return list[0].path
}

// StartInstall launches an isolated background installation of extension id into ~/.aio/lsp/<id>.
func (m *Manager) StartInstall(id string, onDone func()) error {
	var def *extensionDef
	for i := range catalog {
		if catalog[i].ID == id {
			def = &catalog[i]
			break
		}
	}
	if def == nil {
		return fmt.Errorf("unknown language extension: %s", id)
	}

	m.mu.Lock()
	st := m.state[id]
	if st == nil {
		st = &installState{}
		m.state[id] = st
	}
	if st.installing {
		m.mu.Unlock()
		return nil
	}
	st.installing = true
	st.err = ""
	st.log = fmt.Sprintf("开始安装 %s 到 %s ...", def.Name, filepath.Join(m.baseDir, def.ID))
	m.mu.Unlock()

	go func(d extensionDef) {
		out, err := m.runIsolatedInstall(context.Background(), d)
		m.mu.Lock()
		st.installing = false
		if out != "" {
			st.log = tailString(out, 2400)
		}
		if err != nil {
			st.err = err.Error()
		} else {
			st.err = ""
			if st.log == "" {
				st.log = "安装完成"
			}
		}
		m.mu.Unlock()
		if onDone != nil {
			onDone()
		}
	}(*def)

	return nil
}

func (m *Manager) runIsolatedInstall(ctx context.Context, d extensionDef) (string, error) {
	extDir := filepath.Join(m.baseDir, d.ID)
	if err := os.MkdirAll(extDir, 0o755); err != nil {
		return "", err
	}

	switch d.ID {
	case "go":
		goBin, err := exec.LookPath("go")
		if err != nil {
			return "", errors.New("未检测到 go 工具链，请先安装 Go")
		}
		binDir := filepath.Join(extDir, "bin")
		_ = os.MkdirAll(binDir, 0o755)
		cmd := exec.CommandContext(ctx, goBin, "install", "golang.org/x/tools/gopls@latest")
		cmd.Env = append(os.Environ(), "GOBIN="+binDir)
		return runCapture(cmd)

	case "typescript":
		npmBin, err := exec.LookPath("npm")
		if err != nil {
			return "", errors.New("未检测到 npm，请先安装 Node.js")
		}
		cmd := exec.CommandContext(ctx, npmBin, "install", "--no-audit", "--no-fund", "--prefix", extDir, "typescript", "typescript-language-server")
		return runCapture(cmd)

	case "python":
		npmBin, err := exec.LookPath("npm")
		if err != nil {
			return "", errors.New("未检测到 npm，请先安装 Node.js（Pyright 通过轻量 Node 包隔离安装）")
		}
		cmd := exec.CommandContext(ctx, npmBin, "install", "--no-audit", "--no-fund", "--prefix", extDir, "pyright")
		return runCapture(cmd)

	case "java":
		if _, err := exec.LookPath("java"); err != nil {
			return "", errors.New("未检测到 java (JDK 17+)，请先安装 JDK")
		}
		curlBin, err := exec.LookPath("curl")
		if err != nil {
			return "", errors.New("未检测到 curl")
		}
		tarBin, err := exec.LookPath("tar")
		if err != nil {
			return "", errors.New("未检测到 tar")
		}
		// Download official Eclipse JDT.LS milestone tarball into isolated ~/.aio/lsp/java
		archive := filepath.Join(extDir, "jdtls.tar.gz")
		const jdtlsURL = "https://download.eclipse.org/jdtls/milestones/1.43.0/jdt-language-server-1.43.0-202412191447.tar.gz"
		dl := exec.CommandContext(ctx, curlBin, "-fSL", "--retry", "2", "-o", archive, jdtlsURL)
		if out, err := runCapture(dl); err != nil {
			return out, fmt.Errorf("下载 JDT.LS 失败: %w", err)
		}
		extract := exec.CommandContext(ctx, tarBin, "-xzf", archive, "-C", extDir)
		out, err := runCapture(extract)
		_ = os.Remove(archive)
		if err != nil {
			return out, fmt.Errorf("解压 JDT.LS 失败: %w", err)
		}
		return "Eclipse JDT.LS 1.43.0 已安装到 " + extDir, nil

	case "rust":
		rustupBin, err := exec.LookPath("rustup")
		if err != nil {
			return "", errors.New("未检测到 rustup，请先安装 Rust 工具链")
		}
		cmd := exec.CommandContext(ctx, rustupBin, "component", "add", "rust-analyzer")
		return runCapture(cmd)

	default:
		return "", fmt.Errorf("unsupported extension: %s", d.ID)
	}
}

// Uninstall removes the isolated extension directory under ~/.aio/lsp/<id>.
func (m *Manager) Uninstall(id string) error {
	valid := false
	for _, def := range catalog {
		if def.ID == id {
			valid = true
			break
		}
	}
	if !valid {
		return fmt.Errorf("unknown extension: %s", id)
	}
	m.mu.Lock()
	if st := m.state[id]; st != nil && st.installing {
		m.mu.Unlock()
		return errors.New("扩展正在安装中，请稍候")
	}
	delete(m.state, id)
	m.mu.Unlock()
	return os.RemoveAll(filepath.Join(m.baseDir, id))
}

func runCapture(cmd *exec.Cmd) (string, error) {
	var buf bytes.Buffer
	cmd.Stdout = &buf
	cmd.Stderr = &buf
	err := cmd.Run()
	return strings.TrimSpace(buf.String()), err
}

func tailString(s string, max int) string {
	if len(s) <= max {
		return s
	}
	return "…\n" + s[len(s)-max:]
}

// Keep exeSuffix referenced for Windows managed resolution paths.
var _ = exeSuffix
