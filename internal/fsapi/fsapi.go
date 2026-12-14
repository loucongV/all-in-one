package fsapi

import (
	"bytes"
	"errors"
	"fmt"
	"io/fs"
	"os"
	"path/filepath"
	"sort"
	"strings"
	"unicode/utf8"
)

const (
	maxReadFileBytes = 2 * 1024 * 1024
	maxQuickFiles    = 5000
)

var defaultIgnoredDirs = map[string]bool{
	".git":          true,
	"node_modules":  true,
	"dist":          true,
	"dist-electron": true,
	"build":         true,
	"target":        true,
	".next":         true,
	".nuxt":         true,
	".turbo":        true,
	"__pycache__":   true,
	".venv":         true,
	"venv":          true,
	".idea":         true,
}

type TreeEntry struct {
	Name        string      `json:"name"`
	Path        string      `json:"path"` // relative to root, forward slashes
	IsDir       bool        `json:"is_dir"`
	Size        int64       `json:"size,omitempty"`
	HasChildren bool        `json:"has_children,omitempty"`
	Children    []TreeEntry `json:"children,omitempty"`
}

type FileContent struct {
	Path     string `json:"path"`
	Content  string `json:"content"`
	Language string `json:"language"`
	Size     int64  `json:"size"`
	Binary   bool   `json:"binary,omitempty"`
	TooLarge bool   `json:"too_large,omitempty"`
}

// ResolveSafePath resolves rel inside root and rejects any traversal escaping root.
func ResolveSafePath(root, rel string) (absRoot, absTarget, cleanRel string, err error) {
	root = strings.TrimSpace(root)
	if root == "" {
		return "", "", "", errors.New("root directory is required")
	}
	absRoot, err = filepath.Abs(root)
	if err != nil {
		return "", "", "", err
	}
	absRoot = filepath.Clean(absRoot)
	fi, err := os.Stat(absRoot)
	if err != nil || !fi.IsDir() {
		return "", "", "", fmt.Errorf("root is not a directory: %s", absRoot)
	}

	rel = strings.TrimSpace(rel)
	if rel == "" || rel == "." || rel == "/" {
		return absRoot, absRoot, "", nil
	}
	if filepath.IsAbs(rel) {
		return "", "", "", errors.New("path must be relative to root")
	}
	cleaned := filepath.Clean(rel)
	if cleaned == ".." || strings.HasPrefix(cleaned, ".."+string(os.PathSeparator)) {
		return "", "", "", errors.New("path escapes workspace root")
	}
	absTarget = filepath.Join(absRoot, cleaned)
	if absTarget != absRoot && !strings.HasPrefix(absTarget, absRoot+string(os.PathSeparator)) {
		return "", "", "", errors.New("path escapes workspace root")
	}
	return absRoot, absTarget, filepath.ToSlash(cleaned), nil
}

// ListTree lists directory entries under root/rel up to depth levels (1..4).
func ListTree(root, rel string, depth int, showHidden bool) ([]TreeEntry, error) {
	if depth <= 0 {
		depth = 1
	}
	if depth > 4 {
		depth = 4
	}
	absRoot, absDir, _, err := ResolveSafePath(root, rel)
	if err != nil {
		return nil, err
	}
	ancestors := make(map[string]bool)
	if realDir, err := filepath.EvalSymlinks(absDir); err == nil {
		ancestors[realDir] = true
	}
	return listDir(absRoot, absDir, depth, showHidden, ancestors)
}

// resolveEntry resolves a directory entry, following symlinks so symlinked
// directories (such as non-Git directories linked into multi-repo worktrees)
// are recognized as directories rather than regular files.
func resolveEntry(full string, de fs.DirEntry) (isDir bool, size int64, ok bool) {
	if de.IsDir() {
		return true, 0, true
	}
	if de.Type()&fs.ModeSymlink != 0 {
		fi, err := os.Stat(full)
		if err != nil {
			return false, 0, false
		}
		return fi.IsDir(), fi.Size(), true
	}
	if info, err := de.Info(); err == nil {
		return info.IsDir(), info.Size(), true
	}
	return false, 0, true
}

func listDir(absRoot, absDir string, depth int, showHidden bool, ancestors map[string]bool) ([]TreeEntry, error) {
	entries, err := os.ReadDir(absDir)
	if err != nil {
		return nil, err
	}
	out := make([]TreeEntry, 0, len(entries))
	for _, de := range entries {
		name := de.Name()
		if name == ".git" {
			continue
		}
		full := filepath.Join(absDir, name)
		isDir, size, ok := resolveEntry(full, de)
		if !ok {
			continue
		}
		if !showHidden && strings.HasPrefix(name, ".") && name != ".env" && name != ".env.example" && name != ".gitignore" {
			// Keep common dotfiles visible if they're files, hide dot-directories like .cache
			if isDir {
				continue
			}
		}
		relPath, err := filepath.Rel(absRoot, full)
		if err != nil {
			continue
		}
		item := TreeEntry{
			Name:  name,
			Path:  filepath.ToSlash(relPath),
			IsDir: isDir,
		}
		if !isDir {
			item.Size = size
		} else {
			item.HasChildren = true
			if depth > 1 && !defaultIgnoredDirs[name] {
				realSub, realErr := filepath.EvalSymlinks(full)
				if realErr != nil || !ancestors[realSub] {
					if realErr == nil {
						ancestors[realSub] = true
					}
					if sub, err := listDir(absRoot, full, depth-1, showHidden, ancestors); err == nil {
						item.Children = sub
						item.HasChildren = len(sub) > 0
					}
					if realErr == nil {
						delete(ancestors, realSub)
					}
				}
			}
		}
		out = append(out, item)
	}

	sort.Slice(out, func(i, j int) bool {
		if out[i].IsDir != out[j].IsDir {
			return out[i].IsDir
		}
		return strings.ToLower(out[i].Name) < strings.ToLower(out[j].Name)
	})
	return out, nil
}

// ReadFile loads a UTF-8 file inside root for Monaco editing.
func ReadFile(root, rel string) (FileContent, error) {
	_, absTarget, cleanRel, err := ResolveSafePath(root, rel)
	if err != nil {
		return FileContent{}, err
	}
	if cleanRel == "" {
		return FileContent{}, errors.New("file path is required")
	}
	fi, err := os.Stat(absTarget)
	if err != nil {
		return FileContent{}, err
	}
	if fi.IsDir() {
		return FileContent{}, errors.New("path is a directory")
	}
	lang := DetectLanguage(cleanRel)
	if fi.Size() > maxReadFileBytes {
		return FileContent{
			Path:     cleanRel,
			Language: lang,
			Size:     fi.Size(),
			TooLarge: true,
		}, nil
	}
	raw, err := os.ReadFile(absTarget)
	if err != nil {
		return FileContent{}, err
	}
	if isLikelyBinary(raw) {
		return FileContent{
			Path:     cleanRel,
			Language: lang,
			Size:     int64(len(raw)),
			Binary:   true,
		}, nil
	}
	return FileContent{
		Path:     cleanRel,
		Content:  string(raw),
		Language: lang,
		Size:     int64(len(raw)),
	}, nil
}

// ReadExternalFile reads a read-only external source file outside the workspace root
// (e.g. Go stdlib, ~/go/pkg/mod, Python site-packages, Rust cargo registry) for LSP Go-to-Definition.
func ReadExternalFile(absPath string) (FileContent, error) {
	p := filepath.Clean(strings.TrimSpace(absPath))
	if p == "" || !filepath.IsAbs(p) {
		return FileContent{}, errors.New("absolute path is required")
	}
	resolved := p
	if real, err := filepath.EvalSymlinks(p); err == nil {
		resolved = real
	}
	for _, candidate := range []string{p, resolved} {
		lower := strings.ToLower(filepath.ToSlash(candidate))
		for _, blocked := range []string{"/.ssh/", "/.aws/", "/.gnupg/", "/.kube/", "/etc/shadow", "/etc/passwd"} {
			if strings.Contains(lower, blocked) {
				return FileContent{}, errors.New("access to sensitive path is denied")
			}
		}
		base := strings.ToLower(filepath.Base(candidate))
		if strings.HasPrefix(base, ".env") || strings.Contains(base, "id_rsa") || strings.Contains(base, "id_ed25519") {
			return FileContent{}, errors.New("access to sensitive file is denied")
		}
	}
	fi, err := os.Stat(p)
	if err != nil {
		return FileContent{}, err
	}
	if fi.IsDir() {
		return FileContent{}, errors.New("path is a directory")
	}
	lang := DetectLanguage(p)
	if fi.Size() > maxReadFileBytes {
		return FileContent{Path: p, Language: lang, Size: fi.Size(), TooLarge: true}, nil
	}
	raw, err := os.ReadFile(p)
	if err != nil {
		return FileContent{}, err
	}
	if isLikelyBinary(raw) {
		return FileContent{Path: p, Language: lang, Size: int64(len(raw)), Binary: true}, nil
	}
	return FileContent{
		Path:     p,
		Content:  string(raw),
		Language: lang,
		Size:     int64(len(raw)),
	}, nil
}

// ListAllFiles returns a flat list of workspace-relative file paths for Ctrl/Cmd+P Quick Open.
func ListAllFiles(root string, limit int) ([]string, error) {
	absRoot, _, _, err := ResolveSafePath(root, "")
	if err != nil {
		return nil, err
	}
	if limit <= 0 || limit > maxQuickFiles {
		limit = maxQuickFiles
	}
	files := make([]string, 0, 256)
	visited := make(map[string]bool)
	if realRoot, err := filepath.EvalSymlinks(absRoot); err == nil {
		visited[realRoot] = true
	}

	var walk func(curDir string)
	walk = func(curDir string) {
		if len(files) >= limit {
			return
		}
		entries, err := os.ReadDir(curDir)
		if err != nil {
			return
		}
		for _, de := range entries {
			if len(files) >= limit {
				return
			}
			name := de.Name()
			full := filepath.Join(curDir, name)
			isDir, _, ok := resolveEntry(full, de)
			if !ok {
				continue
			}
			if isDir {
				if defaultIgnoredDirs[name] || strings.HasPrefix(name, ".") {
					continue
				}
				realDir, err := filepath.EvalSymlinks(full)
				if err != nil || visited[realDir] {
					continue
				}
				visited[realDir] = true
				walk(full)
				continue
			}
			rel, err := filepath.Rel(absRoot, full)
			if err != nil {
				continue
			}
			files = append(files, filepath.ToSlash(rel))
		}
	}

	walk(absRoot)
	sort.Strings(files)
	return files, nil
}

func isLikelyBinary(b []byte) bool {
	if len(b) == 0 {
		return false
	}
	sample := b
	if len(sample) > 8192 {
		sample = sample[:8192]
		// Trim at most 3 trailing bytes of a multi-byte UTF-8 rune split across the 8192-byte boundary.
		for i := 0; i < 3 && len(sample) > 0 && !utf8.Valid(sample); i++ {
			sample = sample[:len(sample)-1]
		}
	}
	if bytes.IndexByte(sample, 0) >= 0 {
		return true
	}
	return !utf8.Valid(sample)
}

// DetectLanguage maps a filename to a Monaco Editor language identifier.
func DetectLanguage(path string) string {
	base := strings.ToLower(filepath.Base(path))
	switch base {
	case "dockerfile":
		return "dockerfile"
	case "makefile":
		return "makefile"
	case "go.mod", "go.sum":
		return "plaintext"
	}
	switch strings.ToLower(filepath.Ext(path)) {
	case ".go":
		return "go"
	case ".ts", ".mts", ".cts":
		return "typescript"
	case ".tsx":
		return "typescript"
	case ".js", ".mjs", ".cjs":
		return "javascript"
	case ".jsx":
		return "javascript"
	case ".json", ".jsonc":
		return "json"
	case ".md", ".markdown":
		return "markdown"
	case ".py":
		return "python"
	case ".rs":
		return "rust"
	case ".java":
		return "java"
	case ".kt":
		return "kotlin"
	case ".c", ".h":
		return "c"
	case ".cc", ".cpp", ".hpp", ".cxx":
		return "cpp"
	case ".cs":
		return "csharp"
	case ".css":
		return "css"
	case ".scss":
		return "scss"
	case ".less":
		return "less"
	case ".html", ".htm":
		return "html"
	case ".xml", ".svg":
		return "xml"
	case ".yaml", ".yml":
		return "yaml"
	case ".toml", ".ini", ".conf":
		return "ini"
	case ".sh", ".bash", ".zsh":
		return "shell"
	case ".sql":
		return "sql"
	case ".vue":
		return "html"
	case ".proto":
		return "protobuf"
	case ".graphql", ".gql":
		return "graphql"
	default:
		return "plaintext"
	}
}
