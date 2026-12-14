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
	"strings"
	"time"
	"unicode/utf8"

	"github.com/BurntSushi/toml"
)

// AllSyncAgents lists the agents supported for Skill & MCP synchronization.
var AllSyncAgents = []string{"claude", "codex", "agy", "cursor", "opencode"}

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

// MCPServer defines one unified MCP server entry stored in ~/.aio/mcp.json.
type MCPServer struct {
	Name      string            `json:"name"`
	Transport string            `json:"transport"` // "stdio" | "http" | "sse"
	Command   string            `json:"command,omitempty"`
	Args      []string          `json:"args,omitempty"`
	URL       string            `json:"url,omitempty"`
	Env       map[string]string `json:"env,omitempty"`
	Headers   map[string]string `json:"headers,omitempty"`
	Enabled   bool              `json:"enabled"`
	Agents    []string          `json:"agents,omitempty"` // empty = all AllSyncAgents
	EstTokens int               `json:"est_tokens,omitempty"`
}

// MCPTemplate is a one-click preset for adding common MCP servers.
type MCPTemplate struct {
	ID        string
	Name      string
	Transport string
	Command   string
	Args      string
	URL       string
	Desc      string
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
	OK        bool
	Detail    string
	LatencyMs int64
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

	snap := Snapshot{
		Skills:     skills,
		MCPServers: slices.Clone(reg.MCPServers),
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

// --- MCP Server Registry & Multi-Agent Dialect Sync ---

// UpsertMCP adds or updates an MCP server in ~/.aio/extensions.json and syncs all Agent CLI configs.
func (m *Manager) UpsertMCP(srv MCPServer) error {
	srv.Name = sanitizeName(srv.Name)
	if srv.Name == "" {
		return errors.New("MCP 服务名称不能为空")
	}
	if srv.Transport == "" {
		if srv.URL != "" {
			srv.Transport = "http"
		} else {
			srv.Transport = "stdio"
		}
	}
	if srv.Transport == "stdio" && strings.TrimSpace(srv.Command) == "" {
		return errors.New("stdio MCP 需要填写启动命令（如 npx / uvx / node）")
	}
	if (srv.Transport == "http" || srv.Transport == "sse") && strings.TrimSpace(srv.URL) == "" {
		return errors.New("HTTP/SSE MCP 需要填写服务 URL")
	}

	reg := m.loadRegistry()
	replaced := false
	for i := range reg.MCPServers {
		if reg.MCPServers[i].Name == srv.Name {
			reg.MCPServers[i] = srv
			replaced = true
			break
		}
	}
	if !replaced {
		if err := m.checkNewMCPName(srv.Name); err != nil {
			return err
		}
		reg.MCPServers = append(reg.MCPServers, srv)
	}
	if !slices.Contains(reg.ManagedMCP, srv.Name) {
		reg.ManagedMCP = append(reg.ManagedMCP, srv.Name)
	}
	if err := m.saveRegistry(reg); err != nil {
		return err
	}
	return m.SyncMCP()
}

// ToggleMCP flips enabled state for a named MCP server and syncs all Agent configs.
func (m *Manager) ToggleMCP(name string) (bool, error) {
	reg := m.loadRegistry()
	found := false
	enabled := false
	for i := range reg.MCPServers {
		if reg.MCPServers[i].Name == name {
			reg.MCPServers[i].Enabled = !reg.MCPServers[i].Enabled
			enabled = reg.MCPServers[i].Enabled
			found = true
			break
		}
	}
	if !found {
		return false, fmt.Errorf("未找到 MCP 服务: %s", name)
	}
	if err := m.saveRegistry(reg); err != nil {
		return false, err
	}
	return enabled, m.SyncMCP()
}

// RemoveMCP removes an MCP server from registry and strips it from synced Agent configs.
func (m *Manager) RemoveMCP(name string) error {
	reg := m.loadRegistry()
	before := len(reg.MCPServers)
	reg.MCPServers = slices.DeleteFunc(reg.MCPServers, func(s MCPServer) bool { return s.Name == name })
	if len(reg.MCPServers) == before {
		return errors.New("未找到 AIO 管理的 MCP 服务")
	}
	if !slices.Contains(reg.ManagedMCP, name) {
		reg.ManagedMCP = append(reg.ManagedMCP, name)
	}
	if err := m.saveRegistry(reg); err != nil {
		return err
	}
	return m.SyncMCP()
}

// TestMCP checks whether a stdio command exists in PATH or an HTTP/SSE URL responds.
func (m *Manager) TestMCP(ctx context.Context, srv MCPServer) MCPHealthResult {
	start := time.Now()
	if srv.Transport == "http" || srv.Transport == "sse" {
		cctx, cancel := context.WithTimeout(ctx, 5*time.Second)
		defer cancel()
		req, err := http.NewRequestWithContext(cctx, http.MethodGet, srv.URL, nil)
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
	p, err := exec.LookPath(srv.Command)
	ms := time.Since(start).Milliseconds()
	if err != nil {
		return MCPHealthResult{OK: false, Detail: fmt.Sprintf("未在 PATH 中找到命令 %q", srv.Command), LatencyMs: ms}
	}
	return MCPHealthResult{OK: true, Detail: fmt.Sprintf("命令就绪: %s", p), LatencyMs: ms}
}

type mcpTarget struct {
	agent string
	path  string
}

func (m *Manager) jsonMCPTargets() []mcpTarget {
	return []mcpTarget{
		{"claude", filepath.Join(m.userHome, ".claude.json")},
		{"cursor", filepath.Join(m.userHome, ".cursor", "mcp.json")},
		{"agy", filepath.Join(m.userHome, ".gemini", "antigravity-cli", "mcp_config.json")},
	}
}

// A managed name is reconciled across all CLI configs, even on agents that
// were not selected. Never claim a name already owned by a native config.
func (m *Manager) checkNewMCPName(name string) error {
	for _, target := range m.jsonMCPTargets() {
		data, err := os.ReadFile(target.path)
		if os.IsNotExist(err) {
			continue
		}
		var config struct {
			Servers map[string]json.RawMessage `json:"mcpServers"`
		}
		if err != nil || (len(bytesTrimSpace(data)) != 0 && json.Unmarshal(data, &config) != nil) {
			return fmt.Errorf("无法读取 %s 的 MCP 配置", target.agent)
		}
		if _, exists := config.Servers[name]; exists {
			return fmt.Errorf("%s 已有同名 MCP 服务，请更换名称", target.agent)
		}
	}
	var config struct {
		Servers map[string]toml.Primitive `toml:"mcp_servers"`
	}
	_, err := toml.DecodeFile(filepath.Join(m.userHome, ".codex", "config.toml"), &config)
	if err != nil && !os.IsNotExist(err) {
		return errors.New("无法读取 Codex 的 MCP 配置")
	}
	if _, exists := config.Servers[name]; exists {
		return errors.New("Codex 已有同名 MCP 服务，请更换名称")
	}
	return nil
}

// SyncMCP pushes all enabled AIO-managed MCP servers into Claude, Cursor, Antigravity (JSON)
// and Codex (TOML delimited block), preserving every unmanaged user setting.
func (m *Manager) SyncMCP() error {
	reg := m.loadRegistry()
	managed := reg.ManagedMCP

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

	// JSON-based agents (Claude Code ~/.claude.json, Cursor ~/.cursor/mcp.json, Antigravity ~/.gemini/antigravity-cli/mcp_config.json)
	for _, jt := range m.jsonMCPTargets() {
		srvs := serversFor(jt.agent)
		// Only create config file if user already has it OR has enabled servers to sync.
		if _, err := os.Stat(jt.path); os.IsNotExist(err) && len(srvs) == 0 {
			continue
		}
		if err := syncJSONMCPFile(jt.path, managed, srvs); err != nil {
			return err
		}
	}

	// Codex TOML (~/.codex/config.toml)
	codexPath := filepath.Join(m.userHome, ".codex", "config.toml")
	codexSrvs := serversFor("codex")
	if _, err := os.Stat(codexPath); err == nil || len(codexSrvs) > 0 {
		if err := syncCodexTOMLMCP(codexPath, codexSrvs); err != nil {
			return err
		}
	}
	return nil
}

func syncJSONMCPFile(path string, managedNames []string, active []MCPServer) error {
	root := make(map[string]any)
	if data, err := os.ReadFile(path); err == nil && len(bytesTrimSpace(data)) > 0 {
		if err := json.Unmarshal(data, &root); err != nil {
			return fmt.Errorf("解析 %s 失败: %w", path, err)
		}
	}
	mcpMap, ok := root["mcpServers"].(map[string]any)
	if !ok || mcpMap == nil {
		mcpMap = make(map[string]any)
	}
	for _, mn := range managedNames {
		delete(mcpMap, mn)
	}
	for _, s := range active {
		entry := make(map[string]any)
		if s.Transport == "http" || s.Transport == "sse" {
			entry["type"] = s.Transport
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

func syncCodexTOMLMCP(path string, active []MCPServer) error {
	orig := ""
	if data, err := os.ReadFile(path); err == nil {
		orig = string(data)
	}
	// Strip previous managed block if present.
	cleaned := orig
	if sIdx := strings.Index(cleaned, codexMCPBegin); sIdx >= 0 {
		if eIdx := strings.Index(cleaned[sIdx:], codexMCPEnd); eIdx >= 0 {
			endPos := sIdx + eIdx + len(codexMCPEnd)
			for endPos < len(cleaned) && (cleaned[endPos] == '\n' || cleaned[endPos] == '\r') {
				endPos++
			}
			cleaned = strings.TrimRight(cleaned[:sIdx], "\n") + "\n" + cleaned[endPos:]
		}
	}
	cleaned = strings.TrimRight(cleaned, "\n")

	var block strings.Builder
	if len(active) > 0 {
		block.WriteString("\n\n" + codexMCPBegin + "\n")
		for _, s := range active {
			block.WriteString(fmt.Sprintf("[mcp_servers.%q]\n", s.Name))
			if s.Transport == "http" || s.Transport == "sse" {
				block.WriteString(fmt.Sprintf("url = %q\n", s.URL))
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
					var keys []string
					for k := range s.Env {
						keys = append(keys, k)
					}
					sort.Strings(keys)
					var kv []string
					for _, k := range keys {
						kv = append(kv, fmt.Sprintf("%s = %q", k, s.Env[k]))
					}
					block.WriteString("env = { " + strings.Join(kv, ", ") + " }\n")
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
