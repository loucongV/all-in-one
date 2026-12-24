use std::collections::HashSet;
use std::path::Path;

use crate::ExecutionEnv;
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

const MULTI_WORKTREE_MANIFEST: &str = ".aio-multi-worktree.json";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum RepoKind {
    SingleGit,
    MultiRepo(Vec<String>),
    Plain,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorktreeInfo {
    pub path: String,
    pub branch: Option<String>,
    pub head: Option<String>,
    pub is_main: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ChangedFile {
    pub status: String,
    pub path: String,
}

/// Creation options for single-repo and multi-repo Git worktrees.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorktreeCreateOptions {
    /// Optional base branch / ref (e.g. `origin/main` or `develop`). When `None`, branches from local HEAD.
    pub base_ref: Option<String>,
    /// When `true`, runs `git fetch --prune` before creating the worktree so remote refs are up to date.
    pub fetch_remote: bool,
    /// When `Some((cwd, branch))`, attaches directly to an existing Worktree directory instead of
    /// creating a brand-new Git worktree.
    pub reuse_worktree: Option<(String, String)>,
}

/// Live status of an aggregated multi-repo worktree workspace, exposing both currently isolated
/// repositories and sibling repositories eligible for dynamic promotion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MultiWorktreeStatus {
    pub repo_root: String,
    pub branch: String,
    pub base_ref: Option<String>,
    pub isolated_repos: Vec<String>,
    pub available_repos: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct MultiWorktreeManifest {
    repo_root: String,
    branch: String,
    #[serde(default)]
    base_ref: Option<String>,
    selected_repos: Vec<String>,
}

/// Produces a filesystem- and toolchain-safe ASCII directory segment (no spaces, slashes, or
/// non-ASCII characters that commonly break Maven/Gradle/shell scripts).
pub fn safe_worktree_slug(raw: &str, fallback: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut prev_dash = false;
    for ch in raw.trim().chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '.' {
            out.push(ch);
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
    }
    let trimmed = out.trim_matches(['-', '.']);
    if trimmed.is_empty() {
        fallback.to_owned()
    } else {
        trimmed.to_owned()
    }
}

/// Resolves the isolated worktree target directory inside the project's **own** execution
/// environment so WSL projects always live on native WSL ext4 (`~/.aio/worktrees/...`) rather
/// than crossing Windows 9P (`C:\...`), and local projects live under `<AppData/Local>/all-in-one/worktrees/...`.
pub async fn resolve_worktree_target_dir(
    env: &ExecutionEnv,
    repo_root: &str,
    project_name: &str,
    branch: &str,
) -> Result<String> {
    let root_basename = repo_root
        .trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("");
    let proj_slug = safe_worktree_slug(
        if root_basename.is_empty() {
            project_name
        } else {
            root_basename
        },
        "workspace",
    );
    let branch_slug = safe_worktree_slug(branch, "worktree");

    match env {
        ExecutionEnv::Wsl { .. } => {
            let wsl_home = env.home_dir().await?;
            Ok(format!(
                "{}/.aio/worktrees/{proj_slug}/{branch_slug}",
                wsl_home.trim_end_matches('/')
            ))
        }
        ExecutionEnv::Local => {
            let base = dirs::data_local_dir()
                .or_else(dirs::home_dir)
                .unwrap_or_else(|| std::path::PathBuf::from("/tmp"));
            let target_dir = base
                .join("all-in-one")
                .join("worktrees")
                .join(&proj_slug)
                .join(&branch_slug);
            Ok(target_dir.to_string_lossy().into_owned())
        }
    }
}

/// Inspects a directory to classify it as a single Git repository, a multi-repo workspace
/// (immediate non-hidden child directories containing `.git`), or a plain directory.
pub fn detect_repo_kind_local(dir_path: &Path) -> RepoKind {
    if dir_path.join(".git").exists() {
        return RepoKind::SingleGit;
    }
    let Ok(entries) = std::fs::read_dir(dir_path) else {
        return RepoKind::Plain;
    };
    let mut repos = Vec::new();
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
            repos.push(name.to_string());
        }
    }
    repos.sort_by_key(|a| a.to_lowercase());
    if repos.is_empty() {
        RepoKind::Plain
    } else {
        RepoKind::MultiRepo(repos)
    }
}

pub fn detect_repo_kind(env: &ExecutionEnv, root_path: &str) -> RepoKind {
    let host_path = env.to_host_path(root_path);
    detect_repo_kind_local(&host_path)
}

pub async fn is_git_repo(env: &ExecutionEnv, cwd: &str) -> bool {
    matches!(
        env.exec("git", &["rev-parse", "--is-inside-work-tree"], Some(cwd)).await,
        Ok(out) if out.success() && out.stdout.trim() == "true"
    )
}

pub async fn current_branch(env: &ExecutionEnv, cwd: &str) -> Option<String> {
    let out = env
        .exec("git", &["rev-parse", "--abbrev-ref", "HEAD"], Some(cwd))
        .await
        .ok()?;
    if !out.success() {
        return None;
    }
    let name = out.stdout.trim();
    if name.is_empty() {
        None
    } else {
        Some(name.to_string())
    }
}

/// Lists candidate base branches/refs (local and remote, sorted by recent commit) for worktree creation.
pub async fn list_base_refs(
    env: &ExecutionEnv,
    repo_root: &str,
    selected_repos: &[String],
) -> Vec<String> {
    let repo_dirs: Vec<String> = match detect_repo_kind(env, repo_root) {
        RepoKind::SingleGit => vec![repo_root.to_owned()],
        RepoKind::MultiRepo(all) => {
            let targets: Vec<String> = if selected_repos.is_empty() {
                all.into_iter().take(3).collect()
            } else {
                selected_repos.iter().take(3).cloned().collect()
            };
            targets
                .into_iter()
                .map(|r| join_env_child(env, repo_root, &r))
                .collect()
        }
        RepoKind::Plain => return Vec::new(),
    };

    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for dir in repo_dirs {
        let Ok(res) = env
            .exec(
                "git",
                &[
                    "for-each-ref",
                    "--sort=-committerdate",
                    "--format=%(refname:short)",
                    "refs/remotes",
                    "refs/heads",
                ],
                Some(&dir),
            )
            .await
        else {
            continue;
        };
        if !res.success() {
            continue;
        }
        for line in res.stdout.lines() {
            let name = line.trim();
            if name.is_empty() || name.ends_with("/HEAD") || name == "origin" {
                continue;
            }
            if seen.insert(name.to_owned()) {
                out.push(name.to_owned());
                if out.len() >= 24 {
                    return out;
                }
            }
        }
    }
    out
}

pub async fn list_worktrees(env: &ExecutionEnv, repo_root: &str) -> Result<Vec<WorktreeInfo>> {
    let out = env
        .exec("git", &["worktree", "list", "--porcelain"], Some(repo_root))
        .await?;
    if !out.success() {
        bail!("git worktree list failed: {}", out.stderr.trim());
    }
    Ok(parse_worktree_porcelain(&out.stdout))
}

fn join_env_child(env: &ExecutionEnv, parent: &str, child: &str) -> String {
    if env.is_wsl() {
        format!("{}/{child}", parent.trim_end_matches('/'))
    } else {
        Path::new(parent)
            .join(child)
            .to_string_lossy()
            .into_owned()
    }
}

async fn ensure_dir_in_env(env: &ExecutionEnv, dir_env: &str) -> Result<()> {
    if env.is_wsl() {
        let out = env.exec("mkdir", &["-p", dir_env], None).await?;
        if !out.success() {
            bail!(
                "无法在 {} 中创建目录 '{}': {}",
                env.label(),
                dir_env,
                out.stderr.trim()
            );
        }
        Ok(())
    } else {
        let host = env.to_host_path(dir_env);
        tokio::fs::create_dir_all(&host)
            .await
            .with_context(|| format!("failed to create directory '{}'", host.display()))
    }
}

async fn fetch_repo_if_requested(
    env: &ExecutionEnv,
    repo_dir: &str,
    repo_label: &str,
    fetch_remote: bool,
) -> Result<()> {
    if !fetch_remote {
        return Ok(());
    }
    let out = env
        .exec("git", &["fetch", "--prune"], Some(repo_dir))
        .await?;
    if !out.success() {
        bail!(
            "拉取远端最新代码失败 ({repo_label}): {}",
            out.stderr.trim()
        );
    }
    Ok(())
}

async fn local_branch_exists(env: &ExecutionEnv, repo_dir: &str, branch: &str) -> bool {
    let full_ref = format!("refs/heads/{branch}");
    matches!(
        env.exec("git", &["show-ref", "--verify", "--quiet", &full_ref], Some(repo_dir)).await,
        Ok(out) if out.success()
    )
}

async fn add_single_repo_worktree(
    env: &ExecutionEnv,
    repo_dir: &str,
    branch_name: &str,
    target_dir: &str,
    base_ref: Option<&str>,
    reuse_existing_branch: bool,
) -> Result<()> {
    let cleaned_base = base_ref.map(str::trim).filter(|s| !s.is_empty());
    let use_existing =
        reuse_existing_branch && local_branch_exists(env, repo_dir, branch_name).await;
    let out = if use_existing {
        env.exec(
            "git",
            &["worktree", "add", target_dir, branch_name],
            Some(repo_dir),
        )
        .await?
    } else if let Some(base) = cleaned_base {
        env.exec(
            "git",
            &["worktree", "add", "-b", branch_name, target_dir, base],
            Some(repo_dir),
        )
        .await?
    } else {
        env.exec(
            "git",
            &["worktree", "add", "-b", branch_name, target_dir],
            Some(repo_dir),
        )
        .await?
    };
    if !out.success() {
        bail!("{}", out.stderr.trim());
    }
    Ok(())
}

/// Creates a new isolated git worktree + branch inside `env` for a single-repo project.
pub async fn create_worktree(
    env: &ExecutionEnv,
    repo_root: &str,
    branch_name: &str,
    target_dir: &str,
    opts: &WorktreeCreateOptions,
) -> Result<WorktreeInfo> {
    if let Some(parent) = parent_dir_in_env(env, target_dir) {
        ensure_dir_in_env(env, &parent).await?;
    }
    fetch_repo_if_requested(env, repo_root, repo_root, opts.fetch_remote).await?;
    add_single_repo_worktree(
        env,
        repo_root,
        branch_name,
        target_dir,
        opts.base_ref.as_deref(),
        false,
    )
    .await
    .map_err(|err| anyhow::anyhow!("git worktree add failed for branch '{branch_name}': {err}"))?;

    Ok(WorktreeInfo {
        path: target_dir.to_string(),
        branch: Some(branch_name.to_string()),
        head: None,
        is_main: false,
    })
}

/// Creates an aggregated multi-repo worktree workspace:
/// - Each selected child repository gets an isolated `git worktree add -b <branch_name> [<base_ref>]`.
/// - Other non-hidden sibling entries (docs, configs, unselected repos) are linked natively inside
///   `env` (POSIX `ln -s` inside WSL; NTFS Junction / symlink on Windows Local) for read context.
/// - On partial failure, rolls back all already-created child worktrees cleanly.
pub async fn create_multi_repo_worktree(
    env: &ExecutionEnv,
    repo_root: &str,
    selected_repos: &[String],
    branch_name: &str,
    target_root: &str,
    opts: &WorktreeCreateOptions,
) -> Result<WorktreeInfo> {
    if selected_repos.is_empty() {
        bail!("请至少选择一个需要隔离的子仓库");
    }

    ensure_dir_in_env(env, target_root).await?;

    let mut created: Vec<(String, String)> = Vec::new();
    for repo_name in selected_repos {
        let sub_src = join_env_child(env, repo_root, repo_name);
        let sub_dst = join_env_child(env, target_root, repo_name);
        if let Err(err) =
            fetch_repo_if_requested(env, &sub_src, repo_name, opts.fetch_remote).await
        {
            rollback_multi_worktrees(env, &created, target_root).await;
            return Err(err);
        }
        match add_single_repo_worktree(
            env,
            &sub_src,
            branch_name,
            &sub_dst,
            opts.base_ref.as_deref(),
            false,
        )
        .await
        {
            Ok(()) => {
                created.push((sub_src, sub_dst));
            }
            Err(err) => {
                rollback_multi_worktrees(env, &created, target_root).await;
                bail!(
                    "子仓库 '{repo_name}' 创建 Worktree 失败 (branch '{branch_name}'): {err}"
                );
            }
        }
    }

    // Link remaining non-hidden sibling entries so docs/configs/reference repos stay accessible.
    let host_src_root = env.to_host_path(repo_root);
    let host_target = env.to_host_path(target_root);
    if let Ok(entries) = std::fs::read_dir(&host_src_root) {
        for entry in entries.flatten() {
            let Some(name) = entry.file_name().to_str().map(ToOwned::to_owned) else {
                continue;
            };
            if name.starts_with('.') || selected_repos.iter().any(|s| s == &name) {
                continue;
            }
            let src_env = join_env_child(env, repo_root, &name);
            let dst_env = join_env_child(env, target_root, &name);
            if !host_target.join(&name).exists()
                && let Err(err) = create_sibling_link(env, &src_env, &dst_env).await
            {
                rollback_multi_worktrees(env, &created, target_root).await;
                bail!("挂载兄弟目录 '{name}' 失败: {err}");
            }
        }
    }

    // Persist manifest so teardown and dynamic sub-repo promotion know exact layout.
    let manifest = MultiWorktreeManifest {
        repo_root: repo_root.to_string(),
        branch: branch_name.to_string(),
        base_ref: opts
            .base_ref
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned),
        selected_repos: selected_repos.to_vec(),
    };
    write_multi_manifest(env, target_root, &manifest).await?;

    Ok(WorktreeInfo {
        path: target_root.to_string(),
        branch: Some(branch_name.to_string()),
        head: None,
        is_main: false,
    })
}

/// Inspects a multi-repo worktree directory and returns currently isolated vs promotable sibling repos.
pub fn inspect_multi_worktree(
    env: &ExecutionEnv,
    worktree_root: &str,
) -> Result<Option<MultiWorktreeStatus>> {
    let host_wt = env.to_host_path(worktree_root);
    let manifest_path = host_wt.join(MULTI_WORKTREE_MANIFEST);
    if !manifest_path.exists() {
        return Ok(None);
    }
    let raw = std::fs::read(&manifest_path)
        .with_context(|| format!("读取多仓库 Worktree 清单失败: {}", manifest_path.display()))?;
    let manifest: MultiWorktreeManifest = serde_json::from_slice(&raw)?;
    let all_repos = match detect_repo_kind(env, &manifest.repo_root) {
        RepoKind::MultiRepo(list) => list,
        _ => Vec::new(),
    };
    let mut isolated = manifest.selected_repos;
    isolated.sort_by_key(|a| a.to_lowercase());
    let isolated_set: HashSet<String> = isolated.iter().cloned().collect();
    let mut available: Vec<String> = all_repos
        .into_iter()
        .filter(|r| !isolated_set.contains(r))
        .collect();
    available.sort_by_key(|a| a.to_lowercase());

    Ok(Some(MultiWorktreeStatus {
        repo_root: manifest.repo_root,
        branch: manifest.branch,
        base_ref: manifest.base_ref,
        isolated_repos: isolated,
        available_repos: available,
    }))
}

/// Dynamically promotes a read-only symlinked sibling repository inside an existing multi-repo
/// worktree into a full isolated Git worktree on the session's branch.
pub async fn promote_subrepo_to_worktree(
    env: &ExecutionEnv,
    worktree_root: &str,
    repo_name: &str,
    opts: &WorktreeCreateOptions,
) -> Result<MultiWorktreeStatus> {
    let host_wt = env.to_host_path(worktree_root);
    let manifest_path = host_wt.join(MULTI_WORKTREE_MANIFEST);
    let raw = tokio::fs::read(&manifest_path)
        .await
        .context("当前会话不是多仓库 Worktree")?;
    let mut manifest: MultiWorktreeManifest = serde_json::from_slice(&raw)?;

    if manifest.selected_repos.iter().any(|r| r == repo_name) {
        return inspect_multi_worktree(env, worktree_root)?
            .ok_or_else(|| anyhow::anyhow!("多仓库 Worktree 清单缺失"));
    }

    let sub_src = join_env_child(env, &manifest.repo_root, repo_name);
    let sub_dst = join_env_child(env, worktree_root, repo_name);
    if !env.to_host_path(&sub_src).join(".git").exists() {
        bail!("目录 '{repo_name}' 不是有效的 Git 子仓库");
    }

    fetch_repo_if_requested(env, &sub_src, repo_name, opts.fetch_remote).await?;

    // Unlink the existing sibling link (symlink / NTFS junction) without touching the source repo.
    let had_link = remove_sibling_link_if_exists(env, &sub_dst).await?;

    let effective_base = opts
        .base_ref
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or(manifest.base_ref.as_deref());

    if let Err(err) = add_single_repo_worktree(
        env,
        &sub_src,
        &manifest.branch,
        &sub_dst,
        effective_base,
        true,
    )
    .await
    {
        if had_link {
            let _ = create_sibling_link(env, &sub_src, &sub_dst).await;
        }
        bail!(
            "将子仓库 '{repo_name}' 纳入隔离失败 (branch '{}'): {err}",
            manifest.branch
        );
    }

    manifest.selected_repos.push(repo_name.to_owned());
    manifest.selected_repos.sort_by_key(|a| a.to_lowercase());
    write_multi_manifest(env, worktree_root, &manifest).await?;

    inspect_multi_worktree(env, worktree_root)?
        .ok_or_else(|| anyhow::anyhow!("刷新多仓库 Worktree 状态失败"))
}

/// Safely removes an isolated sub-repository from a multi-repo worktree (refusing if dirty)
/// and restores it as a read-only link to the main workspace.
pub async fn demote_subrepo_from_worktree(
    env: &ExecutionEnv,
    worktree_root: &str,
    repo_name: &str,
) -> Result<MultiWorktreeStatus> {
    let host_wt = env.to_host_path(worktree_root);
    let manifest_path = host_wt.join(MULTI_WORKTREE_MANIFEST);
    let raw = tokio::fs::read(&manifest_path)
        .await
        .context("当前会话不是多仓库 Worktree")?;
    let mut manifest: MultiWorktreeManifest = serde_json::from_slice(&raw)?;

    if manifest.selected_repos.len() <= 1 {
        bail!("多仓库 Worktree 至少需保留一个已隔离的子仓库");
    }
    if !manifest.selected_repos.iter().any(|r| r == repo_name) {
        return inspect_multi_worktree(env, worktree_root)?
            .ok_or_else(|| anyhow::anyhow!("多仓库 Worktree 清单缺失"));
    }

    let sub_src = join_env_child(env, &manifest.repo_root, repo_name);
    let sub_dst = join_env_child(env, worktree_root, repo_name);
    // Intentionally `force = false` so uncommitted work is never discarded silently.
    remove_worktree(env, &sub_src, &sub_dst, false)
        .await
        .map_err(|err| anyhow::anyhow!("移回软链失败（请先提交或清理 '{repo_name}' 中的未保存修改）: {err}"))?;

    let _ = create_sibling_link(env, &sub_src, &sub_dst).await;
    manifest.selected_repos.retain(|r| r != repo_name);
    write_multi_manifest(env, worktree_root, &manifest).await?;

    inspect_multi_worktree(env, worktree_root)?
        .ok_or_else(|| anyhow::anyhow!("刷新多仓库 Worktree 状态失败"))
}

async fn write_multi_manifest(
    env: &ExecutionEnv,
    target_root: &str,
    manifest: &MultiWorktreeManifest,
) -> Result<()> {
    let host_target = env.to_host_path(target_root);
    let manifest_bytes = serde_json::to_vec_pretty(manifest)?;
    tokio::fs::write(host_target.join(MULTI_WORKTREE_MANIFEST), manifest_bytes)
        .await
        .context("写入多仓库 Worktree 清单失败")
}

async fn rollback_multi_worktrees(
    env: &ExecutionEnv,
    created: &[(String, String)],
    target_root: &str,
) {
    for (sub_src, sub_dst) in created {
        let _ = env
            .exec("git", &["worktree", "remove", "--force", sub_dst], Some(sub_src))
            .await;
    }
    let _ = remove_worktree_root_dir(env, target_root).await;
}

pub async fn remove_worktree(
    env: &ExecutionEnv,
    repo_root: &str,
    worktree_path: &str,
    force: bool,
) -> Result<()> {
    let args: Vec<&str> = if force {
        vec!["worktree", "remove", "--force", worktree_path]
    } else {
        vec!["worktree", "remove", worktree_path]
    };
    let out = env.exec("git", &args, Some(repo_root)).await?;
    if !out.success() {
        bail!("git worktree remove failed: {}", out.stderr.trim());
    }
    Ok(())
}

/// Automatically tears down either a single-repo worktree or an aggregated multi-repo worktree
/// without touching original source repositories behind symlinks / NTFS junctions.
pub async fn remove_worktree_auto(
    env: &ExecutionEnv,
    repo_root: &str,
    worktree_path: &str,
    force: bool,
) -> Result<()> {
    let host_wt = env.to_host_path(worktree_path);
    let manifest_path = host_wt.join(MULTI_WORKTREE_MANIFEST);
    if manifest_path.exists() {
        let raw = tokio::fs::read(&manifest_path).await?;
        let manifest: MultiWorktreeManifest = serde_json::from_slice(&raw)?;
        for repo_name in &manifest.selected_repos {
            let sub_src = join_env_child(env, &manifest.repo_root, repo_name);
            let sub_dst = join_env_child(env, worktree_path, repo_name);
            let _ = remove_worktree(env, &sub_src, &sub_dst, force).await;
        }
        remove_worktree_root_dir(env, worktree_path).await?;
        return Ok(());
    }
    remove_worktree(env, repo_root, worktree_path, force).await
}

async fn remove_worktree_root_dir(env: &ExecutionEnv, worktree_path: &str) -> Result<()> {
    if env.is_wsl() {
        // `rm -rf` in Linux unlinks symlinks without traversing into their targets.
        let _ = env.exec("rm", &["-rf", worktree_path], None).await;
        return Ok(());
    }
    let host_wt = env.to_host_path(worktree_path);
    if let Ok(entries) = std::fs::read_dir(&host_wt) {
        for entry in entries.flatten() {
            let p = entry.path();
            if is_reparse_or_symlink(&p) {
                let _ = remove_local_link(&p);
            } else if p.is_file() {
                let _ = std::fs::remove_file(&p);
            }
        }
    }
    let _ = tokio::fs::remove_dir_all(&host_wt).await;
    Ok(())
}

fn parent_dir_in_env(env: &ExecutionEnv, path: &str) -> Option<String> {
    if env.is_wsl() {
        let trimmed = path.trim_end_matches('/');
        let (parent, _) = trimmed.rsplit_once('/')?;
        if parent.is_empty() {
            None
        } else {
            Some(parent.to_owned())
        }
    } else {
        Path::new(path)
            .parent()
            .map(|p| p.to_string_lossy().into_owned())
    }
}

/// Returns changed files for either a single Git repo or aggregated across child repos in a multi-repo directory.
pub async fn changed_files(env: &ExecutionEnv, cwd: &str) -> Result<Vec<ChangedFile>> {
    match detect_repo_kind(env, cwd) {
        RepoKind::SingleGit => changed_files_single(env, cwd, None).await,
        RepoKind::MultiRepo(sub_repos) => {
            let host_cwd = env.to_host_path(cwd);
            let isolated_filter: Option<HashSet<String>> =
                inspect_multi_worktree(env, cwd)
                    .ok()
                    .flatten()
                    .map(|st| st.isolated_repos.into_iter().collect());
            let mut all = Vec::new();
            for repo_name in sub_repos {
                if let Some(ref allowed) = isolated_filter {
                    if !allowed.contains(&repo_name) {
                        continue;
                    }
                } else if is_reparse_or_symlink(&host_cwd.join(&repo_name)) {
                    continue;
                }
                let sub_cwd = join_env_child(env, cwd, &repo_name);
                if let Ok(mut items) =
                    changed_files_single(env, &sub_cwd, Some(&repo_name)).await
                {
                    all.append(&mut items);
                }
            }
            Ok(all)
        }
        RepoKind::Plain => Ok(Vec::new()),
    }
}

async fn changed_files_single(
    env: &ExecutionEnv,
    cwd: &str,
    prefix: Option<&str>,
) -> Result<Vec<ChangedFile>> {
    let out = env
        .exec("git", &["status", "--porcelain=v1"], Some(cwd))
        .await?;
    if !out.success() {
        bail!("git status failed: {}", out.stderr.trim());
    }
    let files = out
        .stdout
        .lines()
        .filter_map(|line| {
            if line.len() < 4 {
                return None;
            }
            let status = line[..2].trim().to_string();
            let raw_path = line[3..].trim();
            if raw_path.is_empty() {
                return None;
            }
            let path = match prefix {
                Some(p) => format!("{p}/{raw_path}"),
                None => raw_path.to_string(),
            };
            Some(ChangedFile { status, path })
        })
        .collect();
    Ok(files)
}

pub async fn file_diff(env: &ExecutionEnv, cwd: &str, rel_path: &str) -> Result<String> {
    match detect_repo_kind(env, cwd) {
        RepoKind::MultiRepo(sub_repos) => {
            if let Some((first, rest)) = rel_path.split_once('/')
                && sub_repos.iter().any(|r| r == first)
            {
                let sub_cwd = join_env_child(env, cwd, first);
                let out = env.exec("git", &["diff", "--", rest], Some(&sub_cwd)).await?;
                if !out.success() {
                    bail!("git diff failed: {}", out.stderr.trim());
                }
                return Ok(out.stdout);
            }
            Ok(String::new())
        }
        _ => {
            let out = env.exec("git", &["diff", "--", rel_path], Some(cwd)).await?;
            if !out.success() {
                bail!("git diff failed: {}", out.stderr.trim());
            }
            Ok(out.stdout)
        }
    }
}

async fn create_sibling_link(env: &ExecutionEnv, src_env: &str, dst_env: &str) -> Result<()> {
    if env.is_wsl() {
        let out = env.exec("ln", &["-s", src_env, dst_env], None).await?;
        if !out.success() {
            bail!("ln -s failed: {}", out.stderr.trim());
        }
        return Ok(());
    }
    let src = Path::new(src_env);
    let dst = Path::new(dst_env);
    create_local_link(src, dst)
}

async fn remove_sibling_link_if_exists(env: &ExecutionEnv, dst_env: &str) -> Result<bool> {
    if env.is_wsl() {
        let test = env.exec("test", &["-L", dst_env], None).await?;
        if !test.success() {
            return Ok(false);
        }
        let rm = env.exec("rm", &["-f", dst_env], None).await?;
        if !rm.success() {
            bail!("移除软链失败: {}", rm.stderr.trim());
        }
        return Ok(true);
    }
    let dst = Path::new(dst_env);
    if !is_reparse_or_symlink(dst) {
        return Ok(false);
    }
    remove_local_link(dst)?;
    Ok(true)
}

fn is_reparse_or_symlink(path: &Path) -> bool {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return false;
    };
    let is_symlink = meta.file_type().is_symlink();
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        is_symlink || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0)
    }
    #[cfg(not(windows))]
    {
        is_symlink
    }
}

#[cfg(unix)]
fn create_local_link(src: &Path, dst: &Path) -> Result<()> {
    std::os::unix::fs::symlink(src, dst)
        .with_context(|| format!("创建软链失败: {} -> {}", dst.display(), src.display()))
}

#[cfg(unix)]
fn remove_local_link(dst: &Path) -> Result<()> {
    std::fs::remove_file(dst).with_context(|| format!("移除软链失败: {}", dst.display()))
}

#[cfg(windows)]
fn create_local_link(src: &Path, dst: &Path) -> Result<()> {
    if src.is_dir() {
        if std::os::windows::fs::symlink_dir(src, dst).is_ok() {
            return Ok(());
        }
        // Fallback to NTFS directory junction (`mklink /J`) which requires no Administrator privileges.
        use std::os::windows::process::CommandExt as _;
        let status = std::process::Command::new("cmd")
            .args([
                "/C",
                "mklink",
                "/J",
                &dst.to_string_lossy(),
                &src.to_string_lossy(),
            ])
            .creation_flags(0x0800_0000)
            .status()
            .with_context(|| format!("创建目录联接失败: {}", dst.display()))?;
        if status.success() {
            return Ok(());
        }
        bail!(
            "无法创建目录联接 {} -> {}（请确认磁盘为 NTFS 或开启开发者模式）",
            dst.display(),
            src.display()
        );
    }
    if std::os::windows::fs::symlink_file(src, dst).is_ok() {
        return Ok(());
    }
    // Hard link fallback for sibling files on the same NTFS volume; otherwise copy read-only context.
    if std::fs::hard_link(src, dst).is_ok() {
        return Ok(());
    }
    std::fs::copy(src, dst)
        .map(|_| ())
        .with_context(|| format!("链接兄弟文件失败: {} -> {}", dst.display(), src.display()))
}

#[cfg(windows)]
fn remove_local_link(dst: &Path) -> Result<()> {
    // Removing a directory symlink / NTFS junction uses `remove_dir` (never traverses into target).
    if std::fs::remove_dir(dst).is_ok() {
        return Ok(());
    }
    std::fs::remove_file(dst).with_context(|| format!("移除链接失败: {}", dst.display()))
}

pub fn parse_worktree_porcelain(raw: &str) -> Vec<WorktreeInfo> {
    let mut list = Vec::new();
    let mut cur_path: Option<String> = None;
    let mut cur_head: Option<String> = None;
    let mut cur_branch: Option<String> = None;

    let flush = |list: &mut Vec<WorktreeInfo>,
                 path: &mut Option<String>,
                 head: &mut Option<String>,
                 branch: &mut Option<String>| {
        if let Some(p) = path.take() {
            let is_main = list.is_empty();
            list.push(WorktreeInfo {
                path: p,
                head: head.take(),
                branch: branch.take(),
                is_main,
            });
        }
    };

    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            flush(&mut list, &mut cur_path, &mut cur_head, &mut cur_branch);
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("worktree ") {
            flush(&mut list, &mut cur_path, &mut cur_head, &mut cur_branch);
            cur_path = Some(rest.to_string());
        } else if let Some(rest) = trimmed.strip_prefix("HEAD ") {
            cur_head = Some(rest.to_string());
        } else if let Some(rest) = trimmed.strip_prefix("branch ") {
            let short = rest.strip_prefix("refs/heads/").unwrap_or(rest);
            cur_branch = Some(short.to_string());
        }
    }
    flush(&mut list, &mut cur_path, &mut cur_head, &mut cur_branch);
    list
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    #[test]
    fn parses_git_worktree_porcelain_blocks() {
        let raw = "worktree /repo/main\nHEAD abc123\nbranch refs/heads/main\n\nworktree /repo/wt-1\nHEAD def456\nbranch refs/heads/feat/wt-1\n";
        let items = parse_worktree_porcelain(raw);
        assert_eq!(items.len(), 2);
        assert!(items[0].is_main);
        assert_eq!(items[0].branch.as_deref(), Some("main"));
        assert!(!items[1].is_main);
        assert_eq!(items[1].branch.as_deref(), Some("feat/wt-1"));
    }

    #[test]
    fn safe_worktree_slug_sanitizes_unicode_and_spaces() {
        assert_eq!(safe_worktree_slug("finance", "workspace"), "finance");
        assert_eq!(safe_worktree_slug("金融 v1.6.0", "workspace"), "v1.6.0");
        assert_eq!(safe_worktree_slug("金融系统", "workspace"), "workspace");
        assert_eq!(
            safe_worktree_slug("feat/code-refactor", "wt"),
            "feat-code-refactor"
        );
    }

    fn init_git_repo(dir: &Path) {
        std::fs::create_dir_all(dir).expect("mkdir");
        assert!(Command::new("git").args(["init"]).current_dir(dir).status().unwrap().success());
        assert!(
            Command::new("git")
                .args(["config", "user.email", "test@example.com"])
                .current_dir(dir)
                .status()
                .unwrap()
                .success()
        );
        assert!(
            Command::new("git")
                .args(["config", "user.name", "Test"])
                .current_dir(dir)
                .status()
                .unwrap()
                .success()
        );
        std::fs::write(dir.join("README.md"), "hello\n").expect("write");
        assert!(Command::new("git").args(["add", "."]).current_dir(dir).status().unwrap().success());
        assert!(
            Command::new("git")
                .args(["commit", "-m", "init"])
                .current_dir(dir)
                .status()
                .unwrap()
                .success()
        );
    }

    #[tokio::test]
    async fn detects_creates_promotes_demotes_diffs_and_cleans_multi_repo_worktree() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let root = tmp.path().join("workspace");
        let repo_a = root.join("backend");
        let repo_b = root.join("frontend");
        let docs = root.join("docs");
        init_git_repo(&repo_a);
        init_git_repo(&repo_b);
        std::fs::create_dir_all(&docs).expect("docs");
        std::fs::write(docs.join("spec.md"), "spec").expect("spec");

        let env = ExecutionEnv::Local;
        let root_str = root.to_string_lossy().into_owned();
        assert_eq!(
            detect_repo_kind(&env, &root_str),
            RepoKind::MultiRepo(vec!["backend".into(), "frontend".into()])
        );

        let wt_dir = tmp.path().join("wt-out");
        let wt_str = wt_dir.to_string_lossy().into_owned();
        let wt = create_multi_repo_worktree(
            &env,
            &root_str,
            &["backend".into()],
            "aio/test-multi",
            &wt_str,
            &WorktreeCreateOptions::default(),
        )
        .await
        .expect("create multi worktree");
        assert_eq!(wt.branch.as_deref(), Some("aio/test-multi"));
        assert!(wt_dir.join("backend/.git").exists());
        assert!(is_reparse_or_symlink(&wt_dir.join("frontend")));
        assert!(is_reparse_or_symlink(&wt_dir.join("docs")));

        // Inspect status before promotion
        let st = inspect_multi_worktree(&env, &wt_str)
            .expect("inspect")
            .expect("manifest exists");
        assert_eq!(st.isolated_repos, vec!["backend"]);
        assert_eq!(st.available_repos, vec!["frontend"]);

        // Dynamically promote `frontend` into an isolated worktree on the same branch
        let promoted = promote_subrepo_to_worktree(
            &env,
            &wt_str,
            "frontend",
            &WorktreeCreateOptions::default(),
        )
        .await
        .expect("promote frontend");
        assert_eq!(promoted.isolated_repos, vec!["backend", "frontend"]);
        assert!(promoted.available_repos.is_empty());
        assert!(!is_reparse_or_symlink(&wt_dir.join("frontend")));
        assert!(wt_dir.join("frontend/.git").exists());

        // Modify a file inside the isolated backend worktree and verify aggregated diff
        std::fs::write(wt_dir.join("backend/README.md"), "hello\nmodified\n").expect("edit");
        let changed = changed_files(&env, &wt_str).await.expect("changed files");
        assert_eq!(changed.len(), 1);
        assert_eq!(changed[0].path, "backend/README.md");

        let diff = file_diff(&env, &wt_str, "backend/README.md")
            .await
            .expect("diff");
        assert!(diff.contains("+modified"));

        // Clean `frontend` can be demoted back to symlink; dirty `backend` cannot
        assert!(demote_subrepo_from_worktree(&env, &wt_str, "backend").await.is_err());
        let demoted = demote_subrepo_from_worktree(&env, &wt_str, "frontend")
            .await
            .expect("demote clean frontend");
        assert_eq!(demoted.isolated_repos, vec!["backend"]);
        assert_eq!(demoted.available_repos, vec!["frontend"]);
        assert!(is_reparse_or_symlink(&wt_dir.join("frontend")));

        // Clean up multi-repo worktree and verify original repos remain untouched
        remove_worktree_auto(&env, &root_str, &wt_str, true)
            .await
            .expect("remove multi worktree");
        assert!(!wt_dir.exists());
        assert_eq!(
            std::fs::read_to_string(repo_a.join("README.md")).unwrap(),
            "hello\n"
        );
        assert!(docs.join("spec.md").exists());
    }
}
