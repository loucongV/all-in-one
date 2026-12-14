package extensions

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net/http"
	"os"
	"os/exec"
	"path/filepath"
	"slices"
	"sort"
	"strconv"
	"strings"
	"time"
	"unicode"
	"unicode/utf8"

	"github.com/BurntSushi/toml"
)

// AllSyncAgents lists the agents supported for Skill synchronization.
var AllSyncAgents = []string{"claude", "codex", "agy", "cursor", "opencode"}

// AllMCPAgents lists the harnesses supported for unified MCP discovery and synchronization.
var AllMCPAgents = []string{"claude", "codex", "agy", "cursor"}

// SkillItem describes one managed or discovered SKILL.md skill.
type SkillItem struct {
	Name        string   `json:"name"`
	Description string   `json:"description"`
	SourcePath  string   `json:"source_path"`
	SkillMDPath string   `json:"skill_md_path"`
	Managed     bool     `json:"managed"`
	Enabled     bool     `json:"enabled"`
	SyncedTo    []string `json:"synced_to"`
	MetaTokens  int      `json:"meta_tokens"`
	BodyTokens  int      `json:"body_tokens"`
}

// MCPServer defines one unified MCP server entry, either managed in ~/.aio/extensions.json
// or discovered from a native Harness config file.
type MCPServer struct {
	Name      string            `json:"name"`
	Transport string            `json:"transport"` // "stdio" | "http" | "sse"
	Command   string            `json:"command,omitempty"`
	Args      []string          `json:"args,omitempty"`
	URL       string            `json:"url,omitempty"`
	Env       map[string]string `json:"env,omitempty"`
	Headers   map[string]string `json:"headers,omitempty"`
	Enabled   bool              `json:"enabled"`
	Agents    []string          `json:"agents,omitempty"` // empty = all AllMCPAgents
	Managed   bool              `json:"managed"`
	SyncedTo  []string          `json:"synced_to,omitempty"`
	Source    string            `json:"source,omitempty"`
	EstTokens int               `json:"est_tokens,omitempty"`
}

// MCPTemplate is a one-click preset for adding common MCP servers.
type MCPTemplate struct {
	ID        string `json:"id"`
	Name      string `json:"name"`
	Transport string `json:"transport"`
	Command   string `json:"command,omitempty"`
	Args      string `json:"args,omitempty"`
	URL       string `json:"url,omitempty"`
	Desc      string `json:"desc"`
}

// CuratedMCPTemplates returns commonly used MCP presets.
func CuratedMCPTemplates() []MCPTemplate {
	return []MCPTemplate{
		{ID: "filesystem", Name: "Filesystem 文件读写", Transport: "stdio", Command: "npx", Args: "-y @modelcontextprotocol/server-filesystem .", Desc: "官方本地目录安全读写访问"},
		{ID: "fetch", Name: "Fetch 网页抓取", Transport: "stdio", Command: "uvx", Args: "mcp-server-fetch", Desc: "抓取网页并自动转换为 Markdown"},
		{ID: "github", Name: "GitHub PR / Issue", Transport: "stdio", Command: "npx", Args: "-y @modelcontextprotocol/server-github", Desc: "查询仓库、PR、Issue（需 GITHUB_PERSONAL_ACCESS_TOKEN）"},
		{ID: "playwright", Name: "Playwright 浏览器自动化", Transport: "stdio", Command: "npx", Args: "-y @playwright/mcp@latest", Desc: "让 Agent 自动打开浏览器验收页面与截图"},
		{ID: "postgres", Name: "PostgreSQL 只读查库", Transport: "stdio", Command: "npx", Args: "-y @modelcontextprotocol/server-postgres postgresql://user:pass@localhost:5432/db", Desc: "官方只读事务模式查库排障"},
		{ID: "custom-stdio", Name: "自定义 Stdio 命令", Transport: "stdio", Command: "npx", Args: "", Desc: "任意本地命令行 MCP Server"},
		{ID: "custom-http", Name: "自定义 HTTP / SSE 远程服务", Transport: "http", URL: "https://example.com/mcp", Desc: "接入远程 Streamable HTTP 或 SSE MCP 服务"},
	}
}

// MCPHealthResult holds the outcome of probing an MCP server.
type MCPHealthResult struct {
	OK        bool   `json:"ok"`
	Detail    string `json:"detail"`
	LatencyMs int64  `json:"latency_ms"`
}

// Snapshot summarizes all skills, MCP servers, and estimated base context token budget.
type Snapshot struct {
	Skills            []SkillItem
	MCPServers        []MCPServer
	EnabledSkillCount int
	EnabledMCPCount   int
	SkillMetaTokens   int
	MCPBaseTokens     int
	TotalBaseTokens   int
}

type registryFile struct {
	DisabledSkills []string    `json:"disabled_skills,omitempty"`
	MCPServers     []MCPServer `json:"mcp_servers,omitempty"`
	ManagedMCP     []string    `json:"managed_mcp,omitempty"`
}

// Manager manages ~/.aio/skills/ and ~/.aio/mcp.json and synchronizes them into Agent CLI configs.
type Manager struct {
	aioHome  string
	userHome string
}

// NewManager creates an extensions Manager rooted at aioHome (e.g. ~/.aio) and userHome (e.g. ~).
func NewManager(aioHome, userHome string) *Manager {
	return &Manager{aioHome: aioHome, userHome: userHome}
}

// DefaultManager resolves ~/.aio and ~ automatically.
func DefaultManager() (*Manager, error) {
	uHome, err := os.UserHomeDir()
	if err != nil {
		return nil, err
	}
	aioHome := os.Getenv("AIO_HOME")
	if aioHome == "" {
		aioHome = filepath.Join(uHome, ".aio")
	}
	return NewManager(aioHome, uHome), nil
}

func (m *Manager) skillsDir() string    { return filepath.Join(m.aioHome, "skills") }
func (m *Manager) registryPath() string { return filepath.Join(m.aioHome, "extensions.json") }

func (m *Manager) agentSkillDir(agent string) string {
	switch agent {
	case "claude":
		return filepath.Join(m.userHome, ".claude", "skills")
	case "codex":
		return filepath.Join(m.userHome, ".codex", "skills")
	case "agy":
		return filepath.Join(m.userHome, ".gemini", "antigravity-cli", "skills")
	case "cursor":
		return filepath.Join(m.userHome, ".cursor", "skills")
	case "opencode":
		return filepath.Join(m.userHome, ".config", "opencode", "skills")
	default:
		return ""
	}
}

func (m *Manager) loadRegistry() registryFile {
	var reg registryFile
	data, err := os.ReadFile(m.registryPath())
	if err != nil || len(data) == 0 {
		return reg
	}
	_ = json.Unmarshal(data, &reg)
	return reg
}

func (m *Manager) saveRegistry(reg registryFile) error {
	if err := os.MkdirAll(m.aioHome, 0o755); err != nil {
		return err
	}
	data, err := json.MarshalIndent(reg, "", "  ")
	if err != nil {
		return err
	}
	tmp := m.registryPath() + ".tmp"
	if err := os.WriteFile(tmp, data, 0o600); err != nil {
		return err
	}
	return os.Rename(tmp, m.registryPath())
}

// Inspect scans managed + discovered skills and MCP servers and computes base token overhead.
func (m *Manager) Inspect() Snapshot {
	reg := m.loadRegistry()
	disabledSet := make(map[string]bool, len(reg.DisabledSkills))
	for _, s := range reg.DisabledSkills {
		disabledSet[s] = true
	}

	byName := make(map[string]SkillItem)

	// 1. Scan AIO-managed skills in ~/.aio/skills/
	if entries, err := os.ReadDir(m.skillsDir()); err == nil {
		for _, e := range entries {
			if strings.HasPrefix(e.Name(), ".") {
				continue
			}
			full := filepath.Join(m.skillsDir(), e.Name())
			mdPath := filepath.Join(full, "SKILL.md")
			if _, err := os.Stat(mdPath); err != nil {
				continue
			}
			name, desc, metaTok, bodyTok := parseSkillMD(mdPath, e.Name())
			item := SkillItem{
				Name:        name,
				Description: desc,
				SourcePath:  full,
				SkillMDPath: mdPath,
				Managed:     true,
				Enabled:     !disabledSet[e.Name()],
				MetaTokens:  metaTok,
				BodyTokens:  bodyTok,
			}
			for _, ag := range AllSyncAgents {
				linkPath := filepath.Join(m.agentSkillDir(ag), e.Name())
				if tgt, err := os.Readlink(linkPath); err == nil && filepath.Clean(tgt) == filepath.Clean(full) {
					item.SyncedTo = append(item.SyncedTo, ag)
				}
			}
			byName[e.Name()] = item
		}
	}

	// 2. Discover pre-existing unmanaged skills in Agent directories
	for _, ag := range AllSyncAgents {
		dir := m.agentSkillDir(ag)
		entries, err := os.ReadDir(dir)
		if err != nil {
			continue
		}
		for _, e := range entries {
			if strings.HasPrefix(e.Name(), ".") {
				continue
			}
			full := filepath.Join(dir, e.Name())
			if existing, ok := byName[e.Name()]; ok {
				if !slices.Contains(existing.SyncedTo, ag) {
					existing.SyncedTo = append(existing.SyncedTo, ag)
					byName[e.Name()] = existing
				}
				continue
			}
			mdPath := filepath.Join(full, "SKILL.md")
			if _, err := os.Stat(mdPath); err != nil {
				continue
			}
			name, desc, metaTok, bodyTok := parseSkillMD(mdPath, e.Name())
			byName[e.Name()] = SkillItem{
				Name:        name,
				Description: desc,
				SourcePath:  full,
				SkillMDPath: mdPath,
				Managed:     false,
				Enabled:     true,
				SyncedTo:    []string{ag},
				MetaTokens:  metaTok,
				BodyTokens:  bodyTok,
			}
		}
	}

	var skills []SkillItem
	for _, it := range byName {
		skills = append(skills, it)
	}
	sort.Slice(skills, func(i, j int) bool {
		if skills[i].Managed != skills[j].Managed {
			return skills[i].Managed
		}
		return strings.ToLower(skills[i].Name) < strings.ToLower(skills[j].Name)
	})

	mcpServers := m.inspectMCPServers(reg)

	snap := Snapshot{
		Skills:     skills,
		MCPServers: mcpServers,
	}
	for _, sk := range skills {
		if sk.Enabled {
			snap.EnabledSkillCount++
			snap.SkillMetaTokens += sk.MetaTokens
		}
	}
	for _, srv := range snap.MCPServers {
		if srv.Enabled {
			snap.EnabledMCPCount++
			est := srv.EstTokens
			if est <= 0 {
				est = 650 // conservative avg tool schema overhead per active MCP server
			}
			snap.MCPBaseTokens += est
		}
	}
	snap.TotalBaseTokens = snap.SkillMetaTokens + snap.MCPBaseTokens
	return snap
}

// ImportLocalSkill copies a local skill folder (containing SKILL.md) into ~/.aio/skills/ and syncs symlinks.
func (m *Manager) ImportLocalSkill(srcPath string) (string, error) {
	srcPath = strings.TrimSpace(srcPath)
	if strings.HasPrefix(srcPath, "~/") {
		srcPath = filepath.Join(m.userHome, srcPath[2:])
	}
	abs, err := filepath.Abs(srcPath)
	if err != nil {
		return "", err
	}
	fi, err := os.Stat(abs)
	if err != nil {
		return "", fmt.Errorf("路径不存在: %w", err)
	}
	if !fi.IsDir() {
		if filepath.Base(abs) == "SKILL.md" {
			abs = filepath.Dir(abs)
		} else {
			return "", errors.New("请提供包含 SKILL.md 的目录或 SKILL.md 文件路径")
		}
	}
	if _, err := os.Stat(filepath.Join(abs, "SKILL.md")); err != nil {
		return "", errors.New("该目录下未找到 SKILL.md")
	}
	name := sanitizeName(filepath.Base(abs))
	if name == "" {
		return "", errors.New("无法解析 Skill 名称")
	}
	dst := filepath.Join(m.skillsDir(), name)
	if filepath.Clean(abs) != filepath.Clean(dst) {
		if err := os.RemoveAll(dst); err != nil {
			return "", err
		}
		if err := copyDir(abs, dst); err != nil {
			return "", err
		}
	}
	if err := m.SyncSkills(); err != nil {
		return name, err
	}
	return name, nil
}

// ImportGitHubSkill clones a GitHub repository (shallow depth=1) and imports all SKILL.md folders found inside.
func (m *Manager) ImportGitHubSkill(ctx context.Context, repoURL string) ([]string, error) {
	repoURL = strings.TrimSpace(repoURL)
	if repoURL == "" {
		return nil, errors.New("GitHub URL 不能为空")
	}
	// Support shorthand `owner/repo`
	if !strings.Contains(repoURL, "://") && !strings.HasPrefix(repoURL, "git@") && strings.Count(repoURL, "/") == 1 {
		repoURL = "https://github.com/" + repoURL + ".git"
	}
	tmpDir, err := os.MkdirTemp("", "aio-skill-import-*")
	if err != nil {
		return nil, err
	}
	defer os.RemoveAll(tmpDir)

	cctx, cancel := context.WithTimeout(ctx, 45*time.Second)
	defer cancel()
	cmd := exec.CommandContext(cctx, "git", "clone", "--depth", "1", repoURL, tmpDir)
	if out, err := cmd.CombinedOutput(); err != nil {
		return nil, fmt.Errorf("git clone 失败: %s", strings.TrimSpace(string(out)))
	}

	var imported []string
	err = filepath.WalkDir(tmpDir, func(p string, d os.DirEntry, walkErr error) error {
		if walkErr != nil {
			return nil
		}
		if d.IsDir() && d.Name() == ".git" {
			return filepath.SkipDir
		}
		if !d.IsDir() && d.Name() == "SKILL.md" {
			dir := filepath.Dir(p)
			name := sanitizeName(filepath.Base(dir))
			if dir == tmpDir {
				// Root SKILL.md -> derive name from repo URL
				base := strings.TrimSuffix(filepath.Base(strings.TrimRight(repoURL, "/")), ".git")
				name = sanitizeName(base)
			}
			if name == "" {
				name = "imported-skill"
			}
			dst := filepath.Join(m.skillsDir(), name)
			_ = os.RemoveAll(dst)
			if cErr := copyDir(dir, dst); cErr == nil {
				imported = append(imported, name)
			}
		}
		return nil
	})
	if err != nil {
		return nil, err
	}
	if len(imported) == 0 {
		return nil, errors.New("仓库中未找到任何 SKILL.md 文件")
	}
	if err := m.SyncSkills(); err != nil {
		return imported, err
	}
	return imported, nil
}

func (m *Manager) managedSkill(dirName string) bool {
	if dirName == "" || strings.HasPrefix(dirName, ".") || filepath.Base(dirName) != dirName || !filepath.IsLocal(dirName) {
		return false
	}
	info, err := os.Stat(filepath.Join(m.skillsDir(), dirName, "SKILL.md"))
	return err == nil && info.Mode().IsRegular()
}

// ToggleSkill enables or disables a managed skill and resyncs symlinks across all Agent CLIs.
func (m *Manager) ToggleSkill(dirName string) (bool, error) {
	if !m.managedSkill(dirName) {
		return false, errors.New("未找到 AIO 管理的技能")
	}
	reg := m.loadRegistry()
	idx := slices.Index(reg.DisabledSkills, dirName)
	enabled := false
	if idx >= 0 {
		reg.DisabledSkills = slices.Delete(reg.DisabledSkills, idx, idx+1)
		enabled = true
	} else {
		reg.DisabledSkills = append(reg.DisabledSkills, dirName)
		enabled = false
	}
	if err := m.saveRegistry(reg); err != nil {
		return false, err
	}
	return enabled, m.SyncSkills()
}

// RemoveSkill deletes an AIO-managed skill and removes its symlinks across Agent CLIs.
func (m *Manager) RemoveSkill(dirName string) error {
	if !m.managedSkill(dirName) {
		return errors.New("未找到 AIO 管理的技能")
	}
	target := filepath.Join(m.skillsDir(), dirName)
	if err := os.RemoveAll(target); err != nil {
		return err
	}
	reg := m.loadRegistry()
	reg.DisabledSkills = slices.DeleteFunc(reg.DisabledSkills, func(s string) bool { return s == dirName })
	_ = m.saveRegistry(reg)
	return m.SyncSkills()
}

// SyncSkills reconciles symlinks from ~/.aio/skills/* into every supported Agent CLI skills directory.
// It NEVER modifies or deletes directories/symlinks not pointing into ~/.aio/skills/.
func (m *Manager) SyncSkills() error {
	reg := m.loadRegistry()
	disabled := make(map[string]bool, len(reg.DisabledSkills))
	for _, s := range reg.DisabledSkills {
		disabled[s] = true
	}

	managedRoot := filepath.Clean(m.skillsDir())
	want := make(map[string]string) // dirName -> sourcePath
	if entries, err := os.ReadDir(managedRoot); err == nil {
		for _, e := range entries {
			if strings.HasPrefix(e.Name(), ".") || disabled[e.Name()] {
				continue
			}
			src := filepath.Join(managedRoot, e.Name())
			if _, err := os.Stat(filepath.Join(src, "SKILL.md")); err == nil {
				want[e.Name()] = src
			}
		}
	}

	for _, ag := range AllSyncAgents {
		agDir := m.agentSkillDir(ag)
		if agDir == "" {
			continue
		}
		if len(want) > 0 {
			_ = os.MkdirAll(agDir, 0o755)
		}
		// Clean stale/disabled symlinks that belong to ~/.aio/skills/
		if existing, err := os.ReadDir(agDir); err == nil {
			for _, e := range existing {
				linkPath := filepath.Join(agDir, e.Name())
				tgt, err := os.Readlink(linkPath)
				if err != nil {
					continue // not a symlink -> never touch user's own directory
				}
				if strings.HasPrefix(filepath.Clean(tgt), managedRoot+string(os.PathSeparator)) {
					if _, ok := want[e.Name()]; !ok {
						_ = os.Remove(linkPath)
					}
				}
			}
		}
		// Ensure active symlinks exist
		for name, src := range want {
			linkPath := filepath.Join(agDir, name)
			if fi, err := os.Lstat(linkPath); err == nil {
				if fi.Mode()&os.ModeSymlink != 0 {
					if tgt, rErr := os.Readlink(linkPath); rErr == nil && filepath.Clean(tgt) == filepath.Clean(src) {
						continue
					}
					if tgt, rErr := os.Readlink(linkPath); rErr == nil && strings.HasPrefix(filepath.Clean(tgt), managedRoot+string(os.PathSeparator)) {
						_ = os.Remove(linkPath)
					} else {
						continue // symlink owned by something else
					}
				} else {
					continue // real dir/file owned by user
				}
			}
			_ = os.Symlink(src, linkPath)
		}
	}
	return nil
}

// --- MCP Server Registry, Harness Discovery & Multi-Agent Dialect Sync ---

type discoveredMCP struct {
	server  MCPServer
	agent   string
	path    string
	enabled bool
}

// inspectMCPServers merges AIO-managed MCP entries with live MCP entries discovered
// across all supported Harness config files.
func (m *Manager) inspectMCPServers(reg registryFile) []MCPServer {
	native := m.discoverAllNativeMCP()

	activeByName := make(map[string][]string)
	presentByName := make(map[string][]string)
	nativeByName := make(map[string][]discoveredMCP)
	for _, d := range native {
		nativeByName[d.server.Name] = append(nativeByName[d.server.Name], d)
		if !slices.Contains(presentByName[d.server.Name], d.agent) {
			presentByName[d.server.Name] = append(presentByName[d.server.Name], d.agent)
		}
		if d.enabled && !slices.Contains(activeByName[d.server.Name], d.agent) {
			activeByName[d.server.Name] = append(activeByName[d.server.Name], d.agent)
		}
	}

	seen := make(map[string]bool, len(reg.MCPServers))
	out := make([]MCPServer, 0, len(reg.MCPServers)+len(nativeByName))

	for _, srv := range reg.MCPServers {
		item := cloneMCPServer(srv)
		item.Managed = true
		item.Source = m.registryPath()
		item.SyncedTo = sortAgentOrder(activeByName[item.Name])
		seen[item.Name] = true
		out = append(out, item)
	}

	for name, entries := range nativeByName {
		if seen[name] || len(entries) == 0 {
			continue
		}
		base := cloneMCPServer(entries[0].server)
		base.Managed = false
		base.Agents = sortAgentOrder(presentByName[name])
		base.SyncedTo = sortAgentOrder(activeByName[name])
		base.Enabled = len(base.SyncedTo) > 0
		base.Source = entries[0].path
		out = append(out, base)
	}

	sort.Slice(out, func(i, j int) bool {
		if out[i].Managed != out[j].Managed {
			return out[i].Managed
		}
		return strings.ToLower(out[i].Name) < strings.ToLower(out[j].Name)
	})
	return out
}

func cloneMCPServer(s MCPServer) MCPServer {
	out := s
	out.Args = slices.Clone(s.Args)
	out.Agents = slices.Clone(s.Agents)
	out.SyncedTo = slices.Clone(s.SyncedTo)
	if len(s.Env) > 0 {
		out.Env = make(map[string]string, len(s.Env))
		for k, v := range s.Env {
			out.Env[k] = v
		}
	}
	if len(s.Headers) > 0 {
		out.Headers = make(map[string]string, len(s.Headers))
		for k, v := range s.Headers {
			out.Headers[k] = v
		}
	}
	return out
}

func sortAgentOrder(agents []string) []string {
	if len(agents) == 0 {
		return nil
	}
	order := make(map[string]int, len(AllMCPAgents))
	for i, a := range AllMCPAgents {
		order[a] = i
	}
	out := slices.Clone(agents)
	sort.Slice(out, func(i, j int) bool {
		oi, oki := order[out[i]]
		oj, okj := order[out[j]]
		if oki && okj {
			return oi < oj
		}
		if oki != okj {
			return oki
		}
		return out[i] < out[j]
	})
	return out
}

func validateMCPName(raw string) (string, error) {
	name := strings.TrimSpace(raw)
	if name == "" {
		return "", errors.New("MCP 服务名称不能为空")
	}
	for _, r := range name {
		if unicode.IsSpace(r) || unicode.IsControl(r) || strings.ContainsRune(`/\"'[]`, r) {
			return "", errors.New("MCP 服务名称不能包含空白、引号、方括号或路径分隔符")
		}
	}
	return name, nil
}

func normalizeMCPAgents(agents []string) []string {
	if len(agents) == 0 {
		return nil
	}
	var out []string
	for _, a := range agents {
		a = strings.TrimSpace(strings.ToLower(a))
		if slices.Contains(AllMCPAgents, a) && !slices.Contains(out, a) {
			out = append(out, a)
		}
	}
	return sortAgentOrder(out)
}

func normalizeMCPServerForStore(srv MCPServer) (MCPServer, error) {
	name, err := validateMCPName(srv.Name)
	if err != nil {
		return MCPServer{}, err
	}
	srv.Name = name
	srv.Transport = strings.TrimSpace(strings.ToLower(srv.Transport))
	srv.Command = strings.TrimSpace(srv.Command)
	srv.URL = strings.TrimSpace(srv.URL)
	if srv.Transport == "" {
		if srv.URL != "" {
			srv.Transport = "http"
		} else {
			srv.Transport = "stdio"
		}
	}
	switch srv.Transport {
	case "stdio":
		if srv.Command == "" {
			return MCPServer{}, errors.New("stdio MCP 需要填写启动命令（如 npx / uvx / node）")
		}
		srv.URL = ""
		srv.Headers = nil
	case "http", "sse":
		if srv.URL == "" {
			return MCPServer{}, errors.New("HTTP/SSE MCP 需要填写服务 URL")
		}
		srv.Command = ""
		srv.Args = nil
		srv.Env = nil
	default:
		return MCPServer{}, fmt.Errorf("不支持的传输方式: %s", srv.Transport)
	}
	var cleanArgs []string
	for _, a := range srv.Args {
		if strings.TrimSpace(a) != "" {
			cleanArgs = append(cleanArgs, a)
		}
	}
	srv.Args = cleanArgs
	srv.Env = cleanStringMap(srv.Env)
	srv.Headers = cleanStringMap(srv.Headers)
	srv.Agents = normalizeMCPAgents(srv.Agents)
	// Strip runtime-only inspection fields before persistence.
	srv.Managed = false
	srv.SyncedTo = nil
	srv.Source = ""
	return srv, nil
}

func cleanStringMap(in map[string]string) map[string]string {
	if len(in) == 0 {
		return nil
	}
	out := make(map[string]string, len(in))
	for k, v := range in {
		k = strings.TrimSpace(k)
		if k != "" {
			out[k] = v
		}
	}
	if len(out) == 0 {
		return nil
	}
	return out
}

// UpsertMCP adds or updates an MCP server (including adopting an existing native Harness MCP)
// in ~/.aio/extensions.json and syncs all selected Agent CLI configs.
func (m *Manager) UpsertMCP(srv MCPServer) error {
	clean, err := normalizeMCPServerForStore(srv)
	if err != nil {
		return err
	}

	reg := m.loadRegistry()
	replaced := false
	for i := range reg.MCPServers {
		if reg.MCPServers[i].Name == clean.Name {
			reg.MCPServers[i] = clean
			replaced = true
			break
		}
	}
	if !replaced {
		reg.MCPServers = append(reg.MCPServers, clean)
	}
	if !slices.Contains(reg.ManagedMCP, clean.Name) {
		reg.ManagedMCP = append(reg.ManagedMCP, clean.Name)
	}
	if err := m.saveRegistry(reg); err != nil {
		return err
	}
	return m.SyncMCP()
}

// ToggleMCP flips enabled state for a managed or native Harness MCP server and syncs configs.
// When toggling a native Harness MCP for the first time, it is adopted into ~/.aio/extensions.json
// so its full configuration is preserved when disabled and restored cleanly when re-enabled.
func (m *Manager) ToggleMCP(name string) (bool, error) {
	name = strings.TrimSpace(name)
	if name == "" {
		return false, errors.New("MCP 服务名称不能为空")
	}

	reg := m.loadRegistry()
	for i := range reg.MCPServers {
		if reg.MCPServers[i].Name == name {
			reg.MCPServers[i].Enabled = !reg.MCPServers[i].Enabled
			enabled := reg.MCPServers[i].Enabled
			if !slices.Contains(reg.ManagedMCP, name) {
				reg.ManagedMCP = append(reg.ManagedMCP, name)
			}
			if err := m.saveRegistry(reg); err != nil {
				return false, err
			}
			return enabled, m.SyncMCP()
		}
	}

	// Not yet in AIO registry: look up in native Harness configs and adopt it.
	discovered, ok := m.findNativeMCP(name)
	if !ok {
		return false, fmt.Errorf("未找到 MCP 服务: %s", name)
	}
	adopted := cloneMCPServer(discovered)
	adopted.Enabled = !discovered.Enabled
	adopted.Managed = false
	adopted.SyncedTo = nil
	adopted.Source = ""
	reg.MCPServers = append(reg.MCPServers, adopted)
	if !slices.Contains(reg.ManagedMCP, name) {
		reg.ManagedMCP = append(reg.ManagedMCP, name)
	}
	if err := m.saveRegistry(reg); err != nil {
		return false, err
	}
	return adopted.Enabled, m.SyncMCP()
}

// RemoveMCP removes an AIO-managed or native Harness MCP server from registry and all Harness configs.
func (m *Manager) RemoveMCP(name string) error {
	name = strings.TrimSpace(name)
	if name == "" {
		return errors.New("MCP 服务名称不能为空")
	}

	reg := m.loadRegistry()
	before := len(reg.MCPServers)
	reg.MCPServers = slices.DeleteFunc(reg.MCPServers, func(s MCPServer) bool { return s.Name == name })
	inRegistry := len(reg.MCPServers) != before
	_, inNative := m.findNativeMCP(name)
	if !inRegistry && !inNative {
		return fmt.Errorf("未找到 MCP 服务: %s", name)
	}

	// Keep the name in ManagedMCP until SyncMCP succeeds, then prune it so future
	// manually-added native servers with the same name are not accidentally wiped.
	if err := m.syncMCPWithExtraCleanup(reg, []string{name}); err != nil {
		return err
	}
	reg.ManagedMCP = slices.DeleteFunc(reg.ManagedMCP, func(s string) bool { return s == name })
	return m.saveRegistry(reg)
}

func (m *Manager) findNativeMCP(name string) (MCPServer, bool) {
	all := m.inspectMCPServers(registryFile{})
	for _, s := range all {
		if s.Name == name {
			return s, true
		}
	}
	return MCPServer{}, false
}

// TestMCP checks whether a stdio command exists in PATH or an HTTP/SSE URL responds.
func (m *Manager) TestMCP(ctx context.Context, srv MCPServer) MCPHealthResult {
	start := time.Now()
	transport := strings.TrimSpace(strings.ToLower(srv.Transport))
	if transport == "" {
		if strings.TrimSpace(srv.URL) != "" {
			transport = "http"
		} else {
			transport = "stdio"
		}
	}
	if transport == "http" || transport == "sse" {
		cctx, cancel := context.WithTimeout(ctx, 5*time.Second)
		defer cancel()
		req, err := http.NewRequestWithContext(cctx, http.MethodGet, strings.TrimSpace(srv.URL), nil)
		if err != nil {
			return MCPHealthResult{OK: false, Detail: err.Error()}
		}
		for k, v := range srv.Headers {
			req.Header.Set(k, v)
		}
		resp, err := http.DefaultClient.Do(req)
		ms := time.Since(start).Milliseconds()
		if err != nil {
			return MCPHealthResult{OK: false, Detail: err.Error(), LatencyMs: ms}
		}
		_ = resp.Body.Close()
		return MCPHealthResult{OK: true, Detail: fmt.Sprintf("HTTP %d (%dms)", resp.StatusCode, ms), LatencyMs: ms}
	}
	cmd := strings.TrimSpace(srv.Command)
	if cmd == "" {
		return MCPHealthResult{OK: false, Detail: "未填写启动命令"}
	}
	p, err := exec.LookPath(cmd)
	ms := time.Since(start).Milliseconds()
	if err != nil {
		return MCPHealthResult{OK: false, Detail: fmt.Sprintf("未在 PATH 中找到命令 %q", cmd), LatencyMs: ms}
	}
	return MCPHealthResult{OK: true, Detail: fmt.Sprintf("命令就绪: %s", p), LatencyMs: ms}
}

type mcpTarget struct {
	agent      string
	path       string
	legacyOnly bool // read & clean managed entries if present, never write new entries
}

func (m *Manager) jsonMCPTargets() []mcpTarget {
	return []mcpTarget{
		{agent: "agy", path: filepath.Join(m.userHome, ".gemini", "config", "mcp_config.json")},
		{agent: "agy", path: filepath.Join(m.userHome, ".gemini", "antigravity-cli", "mcp_config.json"), legacyOnly: true},
		{agent: "claude", path: filepath.Join(m.userHome, ".claude.json")},
		{agent: "cursor", path: filepath.Join(m.userHome, ".cursor", "mcp.json")},
	}
}

func (m *Manager) codexConfigPath() string {
	return filepath.Join(m.userHome, ".codex", "config.toml")
}

func (m *Manager) discoverAllNativeMCP() []discoveredMCP {
	var out []discoveredMCP
	// Order follows harness priority: agy -> codex -> claude -> cursor.
	for _, jt := range m.jsonMCPTargets() {
		if jt.agent != "agy" {
			continue
		}
		out = append(out, readJSONMCPFile(jt.agent, jt.path)...)
	}
	out = append(out, readCodexTOMLMCP(m.codexConfigPath())...)
	for _, jt := range m.jsonMCPTargets() {
		if jt.agent == "agy" {
			continue
		}
		out = append(out, readJSONMCPFile(jt.agent, jt.path)...)
	}
	return out
}

func readJSONMCPFile(agent, path string) []discoveredMCP {
	data, err := os.ReadFile(path)
	if err != nil || len(bytesTrimSpace(data)) == 0 {
		return nil
	}
	var root map[string]any
	if err := json.Unmarshal(data, &root); err != nil {
		return nil
	}
	rawMap, ok := root["mcpServers"].(map[string]any)
	if !ok || len(rawMap) == 0 {
		return nil
	}
	names := make([]string, 0, len(rawMap))
	for name := range rawMap {
		names = append(names, name)
	}
	sort.Strings(names)

	var out []discoveredMCP
	for _, name := range names {
		cfg, ok := rawMap[name].(map[string]any)
		if !ok {
			continue
		}
		srv := MCPServer{
			Name:    name,
			Command: asString(cfg["command"]),
			Args:    asStringSlice(cfg["args"]),
			URL:     firstNonEmpty(asString(cfg["url"]), asString(cfg["serverUrl"])),
			Env:     asStringMap(cfg["env"]),
			Headers: asStringMap(cfg["headers"]),
		}
		t := strings.ToLower(strings.TrimSpace(asString(cfg["type"])))
		switch t {
		case "http", "sse", "stdio":
			srv.Transport = t
		default:
			if srv.URL != "" {
				srv.Transport = "http"
			} else {
				srv.Transport = "stdio"
			}
		}
		enabled := true
		if disabled, ok := cfg["disabled"].(bool); ok && disabled {
			enabled = false
		}
		if en, ok := cfg["enabled"].(bool); ok && !en {
			enabled = false
		}
		srv.Enabled = enabled
		out = append(out, discoveredMCP{
			server:  srv,
			agent:   agent,
			path:    path,
			enabled: enabled,
		})
	}
	return out
}

func readCodexTOMLMCP(path string) []discoveredMCP {
	data, err := os.ReadFile(path)
	if err != nil || len(bytesTrimSpace(data)) == 0 {
		return nil
	}
	var doc struct {
		Servers map[string]struct {
			Command     string            `toml:"command"`
			Args        []string          `toml:"args"`
			Env         map[string]string `toml:"env"`
			URL         string            `toml:"url"`
			HTTPHeaders map[string]string `toml:"http_headers"`
			Headers     map[string]string `toml:"headers"`
			Enabled     *bool             `toml:"enabled"`
		} `toml:"mcp_servers"`
	}
	if _, err := toml.Decode(string(data), &doc); err != nil || len(doc.Servers) == 0 {
		return nil
	}
	names := make([]string, 0, len(doc.Servers))
	for name := range doc.Servers {
		names = append(names, name)
	}
	sort.Strings(names)

	var out []discoveredMCP
	for _, name := range names {
		cfg := doc.Servers[name]
		headers := cfg.HTTPHeaders
		if len(headers) == 0 {
			headers = cfg.Headers
		}
		transport := "stdio"
		if strings.TrimSpace(cfg.URL) != "" {
			transport = "http"
		}
		enabled := true
		if cfg.Enabled != nil {
			enabled = *cfg.Enabled
		}
		srv := MCPServer{
			Name:      name,
			Transport: transport,
			Command:   cfg.Command,
			Args:      slices.Clone(cfg.Args),
			URL:       cfg.URL,
			Env:       cleanStringMap(cfg.Env),
			Headers:   cleanStringMap(headers),
			Enabled:   enabled,
		}
		out = append(out, discoveredMCP{
			server:  srv,
			agent:   "codex",
			path:    path,
			enabled: enabled,
		})
	}
	return out
}

func asString(v any) string {
	if s, ok := v.(string); ok {
		return s
	}
	return ""
}

func asStringSlice(v any) []string {
	arr, ok := v.([]any)
	if !ok || len(arr) == 0 {
		return nil
	}
	out := make([]string, 0, len(arr))
	for _, item := range arr {
		if s, ok := item.(string); ok {
			out = append(out, s)
		}
	}
	return out
}

func asStringMap(v any) map[string]string {
	m, ok := v.(map[string]any)
	if !ok || len(m) == 0 {
		return nil
	}
	out := make(map[string]string, len(m))
	for k, val := range m {
		if s, ok := val.(string); ok {
			out[k] = s
		}
	}
	if len(out) == 0 {
		return nil
	}
	return out
}

func firstNonEmpty(vals ...string) string {
	for _, v := range vals {
		if strings.TrimSpace(v) != "" {
			return v
		}
	}
	return ""
}

// SyncMCP pushes all enabled AIO-managed MCP servers into Antigravity, Claude, Cursor (JSON)
// and Codex (TOML delimited block), preserving every unmanaged user setting.
func (m *Manager) SyncMCP() error {
	return m.syncMCPWithExtraCleanup(m.loadRegistry(), nil)
}

func (m *Manager) syncMCPWithExtraCleanup(reg registryFile, extraCleanup []string) error {
	managed := slices.Clone(reg.ManagedMCP)
	for _, s := range reg.MCPServers {
		if !slices.Contains(managed, s.Name) {
			managed = append(managed, s.Name)
		}
	}
	for _, n := range extraCleanup {
		if !slices.Contains(managed, n) {
			managed = append(managed, n)
		}
	}

	serversFor := func(agent string) []MCPServer {
		var out []MCPServer
		for _, s := range reg.MCPServers {
			if !s.Enabled {
				continue
			}
			if len(s.Agents) == 0 || slices.Contains(s.Agents, agent) {
				out = append(out, s)
			}
		}
		return out
	}

	// JSON-based harnesses (Antigravity ~/.gemini/config/mcp_config.json, Claude ~/.claude.json, Cursor ~/.cursor/mcp.json)
	for _, jt := range m.jsonMCPTargets() {
		var srvs []MCPServer
		if !jt.legacyOnly {
			srvs = serversFor(jt.agent)
		}
		if _, err := os.Stat(jt.path); os.IsNotExist(err) && len(srvs) == 0 {
			continue
		}
		if err := syncJSONMCPFile(jt.agent, jt.path, managed, srvs); err != nil {
			return err
		}
	}

	// Codex TOML (~/.codex/config.toml)
	codexPath := m.codexConfigPath()
	codexSrvs := serversFor("codex")
	if _, err := os.Stat(codexPath); err == nil || len(codexSrvs) > 0 {
		if err := syncCodexTOMLMCP(codexPath, managed, codexSrvs); err != nil {
			return err
		}
	}
	return nil
}

func syncJSONMCPFile(agent, path string, managedNames []string, active []MCPServer) error {
	root := make(map[string]any)
	existed := false
	if data, err := os.ReadFile(path); err == nil {
		existed = true
		if len(bytesTrimSpace(data)) > 0 {
			if err := json.Unmarshal(data, &root); err != nil {
				return fmt.Errorf("解析 %s 失败: %w", path, err)
			}
		}
	} else if !os.IsNotExist(err) {
		return fmt.Errorf("读取 %s 失败: %w", path, err)
	}

	mcpMap, ok := root["mcpServers"].(map[string]any)
	if !ok || mcpMap == nil {
		mcpMap = make(map[string]any)
	}

	removedAny := false
	for _, mn := range managedNames {
		if _, exists := mcpMap[mn]; exists {
			delete(mcpMap, mn)
			removedAny = true
		}
	}
	// Avoid rewriting unrelated large JSON files (like ~/.claude.json) when nothing changed.
	if existed && !removedAny && len(active) == 0 {
		return nil
	}

	for _, s := range active {
		entry := make(map[string]any)
		if s.Transport == "http" || s.Transport == "sse" {
			if agent != "agy" || s.Transport == "sse" {
				entry["type"] = s.Transport
			}
			entry["url"] = s.URL
			if len(s.Headers) > 0 {
				entry["headers"] = s.Headers
			}
		} else {
			entry["command"] = s.Command
			if len(s.Args) > 0 {
				entry["args"] = s.Args
			}
			if len(s.Env) > 0 {
				entry["env"] = s.Env
			}
		}
		mcpMap[s.Name] = entry
	}
	root["mcpServers"] = mcpMap

	if err := os.MkdirAll(filepath.Dir(path), 0o755); err != nil {
		return err
	}
	out, err := json.MarshalIndent(root, "", "  ")
	if err != nil {
		return err
	}
	tmp := path + ".aio.tmp"
	if err := os.WriteFile(tmp, append(out, '\n'), 0o600); err != nil {
		return err
	}
	return os.Rename(tmp, path)
}

const (
	codexMCPBegin = "# >>> aio-mcp-managed >>>"
	codexMCPEnd   = "# <<< aio-mcp-managed <<<"
)

func syncCodexTOMLMCP(path string, managedNames []string, active []MCPServer) error {
	orig := ""
	existed := false
	if data, err := os.ReadFile(path); err == nil {
		orig = string(data)
		existed = true
	} else if !os.IsNotExist(err) {
		return fmt.Errorf("读取 %s 失败: %w", path, err)
	}

	// 1. Strip previous managed block if present.
	cleaned := orig
	hadManagedBlock := false
	if sIdx := strings.Index(cleaned, codexMCPBegin); sIdx >= 0 {
		if eIdx := strings.Index(cleaned[sIdx:], codexMCPEnd); eIdx >= 0 {
			hadManagedBlock = true
			endPos := sIdx + eIdx + len(codexMCPEnd)
			for endPos < len(cleaned) && (cleaned[endPos] == '\n' || cleaned[endPos] == '\r') {
				endPos++
			}
			cleaned = strings.TrimRight(cleaned[:sIdx], "\n") + "\n" + cleaned[endPos:]
		}
	}

	// 2. Also strip any native [mcp_servers.<name>] tables (and their subtables) for managed/removed names
	// so adopting, disabling, or deleting a pre-existing Codex MCP never leaves stale duplicates.
	cleaned, strippedNative := stripCodexMCPTables(cleaned, managedNames)
	if existed && !hadManagedBlock && !strippedNative && len(active) == 0 {
		return nil
	}
	cleaned = strings.TrimRight(cleaned, "\n")

	var block strings.Builder
	if len(active) > 0 {
		if cleaned != "" {
			block.WriteString("\n\n")
		}
		block.WriteString(codexMCPBegin + "\n")
		for _, s := range active {
			block.WriteString(fmt.Sprintf("[mcp_servers.%q]\n", s.Name))
			if s.Transport == "http" || s.Transport == "sse" {
				block.WriteString(fmt.Sprintf("url = %q\n", s.URL))
				if len(s.Headers) > 0 {
					block.WriteString("http_headers = { " + formatTOMLInlineTable(s.Headers) + " }\n")
				}
			} else {
				block.WriteString(fmt.Sprintf("command = %q\n", s.Command))
				if len(s.Args) > 0 {
					var qa []string
					for _, a := range s.Args {
						qa = append(qa, fmt.Sprintf("%q", a))
					}
					block.WriteString("args = [" + strings.Join(qa, ", ") + "]\n")
				}
				if len(s.Env) > 0 {
					block.WriteString("env = { " + formatTOMLInlineTable(s.Env) + " }\n")
				}
			}
		}
		block.WriteString(codexMCPEnd + "\n")
	} else if cleaned != "" {
		block.WriteString("\n")
	}

	if err := os.MkdirAll(filepath.Dir(path), 0o755); err != nil {
		return err
	}
	tmp := path + ".aio.tmp"
	if err := os.WriteFile(tmp, []byte(cleaned+block.String()), 0o600); err != nil {
		return err
	}
	return os.Rename(tmp, path)
}

func formatTOMLInlineTable(m map[string]string) string {
	keys := make([]string, 0, len(m))
	for k := range m {
		keys = append(keys, k)
	}
	sort.Strings(keys)
	kv := make([]string, 0, len(keys))
	for _, k := range keys {
		kv = append(kv, fmt.Sprintf("%s = %q", formatTOMLKey(k), m[k]))
	}
	return strings.Join(kv, ", ")
}

func formatTOMLKey(k string) string {
	if k == "" {
		return `""`
	}
	for _, r := range k {
		if !((r >= 'a' && r <= 'z') || (r >= 'A' && r <= 'Z') || (r >= '0' && r <= '9') || r == '-' || r == '_') {
			return fmt.Sprintf("%q", k)
		}
	}
	return k
}

func stripCodexMCPTables(content string, targetNames []string) (string, bool) {
	if len(targetNames) == 0 || content == "" {
		return content, false
	}
	targets := make(map[string]bool, len(targetNames))
	for _, n := range targetNames {
		targets[n] = true
	}

	lines := strings.Split(content, "\n")
	out := make([]string, 0, len(lines))
	skipping := false
	stripped := false

	for _, line := range lines {
		if isTOMLTableHeader(line) {
			if name, ok := parseCodexMCPHeaderName(line); ok && targets[name] {
				skipping = true
				stripped = true
				continue
			}
			skipping = false
		}
		if skipping {
			continue
		}
		out = append(out, line)
	}
	if !stripped {
		return content, false
	}
	return strings.Join(out, "\n"), true
}

func isTOMLTableHeader(line string) bool {
	trimmed := strings.TrimSpace(line)
	return strings.HasPrefix(trimmed, "[")
}

// parseCodexMCPHeaderName extracts <name> from [mcp_servers.<name>] or [mcp_servers.<name>.<subtable>].
func parseCodexMCPHeaderName(line string) (string, bool) {
	s := strings.TrimSpace(line)
	if !strings.HasPrefix(s, "[") || strings.HasPrefix(s, "[[") {
		return "", false
	}
	// Strip trailing comment outside quotes.
	inSingle, inDouble, escaped := false, false, false
	endBracket := -1
	for i := 1; i < len(s); i++ {
		c := s[i]
		if escaped {
			escaped = false
			continue
		}
		if inDouble {
			if c == '\\' {
				escaped = true
			} else if c == '"' {
				inDouble = false
			}
			continue
		}
		if inSingle {
			if c == '\'' {
				inSingle = false
			}
			continue
		}
		switch c {
		case '"':
			inDouble = true
		case '\'':
			inSingle = true
		case ']':
			endBracket = i
		case '#':
			goto doneScan
		}
		if endBracket >= 0 {
			break
		}
	}
doneScan:
	if endBracket < 0 {
		return "", false
	}
	inner := strings.TrimSpace(s[1:endBracket])
	if !strings.HasPrefix(inner, "mcp_servers.") {
		return "", false
	}
	rest := strings.TrimSpace(strings.TrimPrefix(inner, "mcp_servers."))
	if rest == "" {
		return "", false
	}
	if strings.HasPrefix(rest, `"`) {
		// Find closing quote for double-quoted TOML key.
		esc := false
		for i := 1; i < len(rest); i++ {
			if esc {
				esc = false
				continue
			}
			if rest[i] == '\\' {
				esc = true
				continue
			}
			if rest[i] == '"' {
				unquoted, err := strconv.Unquote(rest[:i+1])
				if err != nil {
					return "", false
				}
				return unquoted, true
			}
		}
		return "", false
	}
	if strings.HasPrefix(rest, `'`) {
		idx := strings.IndexByte(rest[1:], '\'')
		if idx < 0 {
			return "", false
		}
		return rest[1 : 1+idx], true
	}
	if dot := strings.IndexByte(rest, '.'); dot >= 0 {
		return strings.TrimSpace(rest[:dot]), true
	}
	return rest, true
}

// --- Helpers ---

func parseSkillMD(path, fallbackName string) (name, desc string, metaTokens, bodyTokens int) {
	name = fallbackName
	raw, err := os.ReadFile(path)
	if err != nil {
		return name, "", 20, 0
	}
	text := string(raw)
	bodyTokens = estimateTokens(text)

	if strings.HasPrefix(text, "---\n") || strings.HasPrefix(text, "---\r\n") {
		rest := text[4:]
		if end := strings.Index(rest, "\n---"); end >= 0 {
			fm := rest[:end]
			for _, line := range strings.Split(fm, "\n") {
				line = strings.TrimSpace(line)
				if strings.HasPrefix(line, "name:") {
					if v := strings.Trim(strings.TrimSpace(line[5:]), `"'`); v != "" {
						name = v
					}
				} else if strings.HasPrefix(line, "description:") {
					if v := strings.Trim(strings.TrimSpace(line[12:]), `"'`); v != "" {
						desc = v
					}
				}
			}
		}
	}
	if desc == "" {
		for _, line := range strings.Split(text, "\n") {
			l := strings.TrimSpace(strings.TrimLeft(line, "#"))
			if l != "" && l != "---" {
				desc = l
				break
			}
		}
	}
	metaTokens = max(15, estimateTokens(name+" "+desc)+10)
	return name, desc, metaTokens, bodyTokens
}

// estimateTokens roughly approximates LLM token count (~4 ASCII chars or ~1.5 CJK runes per token).
func estimateTokens(s string) int {
	if s == "" {
		return 0
	}
	asciiChars := 0
	nonASCII := 0
	for _, r := range s {
		if r < utf8.RuneSelf {
			asciiChars++
		} else {
			nonASCII++
		}
	}
	return (asciiChars+3)/4 + (nonASCII*2+2)/3
}

func sanitizeName(s string) string {
	s = strings.TrimSpace(strings.ToLower(s))
	var b strings.Builder
	for _, r := range s {
		if (r >= 'a' && r <= 'z') || (r >= '0' && r <= '9') || r == '-' || r == '_' {
			b.WriteRune(r)
		} else if r == ' ' || r == '.' {
			b.WriteByte('-')
		}
	}
	return strings.Trim(b.String(), "-_")
}

func bytesTrimSpace(b []byte) []byte {
	return []byte(strings.TrimSpace(string(b)))
}

func copyDir(src, dst string) error {
	return filepath.WalkDir(src, func(p string, d os.DirEntry, err error) error {
		if err != nil {
			return err
		}
		if d.IsDir() && d.Name() == ".git" {
			return filepath.SkipDir
		}
		rel, err := filepath.Rel(src, p)
		if err != nil {
			return err
		}
		target := filepath.Join(dst, rel)
		if d.IsDir() {
			return os.MkdirAll(target, 0o755)
		}
		if err := os.MkdirAll(filepath.Dir(target), 0o755); err != nil {
			return err
		}
		in, err := os.Open(p)
		if err != nil {
			return err
		}
		defer in.Close()
		out, err := os.Create(target)
		if err != nil {
			return err
		}
		defer out.Close()
		_, err = io.Copy(out, in)
		return err
	})
}
