//! Cross-environment Git engine for the Code Workbench.
//!
//! Automatically detects whether a repository lives on the local host or inside a WSL
//! distribution (`\\wsl.localhost\<distro>\...`) and executes `git` in the matching
//! `ExecutionEnv` — keeping WSL repositories fast and preserving WSL SSH keys, `.gitconfig`,
//! and filemode semantics without touching Windows 9P Git performance pitfalls.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use aio_platform::env::{ExecutionEnv, detect_wsl_env_from_host_path, map_host_to_wsl_path};
use anyhow::{Context, Result, bail};

const MAX_UNTRACKED_DIFF_BYTES: u64 = 512 * 1024;
const DEFAULT_LOG_LIMIT: usize = 200;

/// Normalizes a Windows extended-length local path (`\\?\C:\foo` -> `C:\foo`) so `git.exe`
/// accepts it cleanly as a working directory.
fn normalize_local_cwd(path: &Path) -> String {
    let raw = path.to_string_lossy();
    if let Some(rest) = raw.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = raw.strip_prefix(r"\\?\") {
        rest.to_owned()
    } else {
        raw.into_owned()
    }
}

/// Identifies a Git repository root discovered inside a Code workspace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitRepoInfo {
    /// Display name (directory basename).
    pub name: String,
    /// Host-OS path to the repository root (used for file I/O and editor opening).
    pub host_root: PathBuf,
    /// Execution environment (`Local` or `Wsl { distro }`).
    pub env: ExecutionEnv,
    /// Path string inside `env` used as `cwd` when invoking `git`.
    pub env_root: String,
}

impl GitRepoInfo {
    pub fn from_host_root(host_root: PathBuf) -> Self {
        let env = detect_wsl_env_from_host_path(&host_root);
        let env_root = match &env {
            ExecutionEnv::Local => normalize_local_cwd(&host_root),
            ExecutionEnv::Wsl { distro } => {
                map_host_to_wsl_path(distro, &host_root.to_string_lossy())
            }
        };
        let name = host_root
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| host_root.to_string_lossy().into_owned());
        Self {
            name,
            host_root,
            env,
            env_root,
        }
    }

    pub fn host_file_path(&self, rel_path: &str) -> PathBuf {
        let mut out = self.host_root.clone();
        for part in rel_path.split('/') {
            if !part.is_empty() {
                out.push(part);
            }
        }
        out
    }

    async fn run_git(&self, args: &[&str]) -> Result<aio_platform::env::CommandOutput> {
        let mut full_args = Vec::with_capacity(args.len() + 2);
        // Disable octal escaping so Chinese / Unicode paths come back verbatim as UTF-8.
        full_args.push("-c");
        full_args.push("core.quotepath=false");
        full_args.extend_from_slice(args);
        self.env
            .exec("git", &full_args, Some(&self.env_root))
            .await
            .with_context(|| format!("执行 git {} 失败", args.first().copied().unwrap_or("")))
    }

    async fn run_git_checked(&self, args: &[&str]) -> Result<String> {
        let out = self.run_git(args).await?;
        if !out.success() {
            let detail = out.stderr.trim();
            let fallback = out.stdout.trim();
            let msg = if !detail.is_empty() { detail } else { fallback };
            bail!("git {} 失败: {}", args.first().copied().unwrap_or(""), msg);
        }
        Ok(out.stdout)
    }

    pub async fn load_snapshot(&self) -> Result<GitRepoSnapshot> {
        let status_out = self
            .run_git_checked(&["status", "--porcelain=v2", "--branch", "-z", "-uall"])
            .await?;
        let (branch, changes) = parse_porcelain_v2_z(&self.host_root, &status_out);

        let stashes = self.list_stashes().await.unwrap_or_default();

        Ok(GitRepoSnapshot {
            repo: self.clone(),
            branch,
            changes,
            stashes,
        })
    }

    pub async fn list_stashes(&self) -> Result<Vec<GitStashEntry>> {
        let out = self
            .run_git_checked(&["stash", "list", "--format=%gd%x1f%gs%x1f%cr"])
            .await?;
        Ok(parse_stash_list(&out))
    }

    pub async fn list_stash_files(&self, stash_ref: &str) -> Result<Vec<GitCommitFile>> {
        let out = self
            .run_git_checked(&[
                "stash",
                "show",
                "--include-untracked",
                "--name-status",
                "-z",
                stash_ref,
            ])
            .await?;
        Ok(parse_name_status_z(&out))
    }

    pub async fn diff_stash_file(&self, stash_ref: &str, rel_path: &str) -> Result<ParsedDiff> {
        self.diff_stash_file_with_options(stash_ref, rel_path, DiffOptions::default())
            .await
    }

    pub async fn diff_stash_file_with_options(
        &self,
        stash_ref: &str,
        rel_path: &str,
        opts: DiffOptions,
    ) -> Result<ParsedDiff> {
        let mut args = vec!["diff", "--no-color", "-U1000000"];
        if opts.ignore_whitespace {
            args.push("-w");
        }
        let parent_ref = format!("{stash_ref}^1");
        args.push(&parent_ref);
        args.push(stash_ref);
        args.push("--");
        args.push(rel_path);
        let out = self.run_git(&args).await?;
        if out.success() && !out.stdout.trim().is_empty() {
            let mut parsed = parse_unified_diff(&out.stdout);
            parsed.left_label = format!("{stash_ref} 基准");
            parsed.right_label = stash_ref.to_owned();
            return Ok(parsed);
        }
        // Fallback for untracked files saved in the 3rd stash parent (`stash@{n}^3`).
        let untracked = self
            .run_git(&["show", &format!("{stash_ref}^3:{rel_path}")])
            .await?;
        if untracked.success() {
            let mut parsed = synthesize_added_file_diff(rel_path, &untracked.stdout);
            parsed.left_label = "新文件".to_owned();
            parsed.right_label = stash_ref.to_owned();
            return Ok(parsed);
        }
        Ok(ParsedDiff::empty())
    }

    pub async fn diff_working_file(
        &self,
        rel_path: &str,
        kind: GitFileKind,
    ) -> Result<ParsedDiff> {
        self.diff_working_file_with_options(rel_path, kind, DiffOptions::default())
            .await
    }

    pub async fn diff_working_file_with_options(
        &self,
        rel_path: &str,
        kind: GitFileKind,
        opts: DiffOptions,
    ) -> Result<ParsedDiff> {
        if kind == GitFileKind::Untracked {
            let full = self.host_file_path(rel_path);
            let meta = std::fs::metadata(&full)
                .with_context(|| format!("无法读取未跟踪文件: {}", full.display()))?;
            if meta.len() > MAX_UNTRACKED_DIFF_BYTES {
                bail!("文件过大（超过 512 KB），请直接打开源文件查看");
            }
            let bytes = std::fs::read(&full)
                .with_context(|| format!("读取文件失败: {}", full.display()))?;
            if bytes.contains(&0) {
                return Ok(ParsedDiff::binary());
            }
            let text = String::from_utf8_lossy(&bytes);
            let mut parsed = synthesize_added_file_diff(rel_path, &text);
            parsed.left_label = "未跟踪文件".to_owned();
            parsed.right_label = "当前工作区".to_owned();
            return Ok(parsed);
        }

        // Diff against HEAD when repo has at least one commit; otherwise diff staged index.
        let head_short = self
            .run_git(&["rev-parse", "--short", "HEAD"])
            .await
            .ok()
            .filter(|o| o.success())
            .map(|o| o.stdout.trim().to_owned())
            .filter(|s| !s.is_empty());

        let mut args = vec!["diff", "--no-color", "-U1000000"];
        if opts.ignore_whitespace {
            args.push("-w");
        }
        if head_short.is_some() {
            args.push("HEAD");
        } else {
            args.push("--cached");
        }
        args.push("--");
        args.push(rel_path);

        let out = self.run_git(&args).await?;
        if !out.success() {
            bail!("获取 Diff 失败: {}", out.stderr.trim());
        }
        let left_label = head_short
            .map(|sha| format!("HEAD · {sha}"))
            .unwrap_or_else(|| "暂存区基准".to_owned());
        if out.stdout.trim().is_empty() && kind == GitFileKind::Added {
            let full = self.host_file_path(rel_path);
            if let Ok(bytes) = std::fs::read(&full) {
                if bytes.contains(&0) {
                    return Ok(ParsedDiff::binary());
                }
                let mut parsed =
                    synthesize_added_file_diff(rel_path, &String::from_utf8_lossy(&bytes));
                parsed.left_label = left_label;
                parsed.right_label = "当前工作区".to_owned();
                return Ok(parsed);
            }
        }
        let mut parsed = parse_unified_diff(&out.stdout);
        parsed.left_label = left_label;
        parsed.right_label = "当前工作区".to_owned();
        Ok(parsed)
    }

    /// Reverts a single diff hunk in the working tree back to the left (HEAD) version,
    /// matching IntelliJ IDEA's center-gutter `>>` hunk revert action.
    pub async fn revert_working_hunk(&self, rel_path: &str, hunk: &DiffHunk) -> Result<()> {
        let full = self.host_file_path(rel_path);
        let current = std::fs::read_to_string(&full)
            .with_context(|| format!("读取文件失败: {}", full.display()))?;
        let updated = revert_hunk_in_text(&current, hunk)?;
        std::fs::write(&full, updated)
            .with_context(|| format!("写回文件失败: {}", full.display()))?;
        Ok(())
    }

    pub async fn rollback_files(&self, entries: &[GitChangeEntry]) -> Result<()> {
        if entries.is_empty() {
            return Ok(());
        }
        let mut tracked_paths: Vec<&str> = Vec::new();
        let mut untracked_paths: Vec<&str> = Vec::new();
        let mut added_only_paths: Vec<&str> = Vec::new();

        for entry in entries {
            if entry.is_untracked_only() {
                untracked_paths.push(entry.rel_path.as_str());
            } else if entry.staged == Some(GitFileKind::Added) && entry.unstaged.is_none() {
                added_only_paths.push(entry.rel_path.as_str());
            } else {
                tracked_paths.push(entry.rel_path.as_str());
            }
        }

        if !added_only_paths.is_empty() {
            let mut args = vec!["reset", "HEAD", "--"];
            args.extend_from_slice(&added_only_paths);
            let _ = self.run_git(&args).await;
            for rel in &added_only_paths {
                let p = self.host_file_path(rel);
                if p.exists() {
                    let _ = std::fs::remove_file(&p);
                }
            }
        }

        if !tracked_paths.is_empty() {
            let mut args = vec![
                "restore",
                "--source=HEAD",
                "--staged",
                "--worktree",
                "--",
            ];
            args.extend_from_slice(&tracked_paths);
            let res = self.run_git(&args).await?;
            if !res.success() {
                // Fallback for older Git versions without `git restore`.
                let mut reset_args = vec!["reset", "HEAD", "--"];
                reset_args.extend_from_slice(&tracked_paths);
                let _ = self.run_git(&reset_args).await;
                let mut co_args = vec!["checkout", "--"];
                co_args.extend_from_slice(&tracked_paths);
                self.run_git_checked(&co_args).await?;
            }
        }

        for rel in untracked_paths {
            let p = self.host_file_path(rel);
            if p.is_dir() {
                std::fs::remove_dir_all(&p)
                    .with_context(|| format!("删除未跟踪目录失败: {}", p.display()))?;
            } else if p.exists() {
                std::fs::remove_file(&p)
                    .with_context(|| format!("删除未跟踪文件失败: {}", p.display()))?;
            }
        }

        Ok(())
    }

    /// Commits only the selected paths (IDEA Commit panel semantics).
    ///
    /// When `amend` is true and `selected_paths` is empty, amends the previous commit's message.
    pub async fn commit(
        &self,
        selected_paths: &[String],
        message: &str,
        amend: bool,
    ) -> Result<String> {
        let trimmed = message.trim();
        if trimmed.is_empty() {
            bail!("请先输入提交说明");
        }
        if selected_paths.is_empty() && !amend {
            bail!("请至少勾选一个要提交的文件");
        }

        if !selected_paths.is_empty() {
            // Stage selected paths (including untracked/deleted) first so `--only` commits
            // the exact checked subset while leaving unchecked modifications untouched.
            let mut add_args: Vec<&str> = vec!["add", "-A", "--"];
            for p in selected_paths {
                add_args.push(p.as_str());
            }
            self.run_git_checked(&add_args).await?;
        }

        let mut commit_args: Vec<&str> = vec!["commit", "-m", trimmed];
        if amend {
            commit_args.push("--amend");
        }
        if !selected_paths.is_empty() {
            commit_args.push("--only");
            commit_args.push("--");
            for p in selected_paths {
                commit_args.push(p.as_str());
            }
        }

        let out = self.run_git_checked(&commit_args).await?;
        Ok(out
            .lines()
            .next()
            .unwrap_or("提交成功")
            .trim()
            .to_owned())
    }

    pub async fn stash_save(
        &self,
        message: &str,
        selected_paths: &[String],
        include_untracked: bool,
    ) -> Result<String> {
        let mut args: Vec<&str> = vec!["stash", "push"];
        if include_untracked {
            args.push("--include-untracked");
        }
        let trimmed = message.trim();
        if !trimmed.is_empty() {
            args.push("-m");
            args.push(trimmed);
        }
        if !selected_paths.is_empty() {
            args.push("--");
            for p in selected_paths {
                args.push(p.as_str());
            }
        }
        let out = self.run_git_checked(&args).await?;
        Ok(out.trim().to_owned())
    }

    pub async fn stash_apply(&self, stash_ref: &str) -> Result<String> {
        let out = self.run_git_checked(&["stash", "apply", stash_ref]).await?;
        Ok(out.trim().to_owned())
    }

    pub async fn stash_pop(&self, stash_ref: &str) -> Result<String> {
        let out = self.run_git_checked(&["stash", "pop", stash_ref]).await?;
        Ok(out.trim().to_owned())
    }

    pub async fn stash_drop(&self, stash_ref: &str) -> Result<String> {
        let out = self.run_git_checked(&["stash", "drop", stash_ref]).await?;
        Ok(out.trim().to_owned())
    }

    pub async fn list_branches(&self) -> Result<Vec<GitBranchItem>> {
        let out = self
            .run_git_checked(&[
                "for-each-ref",
                "--sort=-committerdate",
                "--format=%(HEAD)%09%(refname)%09%(refname:short)%09%(upstream:short)%09%(upstream:track)%09%(contents:subject)",
                "refs/heads",
                "refs/remotes",
            ])
            .await?;
        Ok(parse_branch_list(&out))
    }

    pub async fn checkout_branch(&self, name: &str, is_remote: bool) -> Result<String> {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            bail!("分支名称不能为空");
        }
        let out = if is_remote {
            // Try tracking checkout; if local branch already exists, check it out directly.
            let local_name = trimmed
                .split_once('/')
                .map(|(_, rest)| rest)
                .unwrap_or(trimmed);
            let res = self.run_git(&["checkout", "-t", trimmed]).await?;
            if res.success() {
                res.stdout
            } else {
                self.run_git_checked(&["checkout", local_name]).await?
            }
        } else {
            self.run_git_checked(&["checkout", trimmed]).await?
        };
        Ok(out.trim().to_owned())
    }

    pub async fn create_branch(&self, name: &str, checkout: bool) -> Result<String> {
        self.create_branch_with_options(name, None, checkout, false)
            .await
    }

    pub async fn create_branch_from(
        &self,
        name: &str,
        start_point: &str,
        checkout: bool,
    ) -> Result<String> {
        let base = start_point.trim();
        self.create_branch_with_options(name, (!base.is_empty()).then_some(base), checkout, false)
            .await
    }

    pub async fn create_branch_with_options(
        &self,
        name: &str,
        start_point: Option<&str>,
        checkout: bool,
        overwrite: bool,
    ) -> Result<String> {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            bail!("新分支名称不能为空");
        }
        let base = start_point.map(str::trim).filter(|s| !s.is_empty());
        let mut args: Vec<&str> = match (checkout, overwrite) {
            (true, true) => vec!["checkout", "-B", trimmed],
            (true, false) => vec!["checkout", "-b", trimmed],
            (false, true) => vec!["branch", "-f", trimmed],
            (false, false) => vec!["branch", trimmed],
        };
        if let Some(base) = base {
            args.push(base);
        }
        let out = self.run_git_checked(&args).await?;
        Ok(out.trim().to_owned())
    }

    pub async fn checkout_revision(&self, rev: &str) -> Result<String> {
        let trimmed = rev.trim();
        if trimmed.is_empty() {
            bail!("请输入标签、分支或提交哈希");
        }
        let out = self.run_git_checked(&["checkout", trimmed]).await?;
        Ok(out.trim().to_owned())
    }

    pub async fn merge_branch(&self, name: &str) -> Result<String> {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            bail!("要合并的分支名不能为空");
        }
        let out = self.run_git_checked(&["merge", trimmed]).await?;
        Ok(out.trim().to_owned())
    }

    pub async fn rebase_onto(&self, target: &str) -> Result<String> {
        let trimmed = target.trim();
        if trimmed.is_empty() {
            bail!("变基目标分支不能为空");
        }
        let out = self.run_git_checked(&["rebase", trimmed]).await?;
        Ok(out.trim().to_owned())
    }

    pub async fn delete_branch(&self, name: &str, force: bool) -> Result<String> {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            bail!("要删除的分支名不能为空");
        }
        let flag = if force { "-D" } else { "-d" };
        let out = self.run_git_checked(&["branch", flag, trimmed]).await?;
        Ok(out.trim().to_owned())
    }

    pub async fn delete_remote_branch(&self, remote_ref: &str) -> Result<String> {
        let trimmed = remote_ref.trim();
        let Some((remote, branch)) = trimmed.split_once('/') else {
            bail!("无效的远程分支格式：{trimmed}");
        };
        if remote.is_empty() || branch.is_empty() {
            bail!("无效的远程分支格式：{trimmed}");
        }
        let out = self
            .run_git_checked(&["push", remote, "--delete", branch])
            .await?;
        Ok(out.trim().to_owned())
    }

    pub async fn fetch(&self) -> Result<String> {
        let out = self.run_git_checked(&["fetch", "--all", "--prune"]).await?;
        Ok(out.trim().to_owned())
    }

    pub async fn pull(&self) -> Result<String> {
        let out = self.run_git_checked(&["pull", "--ff-only"]).await;
        match out {
            Ok(s) => Ok(s.trim().to_owned()),
            Err(_) => {
                let s = self.run_git_checked(&["pull"]).await?;
                Ok(s.trim().to_owned())
            }
        }
    }

    pub async fn push(&self) -> Result<String> {
        let out = self.run_git(&["push"]).await?;
        if out.success() {
            let msg = if !out.stderr.trim().is_empty() {
                out.stderr.trim()
            } else {
                out.stdout.trim()
            };
            return Ok(msg.to_owned());
        }
        // If the current branch has no upstream yet, set upstream to `origin/<branch>` automatically
        // (matching IDEA's Push dialog default behavior for new branches).
        let stderr = out.stderr.trim();
        if stderr.contains("has no upstream branch") || stderr.contains("set-upstream") {
            let branch = self
                .run_git_checked(&["rev-parse", "--abbrev-ref", "HEAD"])
                .await?;
            let branch = branch.trim();
            if !branch.is_empty() && branch != "HEAD" {
                let pushed = self
                    .run_git_checked(&["push", "-u", "origin", branch])
                    .await?;
                return Ok(pushed.trim().to_owned());
            }
        }
        bail!("git push 失败: {stderr}");
    }

    pub async fn load_log(
        &self,
        query: Option<&str>,
        all_branches: bool,
        limit: Option<usize>,
    ) -> Result<Vec<GitCommitEntry>> {
        self.load_log_for_branch(None, query, all_branches, limit)
            .await
    }

    pub async fn load_log_for_branch(
        &self,
        branch: Option<&str>,
        query: Option<&str>,
        all_branches: bool,
        limit: Option<usize>,
    ) -> Result<Vec<GitCommitEntry>> {
        let max = limit.unwrap_or(DEFAULT_LOG_LIMIT).to_string();
        let max_arg = format!("-n{max}");
        let mut args: Vec<&str> = vec![
            "log",
            &max_arg,
            "--format=%H%x1f%h%x1f%P%x1f%D%x1f%s%x1f%an%x1f%cr%x1f%ct",
        ];
        if let Some(br) = branch.map(str::trim).filter(|s| !s.is_empty()) {
            args.push(br);
        } else if all_branches {
            args.push("--all");
        }
        let grep_arg: String;
        if let Some(q) = query.map(str::trim).filter(|s| !s.is_empty()) {
            args.push("--regexp-ignore-case");
            grep_arg = format!("--grep={q}");
            args.push(&grep_arg);
        }
        let out = self.run_git(&args).await?;
        if !out.success() {
            // Unborn repository (no commits yet) returns non-zero on `git log`.
            if out.stderr.contains("does not have any commits yet")
                || out.stderr.contains("unknown revision")
            {
                return Ok(Vec::new());
            }
            bail!("获取提交历史失败: {}", out.stderr.trim());
        }
        Ok(parse_git_log(&out.stdout))
    }

    pub async fn load_commit_files(&self, hash: &str) -> Result<Vec<GitCommitFile>> {
        let out = self
            .run_git_checked(&[
                "diff-tree",
                "--no-commit-id",
                "--name-status",
                "-r",
                "--root",
                "-z",
                hash,
            ])
            .await?;
        Ok(parse_name_status_z(&out))
    }

    pub async fn diff_commit_file(&self, hash: &str, rel_path: &str) -> Result<ParsedDiff> {
        self.diff_commit_file_with_options(hash, rel_path, DiffOptions::default())
            .await
    }

    pub async fn diff_commit_file_with_options(
        &self,
        hash: &str,
        rel_path: &str,
        opts: DiffOptions,
    ) -> Result<ParsedDiff> {
        let mut args = vec!["show", "--no-color", "--format=", "-U1000000"];
        if opts.ignore_whitespace {
            args.push("-w");
        }
        args.push(hash);
        args.push("--");
        args.push(rel_path);
        let out = self.run_git_checked(&args).await?;
        let short_cur = hash.get(..7).unwrap_or(hash);
        let parent_short = self
            .run_git(&["rev-parse", "--short", &format!("{hash}^1")])
            .await
            .ok()
            .filter(|o| o.success())
            .map(|o| o.stdout.trim().to_owned())
            .filter(|s| !s.is_empty());
        let mut parsed = parse_unified_diff(&out);
        parsed.left_label = parent_short.unwrap_or_else(|| "初始提交前".to_owned());
        parsed.right_label = short_cur.to_owned();
        Ok(parsed)
    }
}

/// Discovers Git repositories inside a Code workspace directory:
/// 1. If `workspace_root` itself contains `.git` -> single repository.
/// 2. Else checks immediate non-hidden child directories containing `.git` (multi-repo workspace).
/// 3. Else walks up ancestors looking for a parent `.git` (when user opens a subfolder of a repo).
pub fn discover_git_repos(workspace_root: &Path) -> Vec<GitRepoInfo> {
    if workspace_root.join(".git").exists() {
        return vec![GitRepoInfo::from_host_root(workspace_root.to_path_buf())];
    }

    let mut child_repos = Vec::new();
    if let Ok(entries) = std::fs::read_dir(workspace_root) {
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            if name.starts_with('.') {
                continue;
            }
            if path.join(".git").exists() {
                child_repos.push(GitRepoInfo::from_host_root(path));
            }
        }
    }
    if !child_repos.is_empty() {
        child_repos.sort_by_key(|r| r.name.to_lowercase());
        return child_repos;
    }

    let mut cur = workspace_root.parent();
    while let Some(dir) = cur {
        if dir.join(".git").exists() {
            return vec![GitRepoInfo::from_host_root(dir.to_path_buf())];
        }
        cur = dir.parent();
    }

    Vec::new()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GitFileKind {
    Modified,
    Added,
    Deleted,
    Renamed,
    Copied,
    Untracked,
    Conflicted,
}

impl GitFileKind {
    pub fn short_code(self) -> &'static str {
        match self {
            Self::Modified => "M",
            Self::Added => "A",
            Self::Deleted => "D",
            Self::Renamed => "R",
            Self::Copied => "C",
            Self::Untracked => "U",
            Self::Conflicted => "!",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Modified => "已修改",
            Self::Added => "新增",
            Self::Deleted => "已删除",
            Self::Renamed => "重命名",
            Self::Copied => "已复制",
            Self::Untracked => "未跟踪",
            Self::Conflicted => "冲突",
        }
    }

    fn from_status_char(ch: char) -> Option<Self> {
        match ch {
            'M' | 'T' => Some(Self::Modified),
            'A' => Some(Self::Added),
            'D' => Some(Self::Deleted),
            'R' => Some(Self::Renamed),
            'C' => Some(Self::Copied),
            'U' => Some(Self::Conflicted),
            '?' => Some(Self::Untracked),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitChangeEntry {
    pub repo_root: PathBuf,
    pub rel_path: String,
    pub orig_path: Option<String>,
    pub staged: Option<GitFileKind>,
    pub unstaged: Option<GitFileKind>,
}

impl GitChangeEntry {
    pub fn primary_kind(&self) -> GitFileKind {
        if self.staged == Some(GitFileKind::Conflicted)
            || self.unstaged == Some(GitFileKind::Conflicted)
        {
            return GitFileKind::Conflicted;
        }
        self.unstaged
            .or(self.staged)
            .unwrap_or(GitFileKind::Modified)
    }

    pub fn is_untracked_only(&self) -> bool {
        self.staged.is_none() && self.unstaged == Some(GitFileKind::Untracked)
    }

    pub fn file_name(&self) -> &str {
        self.rel_path
            .rsplit('/')
            .next()
            .unwrap_or(self.rel_path.as_str())
    }

    pub fn parent_dir(&self) -> Option<&str> {
        self.rel_path
            .rsplit_once('/')
            .map(|(dir, _)| dir)
            .filter(|d| !d.is_empty())
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GitBranchSummary {
    pub head: Option<String>,
    pub head_oid: Option<String>,
    pub upstream: Option<String>,
    pub ahead: u32,
    pub behind: u32,
    pub is_detached: bool,
}

impl GitBranchSummary {
    pub fn display_name(&self) -> String {
        if let Some(ref h) = self.head {
            h.clone()
        } else if let Some(ref oid) = self.head_oid {
            let short = oid.get(..7).unwrap_or(oid.as_str());
            format!("HEAD ({short})")
        } else {
            "HEAD".to_owned()
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitBranchItem {
    pub name: String,
    pub full_ref: String,
    pub is_current: bool,
    pub is_remote: bool,
    pub upstream: Option<String>,
    pub ahead: u32,
    pub behind: u32,
    pub commit_summary: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitStashEntry {
    pub index: usize,
    pub reference: String,
    pub message: String,
    pub branch: Option<String>,
    pub relative_time: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitCommitEntry {
    pub hash: String,
    pub short_hash: String,
    pub parents: Vec<String>,
    pub refs: Vec<String>,
    pub subject: String,
    pub author: String,
    pub relative_time: String,
    pub timestamp: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitCommitFile {
    pub status: GitFileKind,
    pub rel_path: String,
    pub orig_path: Option<String>,
}

impl GitCommitFile {
    pub fn file_name(&self) -> &str {
        self.rel_path
            .rsplit('/')
            .next()
            .unwrap_or(self.rel_path.as_str())
    }

    pub fn parent_dir(&self) -> Option<&str> {
        self.rel_path
            .rsplit_once('/')
            .map(|(dir, _)| dir)
            .filter(|d| !d.is_empty())
    }
}

#[derive(Debug, Clone)]
pub struct GitRepoSnapshot {
    pub repo: GitRepoInfo,
    pub branch: GitBranchSummary,
    pub changes: Vec<GitChangeEntry>,
    pub stashes: Vec<GitStashEntry>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DiffOptions {
    pub ignore_whitespace: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffLineKind {
    Context,
    Added,
    Deleted,
    Modified,
    Header,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffHunkKind {
    Modified,
    Added,
    Deleted,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffHunk {
    pub id: usize,
    pub kind: DiffHunkKind,
    /// 1-based start line in the old (left) file (0 when inserted before line 1).
    pub old_start_line: u32,
    pub old_line_count: u32,
    /// 1-based start line in the new (right) file (0 when deleted before line 1).
    pub new_start_line: u32,
    pub new_line_count: u32,
    /// Original left-side lines used to revert this hunk in-place.
    pub old_lines: Vec<String>,
    /// Row range inside `ParsedDiff::side_by_side`.
    pub sbs_row_range: std::ops::Range<usize>,
    /// Row range inside `ParsedDiff::unified`.
    pub uni_row_range: std::ops::Range<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnifiedDiffRow {
    pub kind: DiffLineKind,
    pub old_line: Option<u32>,
    pub new_line: Option<u32>,
    pub text: String,
    pub inline_highlights: Vec<std::ops::Range<usize>>,
    pub hunk_id: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SideBySideCell {
    pub line_no: Option<u32>,
    pub kind: DiffLineKind,
    pub text: String,
    pub inline_highlights: Vec<std::ops::Range<usize>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SideBySideRow {
    HunkHeader(String),
    Pair {
        left: Option<SideBySideCell>,
        right: Option<SideBySideCell>,
        hunk_id: Option<usize>,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ParsedDiff {
    pub unified: Vec<UnifiedDiffRow>,
    pub side_by_side: Vec<SideBySideRow>,
    pub hunks: Vec<DiffHunk>,
    pub left_label: String,
    pub right_label: String,
    pub additions: usize,
    pub deletions: usize,
    pub is_binary: bool,
}

impl ParsedDiff {
    pub fn empty() -> Self {
        Self::default()
    }

    pub fn binary() -> Self {
        Self {
            is_binary: true,
            ..Self::default()
        }
    }

    pub fn is_empty(&self) -> bool {
        !self.is_binary && self.unified.is_empty()
    }
}

fn parse_porcelain_v2_z(repo_root: &Path, stdout: &str) -> (GitBranchSummary, Vec<GitChangeEntry>) {
    let mut branch = GitBranchSummary::default();
    let mut changes = Vec::new();
    let tokens: Vec<&str> = stdout.split('\0').collect();
    let mut i = 0usize;

    while i < tokens.len() {
        let entry = tokens[i];
        i += 1;
        if entry.is_empty() {
            continue;
        }
        if let Some(rest) = entry.strip_prefix("# ") {
            if let Some(oid) = rest.strip_prefix("branch.oid ") {
                if oid != "(initial)" {
                    branch.head_oid = Some(oid.to_owned());
                }
            } else if let Some(head) = rest.strip_prefix("branch.head ") {
                if head == "(detached)" {
                    branch.is_detached = true;
                } else {
                    branch.head = Some(head.to_owned());
                }
            } else if let Some(up) = rest.strip_prefix("branch.upstream ") {
                branch.upstream = Some(up.to_owned());
            } else if let Some(ab) = rest.strip_prefix("branch.ab ") {
                for part in ab.split_whitespace() {
                    if let Some(a) = part.strip_prefix('+') {
                        branch.ahead = a.parse().unwrap_or(0);
                    } else if let Some(b) = part.strip_prefix('-') {
                        branch.behind = b.parse().unwrap_or(0);
                    }
                }
            }
            continue;
        }

        if let Some(rest) = entry.strip_prefix("1 ") {
            // `1 XY sub mH mI mW hH hI path` (8 space-separated fields before path)
            if let Some((xy, rel_path)) = split_porcelain_v2_ordinary(rest) {
                let mut chars = xy.chars();
                let x = chars.next().unwrap_or('.');
                let y = chars.next().unwrap_or('.');
                changes.push(GitChangeEntry {
                    repo_root: repo_root.to_path_buf(),
                    rel_path: rel_path.to_owned(),
                    orig_path: None,
                    staged: GitFileKind::from_status_char(x),
                    unstaged: GitFileKind::from_status_char(y),
                });
            }
        } else if let Some(rest) = entry.strip_prefix("2 ") {
            // `2 XY sub mH mI mW hH hI Xscore path\0origPath` (9 fields before path)
            let orig_path = tokens.get(i).copied().filter(|s| !s.is_empty());
            if orig_path.is_some() {
                i += 1;
            }
            if let Some((xy, rel_path)) = split_porcelain_v2_renamed(rest) {
                let mut chars = xy.chars();
                let x = chars.next().unwrap_or('.');
                let y = chars.next().unwrap_or('.');
                changes.push(GitChangeEntry {
                    repo_root: repo_root.to_path_buf(),
                    rel_path: rel_path.to_owned(),
                    orig_path: orig_path.map(ToOwned::to_owned),
                    staged: GitFileKind::from_status_char(x),
                    unstaged: GitFileKind::from_status_char(y),
                });
            }
        } else if let Some(rest) = entry.strip_prefix("u ") {
            // Unmerged entry: `u XY sub m1 m2 m3 mW h1 h2 h3 path` (10 fields before path)
            if let Some(rel_path) = nth_space_tail(rest, 9) {
                changes.push(GitChangeEntry {
                    repo_root: repo_root.to_path_buf(),
                    rel_path: rel_path.to_owned(),
                    orig_path: None,
                    staged: Some(GitFileKind::Conflicted),
                    unstaged: Some(GitFileKind::Conflicted),
                });
            }
        } else if let Some(rel_path) = entry.strip_prefix("? ") {
            changes.push(GitChangeEntry {
                repo_root: repo_root.to_path_buf(),
                rel_path: rel_path.to_owned(),
                orig_path: None,
                staged: None,
                unstaged: Some(GitFileKind::Untracked),
            });
        }
    }

    // Deduplicate and keep stable alphabetical order within tracked / untracked groups.
    let mut seen = HashSet::new();
    changes.retain(|c| seen.insert(c.rel_path.clone()));
    changes.sort_by(|a, b| {
        a.is_untracked_only()
            .cmp(&b.is_untracked_only())
            .then_with(|| a.rel_path.cmp(&b.rel_path))
    });

    (branch, changes)
}

fn split_porcelain_v2_ordinary(rest: &str) -> Option<(&str, &str)> {
    let xy = rest.split_whitespace().next()?;
    let path = nth_space_tail(rest, 7)?;
    Some((xy, path))
}

fn split_porcelain_v2_renamed(rest: &str) -> Option<(&str, &str)> {
    let xy = rest.split_whitespace().next()?;
    let path = nth_space_tail(rest, 8)?;
    Some((xy, path))
}

fn nth_space_tail(s: &str, spaces_to_skip: usize) -> Option<&str> {
    let mut count = 0usize;
    for (idx, b) in s.bytes().enumerate() {
        if b == b' ' {
            count += 1;
            if count == spaces_to_skip {
                return s.get(idx + 1..);
            }
        }
    }
    None
}

fn parse_stash_list(stdout: &str) -> Vec<GitStashEntry> {
    stdout
        .lines()
        .enumerate()
        .filter_map(|(idx, line)| {
            let mut parts = line.split('\x1f');
            let reference = parts.next()?.trim();
            if reference.is_empty() {
                return None;
            }
            let raw_msg = parts.next().unwrap_or("").trim();
            let relative_time = parts.next().unwrap_or("").trim().to_owned();
            let (branch, message) = parse_stash_subject(raw_msg);
            Some(GitStashEntry {
                index: idx,
                reference: reference.to_owned(),
                message,
                branch,
                relative_time,
            })
        })
        .collect()
}

fn parse_stash_subject(raw: &str) -> (Option<String>, String) {
    // Standard git stash subjects: `WIP on <branch>: <hash> <msg>` or `On <branch>: <msg>`.
    for prefix in ["WIP on ", "On "] {
        if let Some(after) = raw.strip_prefix(prefix)
            && let Some((branch, msg)) = after.split_once(':')
        {
            let b = branch.trim();
            let m = msg.trim();
            return (
                (!b.is_empty()).then(|| b.to_owned()),
                if m.is_empty() {
                    raw.to_owned()
                } else {
                    m.to_owned()
                },
            );
        }
    }
    (None, raw.to_owned())
}

fn parse_branch_list(stdout: &str) -> Vec<GitBranchItem> {
    let mut items = Vec::new();
    for line in stdout.lines() {
        if line.trim().is_empty() {
            continue;
        }
        let mut parts = line.split('\t');
        let head_marker = parts.next().unwrap_or("");
        let full_ref = parts.next().unwrap_or("").trim();
        let short_name = parts.next().unwrap_or("").trim();
        let upstream = parts
            .next()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);
        let track = parts.next().unwrap_or("");
        let subject = parts.next().unwrap_or("").trim().to_owned();

        if short_name.is_empty() || full_ref.ends_with("/HEAD") {
            continue;
        }
        let is_remote = full_ref.starts_with("refs/remotes/");
        let (ahead, behind) = parse_upstream_track(track);
        items.push(GitBranchItem {
            name: short_name.to_owned(),
            full_ref: full_ref.to_owned(),
            is_current: head_marker.trim() == "*",
            is_remote,
            upstream,
            ahead,
            behind,
            commit_summary: subject,
        });
    }
    // Current branch first, then local branches, then remote branches.
    items.sort_by(|a, b| {
        b.is_current
            .cmp(&a.is_current)
            .then_with(|| a.is_remote.cmp(&b.is_remote))
    });
    items
}

fn parse_upstream_track(track: &str) -> (u32, u32) {
    let inner = track
        .trim()
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or("");
    let mut ahead = 0u32;
    let mut behind = 0u32;
    for part in inner.split(',') {
        let p = part.trim();
        if let Some(n) = p.strip_prefix("ahead ") {
            ahead = n.trim().parse().unwrap_or(0);
        } else if let Some(n) = p.strip_prefix("behind ") {
            behind = n.trim().parse().unwrap_or(0);
        }
    }
    (ahead, behind)
}

fn parse_git_log(stdout: &str) -> Vec<GitCommitEntry> {
    stdout
        .lines()
        .filter_map(|line| {
            let mut parts = line.split('\x1f');
            let hash = parts.next()?.trim();
            if hash.is_empty() {
                return None;
            }
            let short_hash = parts.next().unwrap_or("").trim().to_owned();
            let parents = parts
                .next()
                .unwrap_or("")
                .split_whitespace()
                .map(ToOwned::to_owned)
                .collect();
            let refs = parts
                .next()
                .unwrap_or("")
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned)
                .collect();
            let subject = parts.next().unwrap_or("").trim().to_owned();
            let author = parts.next().unwrap_or("").trim().to_owned();
            let relative_time = parts.next().unwrap_or("").trim().to_owned();
            let timestamp = parts.next().unwrap_or("0").trim().parse().unwrap_or(0);
            Some(GitCommitEntry {
                hash: hash.to_owned(),
                short_hash,
                parents,
                refs,
                subject,
                author,
                relative_time,
                timestamp,
            })
        })
        .collect()
}

fn parse_name_status_z(stdout: &str) -> Vec<GitCommitFile> {
    let tokens: Vec<&str> = stdout.split('\0').collect();
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < tokens.len() {
        let status_tok = tokens[i];
        i += 1;
        if status_tok.is_empty() {
            continue;
        }
        let first = status_tok.chars().next().unwrap_or('M');
        let status = GitFileKind::from_status_char(first).unwrap_or(GitFileKind::Modified);
        if matches!(status, GitFileKind::Renamed | GitFileKind::Copied) {
            let Some(orig) = tokens.get(i).copied() else {
                break;
            };
            i += 1;
            let Some(new_path) = tokens.get(i).copied() else {
                break;
            };
            i += 1;
            out.push(GitCommitFile {
                status,
                rel_path: new_path.to_owned(),
                orig_path: Some(orig.to_owned()),
            });
        } else {
            let Some(path) = tokens.get(i).copied() else {
                break;
            };
            i += 1;
            out.push(GitCommitFile {
                status,
                rel_path: path.to_owned(),
                orig_path: None,
            });
        }
    }
    out
}

pub fn synthesize_added_file_diff(rel_path: &str, content: &str) -> ParsedDiff {
    let mut unified = Vec::new();
    let mut side_by_side = Vec::new();
    let lines: Vec<&str> = content.lines().collect();
    let header = format!("@@ -0,0 +1,{} @@ {}", lines.len(), rel_path);
    unified.push(UnifiedDiffRow {
        kind: DiffLineKind::Header,
        old_line: None,
        new_line: None,
        text: header.clone(),
        inline_highlights: Vec::new(),
        hunk_id: None,
    });
    side_by_side.push(SideBySideRow::HunkHeader(header));

    let sbs_start = side_by_side.len();
    let uni_start = unified.len();
    let hunk_id = (!lines.is_empty()).then_some(0);
    for (idx, line) in lines.iter().enumerate() {
        let line_no = (idx + 1) as u32;
        let text = (*line).to_owned();
        unified.push(UnifiedDiffRow {
            kind: DiffLineKind::Added,
            old_line: None,
            new_line: Some(line_no),
            text: text.clone(),
            inline_highlights: Vec::new(),
            hunk_id,
        });
        side_by_side.push(SideBySideRow::Pair {
            left: None,
            right: Some(SideBySideCell {
                line_no: Some(line_no),
                kind: DiffLineKind::Added,
                text,
                inline_highlights: Vec::new(),
            }),
            hunk_id,
        });
    }
    let hunks = if lines.is_empty() {
        Vec::new()
    } else {
        vec![DiffHunk {
            id: 0,
            kind: DiffHunkKind::Added,
            old_start_line: 0,
            old_line_count: 0,
            new_start_line: 1,
            new_line_count: lines.len() as u32,
            old_lines: Vec::new(),
            sbs_row_range: sbs_start..side_by_side.len(),
            uni_row_range: uni_start..unified.len(),
        }]
    };

    ParsedDiff {
        additions: lines.len(),
        deletions: 0,
        unified,
        side_by_side,
        hunks,
        left_label: String::new(),
        right_label: String::new(),
        is_binary: false,
    }
}

/// Parses `git diff --no-color` output into synchronized Unified and Side-by-Side rows,
/// classifying paired edits as `Modified` with word/token-level inline diff highlights and
/// recording structured `DiffHunk`s for navigation, minimap markers, and single-hunk revert.
pub fn parse_unified_diff(raw: &str) -> ParsedDiff {
    if raw.contains("Binary files ") && raw.contains(" differ") {
        return ParsedDiff::binary();
    }

    let mut unified = Vec::new();
    let mut side_by_side = Vec::new();
    let mut hunks = Vec::new();
    let mut additions = 0usize;
    let mut deletions = 0usize;

    let mut old_line: u32 = 0;
    let mut new_line: u32 = 0;
    let mut in_hunk = false;

    let mut pending_del: Vec<(u32, String)> = Vec::new();
    let mut pending_add: Vec<(u32, String)> = Vec::new();

    let flush_pending = |del: &mut Vec<(u32, String)>,
                         add: &mut Vec<(u32, String)>,
                         uni: &mut Vec<UnifiedDiffRow>,
                         sbs: &mut Vec<SideBySideRow>,
                         hunks: &mut Vec<DiffHunk>,
                         cur_old_line: u32,
                         cur_new_line: u32| {
        if del.is_empty() && add.is_empty() {
            return;
        }
        let hunk_id = hunks.len();
        let hunk_kind = match (del.is_empty(), add.is_empty()) {
            (false, false) => DiffHunkKind::Modified,
            (true, false) => DiffHunkKind::Added,
            (false, true) => DiffHunkKind::Deleted,
            (true, true) => unreachable!(),
        };
        let old_start_line = del
            .first()
            .map(|(ln, _)| *ln)
            .unwrap_or_else(|| cur_old_line.saturating_sub(1));
        let new_start_line = add
            .first()
            .map(|(ln, _)| *ln)
            .unwrap_or_else(|| cur_new_line.saturating_sub(1));
        let old_lines: Vec<String> = del.iter().map(|(_, t)| t.clone()).collect();
        let paired_count = del.len().min(add.len());

        // Precompute word-level inline diff highlights for every Modified (del, add) line pair.
        let mut del_inline: Vec<Vec<std::ops::Range<usize>>> = vec![Vec::new(); del.len()];
        let mut add_inline: Vec<Vec<std::ops::Range<usize>>> = vec![Vec::new(); add.len()];
        for idx in 0..paired_count {
            let (l_ranges, r_ranges) = compute_inline_diff_ranges(&del[idx].1, &add[idx].1);
            del_inline[idx] = l_ranges;
            add_inline[idx] = r_ranges;
        }

        let uni_start = uni.len();
        for (idx, (ln, text)) in del.iter().enumerate() {
            uni.push(UnifiedDiffRow {
                kind: DiffLineKind::Deleted,
                old_line: Some(*ln),
                new_line: None,
                text: text.clone(),
                inline_highlights: del_inline[idx].clone(),
                hunk_id: Some(hunk_id),
            });
        }
        for (idx, (ln, text)) in add.iter().enumerate() {
            uni.push(UnifiedDiffRow {
                kind: DiffLineKind::Added,
                old_line: None,
                new_line: Some(*ln),
                text: text.clone(),
                inline_highlights: add_inline[idx].clone(),
                hunk_id: Some(hunk_id),
            });
        }
        let uni_end = uni.len();

        let sbs_start = sbs.len();
        let count = del.len().max(add.len());
        for idx in 0..count {
            let is_modified = idx < paired_count;
            let left = del.get(idx).map(|(ln, text)| SideBySideCell {
                line_no: Some(*ln),
                kind: if is_modified {
                    DiffLineKind::Modified
                } else {
                    DiffLineKind::Deleted
                },
                text: text.clone(),
                inline_highlights: std::mem::take(&mut del_inline[idx]),
            });
            let right = add.get(idx).map(|(ln, text)| SideBySideCell {
                line_no: Some(*ln),
                kind: if is_modified {
                    DiffLineKind::Modified
                } else {
                    DiffLineKind::Added
                },
                text: text.clone(),
                inline_highlights: std::mem::take(&mut add_inline[idx]),
            });
            sbs.push(SideBySideRow::Pair {
                left,
                right,
                hunk_id: Some(hunk_id),
            });
        }
        let sbs_end = sbs.len();

        hunks.push(DiffHunk {
            id: hunk_id,
            kind: hunk_kind,
            old_start_line,
            old_line_count: del.len() as u32,
            new_start_line,
            new_line_count: add.len() as u32,
            old_lines,
            sbs_row_range: sbs_start..sbs_end,
            uni_row_range: uni_start..uni_end,
        });

        del.clear();
        add.clear();
    };

    for line in raw.lines() {
        if line.starts_with("@@ ") {
            flush_pending(
                &mut pending_del,
                &mut pending_add,
                &mut unified,
                &mut side_by_side,
                &mut hunks,
                old_line,
                new_line,
            );
            if let Some((o, n)) = parse_hunk_start(line) {
                old_line = o;
                new_line = n;
            }
            in_hunk = true;
            unified.push(UnifiedDiffRow {
                kind: DiffLineKind::Header,
                old_line: None,
                new_line: None,
                text: line.to_owned(),
                inline_highlights: Vec::new(),
                hunk_id: None,
            });
            side_by_side.push(SideBySideRow::HunkHeader(line.to_owned()));
            continue;
        }
        if !in_hunk {
            continue;
        }
        if line.starts_with("diff --git ")
            || line.starts_with("index ")
            || line.starts_with("--- ")
            || line.starts_with("+++ ")
        {
            flush_pending(
                &mut pending_del,
                &mut pending_add,
                &mut unified,
                &mut side_by_side,
                &mut hunks,
                old_line,
                new_line,
            );
            in_hunk = false;
            continue;
        }
        if line.starts_with('\\') {
            // `\ No newline at end of file`
            continue;
        }

        if let Some(body) = line.strip_prefix('-') {
            let ln = old_line;
            old_line += 1;
            deletions += 1;
            pending_del.push((ln, body.to_owned()));
        } else if let Some(body) = line.strip_prefix('+') {
            let ln = new_line;
            new_line += 1;
            additions += 1;
            pending_add.push((ln, body.to_owned()));
        } else {
            flush_pending(
                &mut pending_del,
                &mut pending_add,
                &mut unified,
                &mut side_by_side,
                &mut hunks,
                old_line,
                new_line,
            );
            let body = line.strip_prefix(' ').unwrap_or(line).to_owned();
            let o = old_line;
            let n = new_line;
            old_line += 1;
            new_line += 1;
            unified.push(UnifiedDiffRow {
                kind: DiffLineKind::Context,
                old_line: Some(o),
                new_line: Some(n),
                text: body.clone(),
                inline_highlights: Vec::new(),
                hunk_id: None,
            });
            side_by_side.push(SideBySideRow::Pair {
                left: Some(SideBySideCell {
                    line_no: Some(o),
                    kind: DiffLineKind::Context,
                    text: body.clone(),
                    inline_highlights: Vec::new(),
                }),
                right: Some(SideBySideCell {
                    line_no: Some(n),
                    kind: DiffLineKind::Context,
                    text: body,
                    inline_highlights: Vec::new(),
                }),
                hunk_id: None,
            });
        }
    }

    flush_pending(
        &mut pending_del,
        &mut pending_add,
        &mut unified,
        &mut side_by_side,
        &mut hunks,
        old_line,
        new_line,
    );

    ParsedDiff {
        unified,
        side_by_side,
        hunks,
        left_label: String::new(),
        right_label: String::new(),
        additions,
        deletions,
        is_binary: false,
    }
}

/// Tokenizes a line into identifier runs, whitespace runs, and single punctuation characters
/// so inline diff highlights match IntelliJ IDEA's clean whole-word highlighting.
fn tokenize_for_inline_diff(s: &str) -> Vec<std::ops::Range<usize>> {
    let mut tokens = Vec::new();
    let mut chars = s.char_indices().peekable();
    while let Some((start, ch)) = chars.next() {
        if ch.is_alphanumeric() || ch == '_' {
            let mut end = start + ch.len_utf8();
            while let Some(&(idx, next_ch)) = chars.peek() {
                if next_ch.is_alphanumeric() || next_ch == '_' {
                    end = idx + next_ch.len_utf8();
                    chars.next();
                } else {
                    break;
                }
            }
            tokens.push(start..end);
        } else if ch.is_whitespace() {
            let mut end = start + ch.len_utf8();
            while let Some(&(idx, next_ch)) = chars.peek() {
                if next_ch.is_whitespace() {
                    end = idx + next_ch.len_utf8();
                    chars.next();
                } else {
                    break;
                }
            }
            tokens.push(start..end);
        } else {
            tokens.push(start..start + ch.len_utf8());
        }
    }
    tokens
}

/// Computes word/token-level inline diff byte ranges for a paired `(left, right)` modified line.
pub fn compute_inline_diff_ranges(
    left: &str,
    right: &str,
) -> (Vec<std::ops::Range<usize>>, Vec<std::ops::Range<usize>>) {
    if left == right {
        return (Vec::new(), Vec::new());
    }
    let lt = tokenize_for_inline_diff(left);
    let rt = tokenize_for_inline_diff(right);
    if lt.is_empty() && rt.is_empty() {
        return (Vec::new(), Vec::new());
    }

    // Strip matching prefix and suffix tokens first for speed.
    let mut prefix = 0usize;
    while prefix < lt.len() && prefix < rt.len() && left[lt[prefix].clone()] == right[rt[prefix].clone()] {
        prefix += 1;
    }
    let mut suffix = 0usize;
    while suffix < lt.len() - prefix
        && suffix < rt.len() - prefix
        && left[lt[lt.len() - 1 - suffix].clone()] == right[rt[rt.len() - 1 - suffix].clone()]
    {
        suffix += 1;
    }

    let l_mid = &lt[prefix..lt.len() - suffix];
    let r_mid = &rt[prefix..rt.len() - suffix];
    if l_mid.is_empty() && r_mid.is_empty() {
        return (Vec::new(), Vec::new());
    }

    // Guard against quadratic memory on huge minified lines.
    if l_mid.len().saturating_mul(r_mid.len()) > 40_000 {
        let l_out = if l_mid.is_empty() {
            Vec::new()
        } else {
            std::iter::once(l_mid.first().unwrap().start..l_mid.last().unwrap().end).collect()
        };
        let r_out = if r_mid.is_empty() {
            Vec::new()
        } else {
            std::iter::once(r_mid.first().unwrap().start..r_mid.last().unwrap().end).collect()
        };
        return (l_out, r_out);
    }

    let m = l_mid.len();
    let n = r_mid.len();
    let stride = n + 1;
    let mut dp = vec![0u32; (m + 1) * stride];
    for i in (0..m).rev() {
        for j in (0..n).rev() {
            dp[i * stride + j] = if left[l_mid[i].clone()] == right[r_mid[j].clone()] {
                dp[(i + 1) * stride + (j + 1)] + 1
            } else {
                dp[(i + 1) * stride + j].max(dp[i * stride + (j + 1)])
            };
        }
    }

    let mut l_changed = vec![true; m];
    let mut r_changed = vec![true; n];
    let (mut i, mut j) = (0usize, 0usize);
    while i < m && j < n {
        if left[l_mid[i].clone()] == right[r_mid[j].clone()] {
            l_changed[i] = false;
            r_changed[j] = false;
            i += 1;
            j += 1;
        } else if dp[(i + 1) * stride + j] >= dp[i * stride + (j + 1)] {
            i += 1;
        } else {
            j += 1;
        }
    }

    let merge_changed = |tokens: &[std::ops::Range<usize>], changed: &[bool]| {
        let mut ranges: Vec<std::ops::Range<usize>> = Vec::new();
        for (tok, &is_diff) in tokens.iter().zip(changed.iter()) {
            if !is_diff {
                continue;
            }
            if let Some(last) = ranges.last_mut()
                && last.end == tok.start
            {
                last.end = tok.end;
            } else {
                ranges.push(tok.clone());
            }
        }
        ranges
    };

    (merge_changed(l_mid, &l_changed), merge_changed(r_mid, &r_changed))
}

/// Applies an IDEA-style single-hunk revert on `current_text`, restoring `hunk.old_lines`
/// in place of the hunk's new-side line range while preserving CRLF vs LF and trailing newline.
pub fn revert_hunk_in_text(current_text: &str, hunk: &DiffHunk) -> Result<String> {
    let eol = if current_text.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let had_trailing_newline = current_text.ends_with('\n');
    let mut lines: Vec<String> = current_text
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l).to_owned())
        .collect();
    if had_trailing_newline && lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }

    let start_idx = if hunk.new_line_count == 0 {
        (hunk.new_start_line as usize).min(lines.len())
    } else {
        hunk.new_start_line.saturating_sub(1) as usize
    };
    let end_idx = start_idx.saturating_add(hunk.new_line_count as usize);
    if end_idx > lines.len() {
        bail!(
            "文件已变更，无法安全撤销该差异块（行范围 {}..{} 超出当前 {} 行），请刷新后重试",
            start_idx + 1,
            end_idx,
            lines.len()
        );
    }

    lines.splice(start_idx..end_idx, hunk.old_lines.iter().cloned());
    if lines.is_empty() {
        return Ok(String::new());
    }
    let mut out = lines.join(eol);
    if had_trailing_newline {
        out.push_str(eol);
    }
    Ok(out)
}

fn parse_hunk_start(header: &str) -> Option<(u32, u32)> {
    // Format: `@@ -12,7 +15,9 @@ optional context`
    let after = header.strip_prefix("@@ ")?;
    let end = after.find(" @@")?;
    let range_part = &after[..end];
    let mut parts = range_part.split_whitespace();
    let old_part = parts.next()?.strip_prefix('-')?;
    let new_part = parts.next()?.strip_prefix('+')?;
    let old_start: u32 = old_part.split(',').next()?.parse().ok()?;
    let new_start: u32 = new_part.split(',').next()?.parse().ok()?;
    Some((old_start.max(1), new_start.max(1)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn git(dir: &Path, args: &[&str]) {
        let out = Command::new("git")
            .args(args)
            .current_dir(dir)
            .output()
            .expect("git must be installed for tests");
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    }

    #[test]
    fn parses_unified_diff_into_paired_side_by_side_rows() {
        let raw = "\
diff --git a/src/a.rs b/src/a.rs
index 1111111..2222222 100644
--- a/src/a.rs
+++ b/src/a.rs
@@ -1,4 +1,5 @@
 line1
-old_line2
-old_line3
+new_line2
+new_line3
+extra_line4
 line4
";
        let diff = parse_unified_diff(raw);
        assert_eq!(diff.additions, 3);
        assert_eq!(diff.deletions, 2);
        assert!(!diff.is_binary);
        // Header + line1 + 3 paired rows (2 dels paired with 2 adds + 1 extra add) + line4 = 6
        assert_eq!(diff.side_by_side.len(), 6);
        match &diff.side_by_side[2] {
            SideBySideRow::Pair {
                left: Some(l),
                right: Some(r),
                hunk_id: Some(0),
            } => {
                assert_eq!(l.line_no, Some(2));
                assert_eq!(l.kind, DiffLineKind::Modified);
                assert_eq!(l.text, "old_line2");
                assert_eq!(r.line_no, Some(2));
                assert_eq!(r.kind, DiffLineKind::Modified);
                assert_eq!(r.text, "new_line2");
            }
            other => panic!("unexpected row: {other:?}"),
        }
        match &diff.side_by_side[4] {
            SideBySideRow::Pair {
                left: None,
                right: Some(r),
                hunk_id: Some(0),
            } => {
                assert_eq!(r.line_no, Some(4));
                assert_eq!(r.kind, DiffLineKind::Added);
                assert_eq!(r.text, "extra_line4");
            }
            other => panic!("unexpected row: {other:?}"),
        }
    }

    #[test]
    fn computes_clean_word_level_inline_diff_and_reverts_single_hunk() {
        let left = "setDefault(&c.GPU.HAMi.VNPUMode, AscendVNPUHamiCore)";
        let right = "setDefault(&c.GPU.HAMi.VNPUMode, AscendVNPUTemplate)";
        let (l_hl, r_hl) = compute_inline_diff_ranges(left, right);
        assert_eq!(l_hl.len(), 1);
        assert_eq!(r_hl.len(), 1);
        assert_eq!(&left[l_hl[0].clone()], "AscendVNPUHamiCore");
        assert_eq!(&right[r_hl[0].clone()], "AscendVNPUTemplate");

        // Multi-hunk revert preserves CRLF and leaves other hunks untouched.
        let raw = "\
@@ -1,5 +1,5 @@
 keep1
-old2
+new2
 keep3
-old4
+new4
 keep5
";
        let diff = parse_unified_diff(raw);
        assert_eq!(diff.hunks.len(), 2);
        let current = "keep1\r\nnew2\r\nkeep3\r\nnew4\r\nkeep5\r\n";
        let reverted = revert_hunk_in_text(current, &diff.hunks[0]).unwrap();
        assert_eq!(reverted, "keep1\r\nold2\r\nkeep3\r\nnew4\r\nkeep5\r\n");
    }

    #[tokio::test]
    async fn end_to_end_commit_subset_stash_branch_and_log() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        git(root, &["init", "-b", "main"]);
        git(root, &["config", "user.email", "dev@example.com"]);
        git(root, &["config", "user.name", "Dev"]);

        std::fs::write(root.join("a.txt"), "hello\nworld\n").unwrap();
        std::fs::write(root.join("b.txt"), "keep\n").unwrap();
        git(root, &["add", "."]);
        git(root, &["commit", "-m", "initial commit"]);

        let repos = discover_git_repos(root);
        assert_eq!(repos.len(), 1);
        let repo = &repos[0];

        // Modify a.txt, b.txt, and create an untracked Chinese filename.
        std::fs::write(root.join("a.txt"), "hello\nrust\n").unwrap();
        std::fs::write(root.join("b.txt"), "changed\n").unwrap();
        std::fs::write(root.join("说明.md"), "# 标题\n").unwrap();

        let snap = repo.load_snapshot().await.unwrap();
        assert_eq!(snap.branch.head.as_deref(), Some("main"));
        assert_eq!(snap.changes.len(), 3);
        assert!(snap.changes.iter().any(|c| c.rel_path == "说明.md"));

        // Diff modified & untracked files.
        let diff_a = repo
            .diff_working_file("a.txt", GitFileKind::Modified)
            .await
            .unwrap();
        assert_eq!(diff_a.additions, 1);
        assert_eq!(diff_a.deletions, 1);

        let diff_u = repo
            .diff_working_file("说明.md", GitFileKind::Untracked)
            .await
            .unwrap();
        assert_eq!(diff_u.additions, 1);

        // Commit ONLY a.txt and 说明.md — b.txt must remain modified!
        repo.commit(
            &["a.txt".to_owned(), "说明.md".to_owned()],
            "feat: partial commit",
            false,
        )
        .await
        .unwrap();

        let after_commit = repo.load_snapshot().await.unwrap();
        assert_eq!(after_commit.changes.len(), 1);
        assert_eq!(after_commit.changes[0].rel_path, "b.txt");

        // Stash b.txt, inspect stash list & files, then pop it back.
        repo.stash_save("wip b", &[], true).await.unwrap();
        let after_stash = repo.load_snapshot().await.unwrap();
        assert!(after_stash.changes.is_empty());
        assert_eq!(after_stash.stashes.len(), 1);
        assert_eq!(after_stash.stashes[0].message, "wip b");

        let stash_files = repo.list_stash_files("stash@{0}").await.unwrap();
        assert_eq!(stash_files.len(), 1);
        assert_eq!(stash_files[0].rel_path, "b.txt");

        repo.stash_pop("stash@{0}").await.unwrap();
        let after_pop = repo.load_snapshot().await.unwrap();
        assert_eq!(after_pop.changes.len(), 1);

        // Rollback b.txt cleanly.
        repo.rollback_files(&after_pop.changes).await.unwrap();
        assert!(repo.load_snapshot().await.unwrap().changes.is_empty());

        // Create & switch branch, verify log and commit files.
        repo.create_branch("feat/git-ui", true).await.unwrap();
        let branches = repo.list_branches().await.unwrap();
        assert!(branches.iter().any(|b| b.name == "feat/git-ui" && b.is_current));

        let log = repo.load_log(None, false, Some(10)).await.unwrap();
        assert_eq!(log.len(), 2);
        assert_eq!(log[0].subject, "feat: partial commit");

        let files = repo.load_commit_files(&log[0].hash).await.unwrap();
        assert_eq!(files.len(), 2);
        let commit_diff = repo.diff_commit_file(&log[0].hash, "a.txt").await.unwrap();
        assert_eq!(commit_diff.additions, 1);
    }
}
