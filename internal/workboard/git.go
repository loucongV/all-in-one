package workboard

import (
	"context"
	"crypto/sha256"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"slices"
	"strings"
	"time"
)

func git(ctx context.Context, root, index string, args ...string) (string, error) {
	ctx, cancel := context.WithTimeout(ctx, 60*time.Second)
	defer cancel()
	cmd := exec.CommandContext(ctx, "git", append([]string{"-C", root}, args...)...)
	cmd.Env = append(os.Environ(), "GIT_TERMINAL_PROMPT=0", "GIT_LITERAL_PATHSPECS=1")
	if index != "" {
		cmd.Env = append(cmd.Env, "GIT_INDEX_FILE="+index)
	}
	out, err := cmd.Output()
	if err != nil {
		return "", fmt.Errorf("%s · git %s 失败，请检查仓库、权限与网络 (%w)", filepath.Base(root), args[0], err)
	}
	return strings.TrimSuffix(string(out), "\n"), nil
}

func Inspect(ctx context.Context, path, branch string) (Repo, error) {
	r := Repo{Path: path}
	top, err := git(ctx, path, "", "rev-parse", "--show-toplevel")
	if err != nil || filepath.Clean(top) != filepath.Clean(path) {
		return r, fmt.Errorf("%s 不再是原 Git 工作区", path)
	}
	actual, err := git(ctx, path, "", "symbolic-ref", "--short", "HEAD")
	if err != nil {
		return r, err
	}
	if !strings.HasPrefix(branch, "aio/") || actual != branch {
		return r, fmt.Errorf("%s 当前分支 %s 不属于本任务，请使用独立的 AIO 工作区", path, actual)
	}
	r.Branch = branch
	r.Head, err = git(ctx, path, "", "rev-parse", "HEAD")
	if err != nil {
		return r, err
	}
	url, err := git(ctx, path, "", "remote", "get-url", "--push", "--all", "origin")
	if err == nil && url != "" && !strings.Contains(url, "\n") {
		r.Remote = fmt.Sprintf("%x", sha256.Sum256([]byte(url)))
	}
	return r, nil
}
func Begin(ctx context.Context, paths []string, branch string) ([]Repo, error) {
	var repos []Repo
	for _, path := range paths {
		r, err := Inspect(ctx, path, branch)
		if err != nil {
			return nil, err
		}
		changes, err := git(ctx, path, "", "status", "--porcelain", "--untracked-files=all")
		if err != nil {
			return nil, err
		}
		if changes != "" {
			return nil, fmt.Errorf("%s 存在原有修改，请先隔离或完成上一工作项", path)
		}
		repos = append(repos, r)
	}
	return repos, nil
}

func Snapshot(ctx context.Context, r Repo) (Repo, error) {
	current, err := Inspect(ctx, r.Path, r.Branch)
	if err != nil {
		return r, err
	}
	if current.Head != r.Head || current.Remote != r.Remote {
		return r, fmt.Errorf("%s 基线或 origin 已变化", r.Path)
	}
	// Stage only in a disposable index. Acceptance never changes the user's index.
	staged, err := git(ctx, r.Path, "", "diff", "--cached", "--name-only", "-z")
	if err != nil {
		return r, err
	}
	if staged != "" {
		return r, fmt.Errorf("存在手工暂存内容，暂停交付")
	}
	files, err := git(ctx, r.Path, "", "ls-files", "-z", "--modified", "--others", "--exclude-standard")
	if err != nil {
		return r, err
	}
	for _, name := range strings.Split(files, "\x00") {
		if sensitiveName(name) {
			return r, fmt.Errorf("请手动检查潜在敏感文件 %s", name)
		}
	}
	dir, err := os.MkdirTemp("", "aio-index-*")
	if err != nil {
		return r, err
	}
	defer os.RemoveAll(dir)
	index := filepath.Join(dir, "index")
	if _, err = git(ctx, r.Path, index, "read-tree", r.Head); err != nil {
		return r, err
	}
	if _, err = git(ctx, r.Path, index, "add", "-A", "--", "."); err != nil {
		return r, err
	}
	names, err := git(ctx, r.Path, index, "diff", "--cached", "--no-renames", "--name-only", "-z")
	if err != nil {
		return r, err
	}
	r.Files = nil
	if names != "" {
		r.Files = strings.Split(strings.TrimSuffix(names, "\x00"), "\x00")
	}
	for _, name := range r.Files {
		if sensitiveName(name) {
			return r, fmt.Errorf("请手动检查潜在敏感文件 %s", name)
		}
	}
	if _, err = git(ctx, r.Path, index, "diff", "--cached", "--check"); err != nil {
		return r, err
	}
	r.Digest, err = git(ctx, r.Path, index, "write-tree")
	return r, err
}

func sensitiveName(name string) bool {
	base := strings.ToLower(filepath.Base(name))
	return strings.HasPrefix(base, ".env") || has(base, ".pem", ".key", "id_rsa", "id_ed25519", "credentials", "secret", ".p12", ".npmrc", ".netrc")
}
func Verify(ctx context.Context, r Repo) error {
	if r.Commit != "" {
		c, err := Inspect(ctx, r.Path, r.Branch)
		if err != nil {
			return err
		}
		changes, err := git(ctx, r.Path, "", "status", "--porcelain", "--untracked-files=all")
		if err != nil {
			return err
		}
		if changes != "" {
			return fmt.Errorf("提交后出现了其他改动，请先核对")
		}
		if c.Head != r.Commit || c.Remote != r.Remote {
			return fmt.Errorf("已提交的分支或远端变化，请核对")
		}
		return nil
	}
	s, err := Snapshot(ctx, r)
	if err != nil {
		return err
	}
	if s.Digest != r.Digest || !slices.Equal(s.Files, r.Files) {
		return fmt.Errorf("文件已变化，需重新检查和验收")
	}
	return nil
}
func Commit(ctx context.Context, r Repo, title string) (string, error) {
	if err := Verify(ctx, r); err != nil {
		return "", err
	}
	// Only the exact verified paths may be staged, even if a new file appears.
	if _, err := git(ctx, r.Path, "", append([]string{"add", "--"}, r.Files...)...); err != nil {
		return "", err
	}
	tree, err := git(ctx, r.Path, "", "write-tree")
	if err != nil {
		return "", err
	}
	if tree != r.Digest {
		return "", fmt.Errorf("暂存内容发生变化，保留现场，请检查")
	}
	if _, err = git(ctx, r.Path, "", "commit", "-m", title); err != nil {
		return "", err
	}
	tree, err = git(ctx, r.Path, "", "rev-parse", "HEAD^{tree}")
	if err != nil || tree != r.Digest {
		return "", fmt.Errorf("提交内容变化，请核对后再推送")
	}
	return git(ctx, r.Path, "", "rev-parse", "HEAD")
}
func Push(ctx context.Context, r Repo) error {
	if r.Commit == "" || r.Remote == "" {
		return fmt.Errorf("缺少提交或唯一的 origin 推送地址")
	}
	if err := Verify(ctx, r); err != nil {
		return err
	}
	ref := "refs/heads/" + r.Branch
	remoteHead := func() (string, error) {
		out, err := git(ctx, r.Path, "", "ls-remote", "--refs", "origin", ref)
		if err != nil || out == "" {
			return "", err
		}
		return strings.Fields(out)[0], nil
	}
	url, err := git(ctx, r.Path, "", "remote", "get-url", "origin")
	if err != nil || fmt.Sprintf("%x", sha256.Sum256([]byte(url))) != r.Remote {
		return fmt.Errorf("origin 拉取和推送地址不一致")
	}
	mirror, _ := git(ctx, r.Path, "", "config", "--bool", "remote.origin.mirror")
	if mirror == "true" {
		return fmt.Errorf("拒绝镜像推送")
	}
	head, err := remoteHead()
	if err != nil {
		return err
	}
	if head == r.Commit {
		return nil
	}
	if head != "" && head != r.Head {
		return fmt.Errorf("远端分支与任务基线不一致，未推送")
	}
	if head == "" {
		// A new branch must not publish other local commits.
		refs, err := git(ctx, r.Path, "", "ls-remote", "--heads", "origin")
		if err != nil {
			return err
		}
		found := false
		for _, line := range strings.Split(refs, "\n") {
			if strings.HasPrefix(line, r.Head+"\t") {
				found = true
				break
			}
		}
		if !found {
			return fmt.Errorf("首次推送前无法确认远端基线，已保留本地提交")
		}
	}
	_, pushErr := git(ctx, r.Path, "", "push", "--no-follow-tags", "--recurse-submodules=no", "origin", r.Commit+":"+ref)
	got, err := remoteHead()
	if err == nil && got == r.Commit {
		if _, err = git(ctx, r.Path, "", "branch", "--set-upstream-to=origin/"+r.Branch, r.Branch); err != nil {
			return fmt.Errorf("远端已核对，但设置上游失败，请检查 Git 配置")
		}
		return nil
	}
	if pushErr != nil {
		return pushErr
	}
	return fmt.Errorf("推送状态未确认，请核对远端")
}

// Diff reads the immutable tree used by the verifier, even after the worktree changes.
func Diff(ctx context.Context, r Repo) (string, error) {
	if r.Digest == "" || len(r.Files) == 0 {
		return "", nil
	}
	return git(ctx, r.Path, "", "diff", "--no-ext-diff", "--no-textconv", r.Head, r.Digest)
}
