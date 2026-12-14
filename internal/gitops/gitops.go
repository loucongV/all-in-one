package gitops

import (
	"bytes"
	"errors"
	"fmt"
	"io/fs"
	"os"
	"os/exec"
	"path/filepath"
	"sort"
	"strconv"
	"strings"

	"github.com/loucongV/all-in-one/internal/fsapi"
)

type FileStatus struct {
	Path           string `json:"path"`           // relative to workspace root (e.g. "subrepo/src/a.go")
	RepoRelPath    string `json:"repo_rel_path"`  // "" for single root repo, or "subrepo" for nested repo
	RepoFilePath   string `json:"repo_file_path"` // path relative to its owning git repo
	IndexStatus    string `json:"index_status"`
	WorktreeStatus string `json:"worktree_status"`
	Staged         bool   `json:"staged"`
	Unstaged       bool   `json:"unstaged"`
	Untracked      bool   `json:"untracked"`
	StatusLabel    string `json:"status_label"` // M | A | D | R | U
}

type SubRepoStatus struct {
	RelPath string       `json:"rel_path"` // "" for root repo, or "sample-backend"
	Name    string       `json:"name"`
	Branch  string       `json:"branch"`
	Ahead   int          `json:"ahead,omitempty"`
	Behind  int          `json:"behind,omitempty"`
	Files   []FileStatus `json:"files"`
}

type RepoStatus struct {
	IsRepo      bool            `json:"is_repo"`
	IsMultiRepo bool            `json:"is_multi_repo,omitempty"`
	Root        string          `json:"root"`
	Branch      string          `json:"branch"`
	Ahead       int             `json:"ahead,omitempty"`
	Behind      int             `json:"behind,omitempty"`
	Files       []FileStatus    `json:"files"`
	Repos       []SubRepoStatus `json:"repos,omitempty"`
}

type FileDiffContent struct {
	Path     string `json:"path"`
	Language string `json:"language"`
	Original string `json:"original"`
	Modified string `json:"modified"`
	Staged   bool   `json:"staged"`
}

type BranchInfo struct {
	Name    string `json:"name"`
	Current bool   `json:"current"`
}

var skipScanDirs = map[string]bool{
	".git":          true,
	"node_modules":  true,
	"dist":          true,
	"dist-electron": true,
	"build":         true,
	"target":        true,
	".next":         true,
	".nuxt":         true,
	"vendor":        true,
	"__pycache__":   true,
	".venv":         true,
	"venv":          true,
	".idea":         true,
	".aio-docs":     true,
}

func runGit(dir string, args ...string) (string, error) {
	cmd := exec.Command("git", args...)
	cmd.Dir = dir
	var stdout, stderr bytes.Buffer
	cmd.Stdout = &stdout
	cmd.Stderr = &stderr
	if err := cmd.Run(); err != nil {
		msg := strings.TrimSpace(stderr.String())
		if msg == "" {
			msg = err.Error()
		}
		return stdout.String(), errors.New(msg)
	}
	return stdout.String(), nil
}

func isGitRootDir(dir string) bool {
	_, err := os.Stat(filepath.Join(dir, ".git"))
	return err == nil
}

// discoverSubRepos finds nested git repositories up to maxDepth (default 3) inside absRoot.
// Once a directory has a .git entry (file or folder), we record it and do not descend inside it.
func discoverSubRepos(absRoot string, maxDepth int) []string {
	if maxDepth <= 0 {
		maxDepth = 3
	}
	var found []string
	_ = filepath.WalkDir(absRoot, func(p string, d fs.DirEntry, err error) error {
		if err != nil || !d.IsDir() {
			return nil
		}
		if p == absRoot {
			return nil
		}
		name := d.Name()
		if skipScanDirs[name] || strings.HasPrefix(name, ".") {
			return filepath.SkipDir
		}
		rel, err := filepath.Rel(absRoot, p)
		if err != nil {
			return filepath.SkipDir
		}
		relSlash := filepath.ToSlash(rel)
		depth := strings.Count(relSlash, "/") + 1
		if isGitRootDir(p) {
			found = append(found, relSlash)
			return filepath.SkipDir
		}
		if depth >= maxDepth {
			return filepath.SkipDir
		}
		return nil
	})
	sort.Strings(found)
	return found
}

// resolveOwningRepo finds which git repository (root itself or a nested sub-repo) owns relPath.
func resolveOwningRepo(absRoot, cleanRel string) (repoDir, repoRel, repoFile string, err error) {
	if _, err := runGit(absRoot, "rev-parse", "--is-inside-work-tree"); err == nil {
		return absRoot, "", cleanRel, nil
	}
	subs := discoverSubRepos(absRoot, 3)
	// Match longest sub-repo prefix.
	best := ""
	for _, sub := range subs {
		if cleanRel == sub || strings.HasPrefix(cleanRel, sub+"/") {
			if len(sub) > len(best) {
				best = sub
			}
		}
	}
	if best == "" {
		return "", "", "", fmt.Errorf("path %q is not inside any git repository under %s", cleanRel, absRoot)
	}
	repoFile = strings.TrimPrefix(cleanRel, best+"/")
	if cleanRel == best {
		repoFile = ""
	}
	return filepath.Join(absRoot, filepath.FromSlash(best)), best, repoFile, nil
}

func statusSingleRepo(repoAbs, repoRel, name string) (SubRepoStatus, error) {
	out, err := runGit(repoAbs, "status", "--porcelain=v1", "-b", "-uall")
	if err != nil {
		return SubRepoStatus{}, err
	}
	sub := SubRepoStatus{
		RelPath: repoRel,
		Name:    name,
		Files:   []FileStatus{},
	}
	lines := strings.Split(strings.TrimRight(out, "\n"), "\n")
	for _, line := range lines {
		if line == "" {
			continue
		}
		if strings.HasPrefix(line, "## ") {
			parseBranchHeader(strings.TrimPrefix(line, "## "), &sub)
			continue
		}
		if len(line) < 4 {
			continue
		}
		x := line[0]
		y := line[1]
		pathPart := strings.TrimSpace(line[3:])
		if idx := strings.Index(pathPart, " -> "); idx >= 0 {
			pathPart = pathPart[idx+4:]
		}
		pathPart = filepath.ToSlash(strings.Trim(pathPart, `"`))

		untracked := x == '?' && y == '?'
		staged := !untracked && x != ' '
		unstaged := untracked || y != ' '

		label := "M"
		switch {
		case untracked:
			label = "U"
		case x == 'A' || y == 'A':
			label = "A"
		case x == 'D' || y == 'D':
			label = "D"
		case x == 'R' || y == 'R':
			label = "R"
		}

		wsPath := pathPart
		if repoRel != "" {
			wsPath = repoRel + "/" + pathPart
		}
		sub.Files = append(sub.Files, FileStatus{
			Path:           wsPath,
			RepoRelPath:    repoRel,
			RepoFilePath:   pathPart,
			IndexStatus:    string(x),
			WorktreeStatus: string(y),
			Staged:         staged,
			Unstaged:       unstaged,
			Untracked:      untracked,
			StatusLabel:    label,
		})
	}
	return sub, nil
}

// Status returns Git status for root — automatically supporting both single Git repos
// and IDEA-style multi-repo workspaces containing nested Git subdirectories.
func Status(root string) (RepoStatus, error) {
	absRoot, _, _, err := fsapi.ResolveSafePath(root, "")
	if err != nil {
		return RepoStatus{}, err
	}
	if _, err := runGit(absRoot, "rev-parse", "--is-inside-work-tree"); err == nil {
		sub, err := statusSingleRepo(absRoot, "", filepath.Base(absRoot))
		if err != nil {
			return RepoStatus{}, err
		}
		return RepoStatus{
			IsRepo:      true,
			IsMultiRepo: false,
			Root:        absRoot,
			Branch:      sub.Branch,
			Ahead:       sub.Ahead,
			Behind:      sub.Behind,
			Files:       sub.Files,
			Repos:       []SubRepoStatus{sub},
		}, nil
	}

	// IDEA-style nested sub-repo discovery.
	subRels := discoverSubRepos(absRoot, 3)
	if len(subRels) == 0 {
		return RepoStatus{IsRepo: false, Root: absRoot, Files: []FileStatus{}}, nil
	}

	res := RepoStatus{
		IsRepo:      true,
		IsMultiRepo: true,
		Root:        absRoot,
		Branch:      fmt.Sprintf("%d 个仓库", len(subRels)),
		Files:       []FileStatus{},
		Repos:       make([]SubRepoStatus, 0, len(subRels)),
	}
	for _, rel := range subRels {
		repoAbs := filepath.Join(absRoot, filepath.FromSlash(rel))
		sub, err := statusSingleRepo(repoAbs, rel, rel)
		if err != nil {
			continue
		}
		res.Repos = append(res.Repos, sub)
		res.Files = append(res.Files, sub.Files...)
	}
	if len(res.Repos) == 0 {
		return RepoStatus{IsRepo: false, Root: absRoot, Files: []FileStatus{}}, nil
	}
	if len(res.Repos) == 1 {
		res.Branch = res.Repos[0].Branch
	}
	return res, nil
}

func parseBranchHeader(hdr string, res *SubRepoStatus) {
	if strings.HasPrefix(hdr, "No commits yet on ") {
		res.Branch = strings.TrimSpace(strings.TrimPrefix(hdr, "No commits yet on "))
		return
	}
	if idx := strings.Index(hdr, " ["); idx >= 0 {
		bracket := strings.TrimSuffix(hdr[idx+2:], "]")
		hdr = hdr[:idx]
		for _, part := range strings.Split(bracket, ",") {
			part = strings.TrimSpace(part)
			if strings.HasPrefix(part, "ahead ") {
				res.Ahead, _ = strconv.Atoi(strings.TrimPrefix(part, "ahead "))
			} else if strings.HasPrefix(part, "behind ") {
				res.Behind, _ = strconv.Atoi(strings.TrimPrefix(part, "behind "))
			}
		}
	}
	if idx := strings.Index(hdr, "..."); idx >= 0 {
		res.Branch = strings.TrimSpace(hdr[:idx])
	} else {
		res.Branch = strings.TrimSpace(hdr)
	}
}

// FileDiff returns original & modified file contents for Monaco DiffEditor,
// automatically routing nested sub-repo paths to their owning repository.
func FileDiff(root, rel string, staged bool) (FileDiffContent, error) {
	absRoot, absTarget, cleanRel, err := fsapi.ResolveSafePath(root, rel)
	if err != nil {
		return FileDiffContent{}, err
	}
	if cleanRel == "" {
		return FileDiffContent{}, errors.New("path is required")
	}

	repoDir, _, repoFile, err := resolveOwningRepo(absRoot, cleanRel)
	if err != nil {
		return FileDiffContent{}, err
	}

	var original, modified string
	if staged {
		original, _ = runGit(repoDir, "show", "HEAD:"+repoFile)
		modified, _ = runGit(repoDir, "show", ":"+repoFile)
	} else {
		if idxContent, err := runGit(repoDir, "show", ":"+repoFile); err == nil {
			original = idxContent
		} else if headContent, err := runGit(repoDir, "show", "HEAD:"+repoFile); err == nil {
			original = headContent
		}
		if raw, err := os.ReadFile(absTarget); err == nil {
			modified = string(raw)
		}
	}

	return FileDiffContent{
		Path:     cleanRel,
		Language: fsapi.DetectLanguage(cleanRel),
		Original: original,
		Modified: modified,
		Staged:   staged,
	}, nil
}

// Stage stages explicit workspace-relative paths, or all changes in repoRel (or all repos if empty).
func Stage(root string, paths []string, repoRel string) error {
	absRoot, _, _, err := fsapi.ResolveSafePath(root, "")
	if err != nil {
		return err
	}
	if len(paths) == 0 {
		targetDirs, err := resolveTargetRepoDirs(absRoot, repoRel)
		if err != nil {
			return err
		}
		for _, dir := range targetDirs {
			if _, err := runGit(dir, "add", "-A"); err != nil {
				return err
			}
		}
		return nil
	}

	grouped := make(map[string][]string)
	for _, p := range paths {
		_, _, cleanRel, err := fsapi.ResolveSafePath(absRoot, p)
		if err != nil || cleanRel == "" {
			return fmt.Errorf("invalid path %q", p)
		}
		repoDir, _, repoFile, err := resolveOwningRepo(absRoot, cleanRel)
		if err != nil {
			return err
		}
		grouped[repoDir] = append(grouped[repoDir], repoFile)
	}
	for dir, files := range grouped {
		args := append([]string{"add", "--"}, files...)
		if _, err := runGit(dir, args...); err != nil {
			return err
		}
	}
	return nil
}

// Unstage unstages explicit workspace-relative paths, or all staged changes in repoRel (or all repos).
func Unstage(root string, paths []string, repoRel string) error {
	absRoot, _, _, err := fsapi.ResolveSafePath(root, "")
	if err != nil {
		return err
	}
	if len(paths) == 0 {
		targetDirs, err := resolveTargetRepoDirs(absRoot, repoRel)
		if err != nil {
			return err
		}
		for _, dir := range targetDirs {
			if _, err := runGit(dir, "reset", "HEAD"); err != nil {
				return err
			}
		}
		return nil
	}

	grouped := make(map[string][]string)
	for _, p := range paths {
		_, _, cleanRel, err := fsapi.ResolveSafePath(absRoot, p)
		if err != nil || cleanRel == "" {
			return fmt.Errorf("invalid path %q", p)
		}
		repoDir, _, repoFile, err := resolveOwningRepo(absRoot, cleanRel)
		if err != nil {
			return err
		}
		grouped[repoDir] = append(grouped[repoDir], repoFile)
	}
	for dir, files := range grouped {
		args := append([]string{"reset", "HEAD", "--"}, files...)
		if _, err := runGit(dir, args...); err != nil {
			return err
		}
	}
	return nil
}

func Discard(root, rel string) error {
	absRoot, absTarget, cleanRel, err := fsapi.ResolveSafePath(root, rel)
	if err != nil || cleanRel == "" {
		return errors.New("valid relative path is required")
	}
	repoDir, _, repoFile, err := resolveOwningRepo(absRoot, cleanRel)
	if err != nil {
		return err
	}
	if _, err := runGit(repoDir, "ls-files", "--error-unmatch", "--", repoFile); err == nil {
		_, err = runGit(repoDir, "checkout", "--", repoFile)
		return err
	}
	return os.Remove(absTarget)
}

// Commit commits staged changes in repoRel, or (IDEA-style) across every repo that currently has staged changes.
func Commit(root, message, repoRel string) (string, error) {
	absRoot, _, _, err := fsapi.ResolveSafePath(root, "")
	if err != nil {
		return "", err
	}
	msg := strings.TrimSpace(message)
	if msg == "" {
		return "", errors.New("commit message is required")
	}

	if strings.TrimSpace(repoRel) != "" {
		_, repoAbs, _, err := fsapi.ResolveSafePath(absRoot, repoRel)
		if err != nil {
			return "", err
		}
		out, err := runGit(repoAbs, "commit", "-m", msg)
		return strings.TrimSpace(out), err
	}

	st, err := Status(absRoot)
	if err != nil {
		return "", err
	}
	if !st.IsRepo {
		return "", errors.New("not a git repository")
	}
	if !st.IsMultiRepo {
		out, err := runGit(absRoot, "commit", "-m", msg)
		return strings.TrimSpace(out), err
	}

	var outputs []string
	committed := 0
	for _, sub := range st.Repos {
		hasStaged := false
		for _, f := range sub.Files {
			if f.Staged {
				hasStaged = true
				break
			}
		}
		if !hasStaged {
			continue
		}
		repoAbs := filepath.Join(absRoot, filepath.FromSlash(sub.RelPath))
		out, err := runGit(repoAbs, "commit", "-m", msg)
		if err != nil {
			return strings.Join(outputs, "\n"), fmt.Errorf("[%s] %w", sub.Name, err)
		}
		committed++
		outputs = append(outputs, fmt.Sprintf("[%s] %s", sub.Name, strings.TrimSpace(out)))
	}
	if committed == 0 {
		return "", errors.New("no staged changes in any repository")
	}
	return strings.Join(outputs, "\n"), nil
}

func Branches(root, repoRel string) ([]BranchInfo, error) {
	absRoot, _, _, err := fsapi.ResolveSafePath(root, "")
	if err != nil {
		return nil, err
	}
	targetDir := absRoot
	if strings.TrimSpace(repoRel) != "" {
		_, targetDir, _, err = fsapi.ResolveSafePath(absRoot, repoRel)
		if err != nil {
			return nil, err
		}
	}
	out, err := runGit(targetDir, "branch", "--format=%(HEAD)|%(refname:short)")
	if err != nil {
		return nil, err
	}
	var list []BranchInfo
	for _, line := range strings.Split(strings.TrimSpace(out), "\n") {
		if line == "" {
			continue
		}
		head, name, ok := strings.Cut(line, "|")
		if !ok {
			continue
		}
		list = append(list, BranchInfo{
			Name:    strings.TrimSpace(name),
			Current: strings.TrimSpace(head) == "*",
		})
	}
	return list, nil
}

func resolveTargetRepoDirs(absRoot, repoRel string) ([]string, error) {
	if strings.TrimSpace(repoRel) != "" {
		_, target, _, err := fsapi.ResolveSafePath(absRoot, repoRel)
		if err != nil {
			return nil, err
		}
		return []string{target}, nil
	}
	if _, err := runGit(absRoot, "rev-parse", "--is-inside-work-tree"); err == nil {
		return []string{absRoot}, nil
	}
	subs := discoverSubRepos(absRoot, 3)
	if len(subs) == 0 {
		return nil, errors.New("no git repositories found")
	}
	dirs := make([]string, 0, len(subs))
	for _, s := range subs {
		dirs = append(dirs, filepath.Join(absRoot, filepath.FromSlash(s)))
	}
	return dirs, nil
}
