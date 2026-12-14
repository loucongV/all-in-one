package knowledge

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"slices"
	"sort"
	"strings"
	"time"
)

const mountDirName = ".aio-docs"

// Repo represents one shared knowledge base (local folder or cloned Git docs repository).
type Repo struct {
	ID               string    `json:"id"`
	Name             string    `json:"name"`
	Kind             string    `json:"kind"` // "local" | "git"
	Path             string    `json:"path"`
	GitURL           string    `json:"git_url,omitempty"`
	Description      string    `json:"description,omitempty"`
	AttachedProjects []string  `json:"attached_projects,omitempty"`
	LastSynced       time.Time `json:"last_synced,omitempty"`
	DocCount         int       `json:"doc_count,omitempty"`
}

// DocFile describes one readable document inside a knowledge base.
type DocFile struct {
	RelPath  string
	FullPath string
	Size     int64
}

type storeFile struct {
	Repos []Repo `json:"repos"`
}

// Manager manages ~/.aio/knowledge.json and zero-pollution `.aio-docs/` symlinks + `.git/info/exclude`.
type Manager struct {
	aioHome  string
	userHome string
}

// NewManager creates a knowledge Manager rooted at aioHome and userHome.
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

func (m *Manager) configPath() string { return filepath.Join(m.aioHome, "knowledge.json") }
func (m *Manager) reposDir() string   { return filepath.Join(m.aioHome, "knowledge") }

func (m *Manager) load() storeFile {
	var sf storeFile
	data, err := os.ReadFile(m.configPath())
	if err != nil || len(data) == 0 {
		return sf
	}
	_ = json.Unmarshal(data, &sf)
	return sf
}

func (m *Manager) save(sf storeFile) error {
	if err := os.MkdirAll(m.aioHome, 0o755); err != nil {
		return err
	}
	data, err := json.MarshalIndent(sf, "", "  ")
	if err != nil {
		return err
	}
	tmp := m.configPath() + ".tmp"
	if err := os.WriteFile(tmp, data, 0o600); err != nil {
		return err
	}
	return os.Rename(tmp, m.configPath())
}

// List returns all registered knowledge bases with live document counts.
func (m *Manager) List() []Repo {
	sf := m.load()
	out := make([]Repo, len(sf.Repos))
	for i, r := range sf.Repos {
		r.DocCount = countDocs(r.Path)
		out[i] = r
	}
	return out
}

// AddLocal registers an existing local directory as a shared knowledge base.
func (m *Manager) AddLocal(name, dirPath, desc string) (Repo, error) {
	dirPath = strings.TrimSpace(dirPath)
	if strings.HasPrefix(dirPath, "~/") {
		dirPath = filepath.Join(m.userHome, dirPath[2:])
	}
	abs, err := filepath.Abs(dirPath)
	if err != nil {
		return Repo{}, err
	}
	fi, err := os.Stat(abs)
	if err != nil || !fi.IsDir() {
		return Repo{}, fmt.Errorf("资料库目录不存在: %s", abs)
	}
	name = strings.TrimSpace(name)
	if name == "" {
		name = filepath.Base(abs)
	}
	id := sanitizeID(name)
	if id == "" {
		id = fmt.Sprintf("kb-%d", time.Now().Unix())
	}

	sf := m.load()
	for _, existing := range sf.Repos {
		if existing.ID == id || filepath.Clean(existing.Path) == filepath.Clean(abs) {
			return existing, nil
		}
	}
	r := Repo{
		ID:          id,
		Name:        name,
		Kind:        "local",
		Path:        abs,
		Description: strings.TrimSpace(desc),
		LastSynced:  time.Now(),
		DocCount:    countDocs(abs),
	}
	sf.Repos = append(sf.Repos, r)
	if err := m.save(sf); err != nil {
		return Repo{}, err
	}
	return r, nil
}

// AddGitRepo shallow-clones a Git documentation repository into ~/.aio/knowledge/<id>.
func (m *Manager) AddGitRepo(ctx context.Context, name, gitURL, desc string) (Repo, error) {
	gitURL = strings.TrimSpace(gitURL)
	if gitURL == "" {
		return Repo{}, errors.New("Git 仓库地址不能为空")
	}
	if !strings.Contains(gitURL, "://") && !strings.HasPrefix(gitURL, "git@") && strings.Count(gitURL, "/") == 1 {
		gitURL = "https://github.com/" + gitURL + ".git"
	}
	name = strings.TrimSpace(name)
	if name == "" {
		name = strings.TrimSuffix(filepath.Base(strings.TrimRight(gitURL, "/")), ".git")
	}
	id := sanitizeID(name)
	if id == "" {
		id = fmt.Sprintf("kb-%d", time.Now().Unix())
	}
	dst := filepath.Join(m.reposDir(), id)
	if err := os.MkdirAll(m.reposDir(), 0o755); err != nil {
		return Repo{}, err
	}

	cctx, cancel := context.WithTimeout(ctx, 60*time.Second)
	defer cancel()
	if _, err := os.Stat(filepath.Join(dst, ".git")); err == nil {
		cmd := exec.CommandContext(cctx, "git", "-C", dst, "pull", "--ff-only")
		if out, err := cmd.CombinedOutput(); err != nil {
			return Repo{}, fmt.Errorf("git pull 失败: %s", strings.TrimSpace(string(out)))
		}
	} else {
		_ = os.RemoveAll(dst)
		cmd := exec.CommandContext(cctx, "git", "clone", "--depth", "1", gitURL, dst)
		if out, err := cmd.CombinedOutput(); err != nil {
			return Repo{}, fmt.Errorf("git clone 失败: %s", strings.TrimSpace(string(out)))
		}
	}

	sf := m.load()
	now := time.Now()
	r := Repo{
		ID:          id,
		Name:        name,
		Kind:        "git",
		Path:        dst,
		GitURL:      gitURL,
		Description: strings.TrimSpace(desc),
		LastSynced:  now,
		DocCount:    countDocs(dst),
	}
	replaced := false
	for i := range sf.Repos {
		if sf.Repos[i].ID == id {
			r.AttachedProjects = sf.Repos[i].AttachedProjects
			sf.Repos[i] = r
			replaced = true
			break
		}
	}
	if !replaced {
		sf.Repos = append(sf.Repos, r)
	}
	if err := m.save(sf); err != nil {
		return Repo{}, err
	}
	return r, nil
}

// SyncGitRepo pulls latest commits for a Git-backed knowledge base.
func (m *Manager) SyncGitRepo(ctx context.Context, id string) (Repo, error) {
	sf := m.load()
	for i, r := range sf.Repos {
		if r.ID != id {
			continue
		}
		if r.Kind != "git" {
			return r, errors.New("本地目录资料库实时生效，无需 Git 同步")
		}
		cctx, cancel := context.WithTimeout(ctx, 45*time.Second)
		defer cancel()
		cmd := exec.CommandContext(cctx, "git", "-C", r.Path, "pull", "--ff-only")
		if out, err := cmd.CombinedOutput(); err != nil {
			return r, fmt.Errorf("git pull 失败: %s", strings.TrimSpace(string(out)))
		}
		sf.Repos[i].LastSynced = time.Now()
		sf.Repos[i].DocCount = countDocs(r.Path)
		return sf.Repos[i], m.save(sf)
	}
	return Repo{}, fmt.Errorf("未找到资料库: %s", id)
}

// Remove deletes a knowledge base from registry (and cleans its cloned copy if kind == "git").
func (m *Manager) Remove(id string) error {
	sf := m.load()
	var target *Repo
	for i := range sf.Repos {
		if sf.Repos[i].ID == id {
			cp := sf.Repos[i]
			target = &cp
			sf.Repos = slices.Delete(sf.Repos, i, i+1)
			break
		}
	}
	if target == nil {
		return nil
	}
	if target.Kind == "git" && strings.HasPrefix(filepath.Clean(target.Path), filepath.Clean(m.reposDir())+string(os.PathSeparator)) {
		_ = os.RemoveAll(target.Path)
	}
	return m.save(sf)
}

// ToggleProjectMount mounts or unmounts a knowledge base into projectDir/.aio-docs/<id>
// with zero Git pollution (writes `.aio-docs/` into `.git/info/exclude`, never `.gitignore`).
func (m *Manager) ToggleProjectMount(kbID, projectID, projectDir string) (mounted bool, err error) {
	if projectID == "" || projectDir == "" {
		return false, errors.New("请先在左侧选中一个工作目录")
	}
	sf := m.load()
	idx := -1
	for i := range sf.Repos {
		if sf.Repos[i].ID == kbID {
			idx = i
			break
		}
	}
	if idx < 0 {
		return false, fmt.Errorf("未找到资料库: %s", kbID)
	}

	r := &sf.Repos[idx]
	mountBase := filepath.Join(projectDir, mountDirName)
	linkPath := filepath.Join(mountBase, r.ID)

	if pIdx := slices.Index(r.AttachedProjects, projectID); pIdx >= 0 {
		r.AttachedProjects = slices.Delete(r.AttachedProjects, pIdx, pIdx+1)
		// Only remove symlink pointing to our KB
		if fi, lErr := os.Lstat(linkPath); lErr == nil && fi.Mode()&os.ModeSymlink != 0 {
			_ = os.Remove(linkPath)
		}
		if entries, rErr := os.ReadDir(mountBase); rErr == nil && len(entries) == 0 {
			_ = os.Remove(mountBase)
		}
		return false, m.save(sf)
	}

	if err := os.MkdirAll(mountBase, 0o755); err != nil {
		return false, err
	}
	_ = ensureGitExclude(projectDir, mountDirName+"/")
	if _, lErr := os.Lstat(linkPath); lErr == nil {
		_ = os.Remove(linkPath)
	}
	if err := os.Symlink(r.Path, linkPath); err != nil {
		return false, fmt.Errorf("创建只读软链挂载失败: %w", err)
	}
	r.AttachedProjects = append(r.AttachedProjects, projectID)
	return true, m.save(sf)
}

// IsAttached reports whether kbID is mounted on projectID.
func (r Repo) IsAttached(projectID string) bool {
	return projectID != "" && slices.Contains(r.AttachedProjects, projectID)
}

// ListDocs returns up to 200 readable Markdown/text files inside the given knowledge base.
func (m *Manager) ListDocs(kbPath string) []DocFile {
	var docs []DocFile
	_ = filepath.WalkDir(kbPath, func(p string, d os.DirEntry, err error) error {
		if err != nil {
			return nil
		}
		if d.IsDir() {
			if strings.HasPrefix(d.Name(), ".") || d.Name() == "node_modules" {
				return filepath.SkipDir
			}
			return nil
		}
		ext := strings.ToLower(filepath.Ext(d.Name()))
		if ext != ".md" && ext != ".markdown" && ext != ".txt" && ext != ".rst" {
			return nil
		}
		rel, err := filepath.Rel(kbPath, p)
		if err != nil {
			return nil
		}
		var sz int64
		if fi, iErr := d.Info(); iErr == nil {
			sz = fi.Size()
		}
		docs = append(docs, DocFile{RelPath: rel, FullPath: p, Size: sz})
		if len(docs) >= 200 {
			return filepath.SkipAll
		}
		return nil
	})
	sort.Slice(docs, func(i, j int) bool {
		return strings.ToLower(docs[i].RelPath) < strings.ToLower(docs[j].RelPath)
	})
	return docs
}

func ensureGitExclude(projectDir, pattern string) error {
	gitDir := filepath.Join(projectDir, ".git")
	fi, err := os.Stat(gitDir)
	if err != nil {
		return nil // non-git directory
	}
	if !fi.IsDir() {
		// Worktree `.git` file pointing to real gitdir: `gitdir: /path/to/...`
		if data, rErr := os.ReadFile(gitDir); rErr == nil {
			line := strings.TrimSpace(string(data))
			if strings.HasPrefix(line, "gitdir:") {
				gitDir = strings.TrimSpace(strings.TrimPrefix(line, "gitdir:"))
				if !filepath.IsAbs(gitDir) {
					gitDir = filepath.Join(projectDir, gitDir)
				}
			}
		}
	}
	exclPath := filepath.Join(gitDir, "info", "exclude")
	if err := os.MkdirAll(filepath.Dir(exclPath), 0o755); err != nil {
		return err
	}
	existing, _ := os.ReadFile(exclPath)
	for _, line := range strings.Split(string(existing), "\n") {
		if strings.TrimSpace(line) == pattern {
			return nil
		}
	}
	var b strings.Builder
	b.Write(existing)
	if len(existing) > 0 && existing[len(existing)-1] != '\n' {
		b.WriteByte('\n')
	}
	b.WriteString(pattern + "\n")
	return os.WriteFile(exclPath, []byte(b.String()), 0o644)
}

func countDocs(root string) int {
	n := 0
	_ = filepath.WalkDir(root, func(p string, d os.DirEntry, err error) error {
		if err != nil {
			return nil
		}
		if d.IsDir() {
			if strings.HasPrefix(d.Name(), ".") || d.Name() == "node_modules" {
				return filepath.SkipDir
			}
			return nil
		}
		ext := strings.ToLower(filepath.Ext(d.Name()))
		if ext == ".md" || ext == ".markdown" || ext == ".txt" {
			n++
		}
		if n >= 500 {
			return filepath.SkipAll
		}
		return nil
	})
	return n
}

func sanitizeID(s string) string {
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
