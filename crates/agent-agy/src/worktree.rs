use std::path::Path;

use aio_platform::ExecutionEnv;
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

#[derive(Debug, Clone, Serialize, Deserialize)]
struct MultiWorktreeManifest {
    repo_root: String,
    branch: String,
    selected_repos: Vec<String>,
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

pub async fn list_worktrees(env: &ExecutionEnv, repo_root: &str) -> Result<Vec<WorktreeInfo>> {
    let out = env
        .exec("git", &["worktree", "list", "--porcelain"], Some(repo_root))
        .await?;
    if !out.success() {
        bail!("git worktree list failed: {}", out.stderr.trim());
    }
    Ok(parse_worktree_porcelain(&out.stdout))
}

/// Creates a new isolated git worktree + branch inside `env` for a single-repo project.
pub async fn create_worktree(
    env: &ExecutionEnv,
    repo_root: &str,
    branch_name: &str,
    target_dir: &str,
) -> Result<WorktreeInfo> {
    let out = env
        .exec(
            "git",
            &["worktree", "add", "-b", branch_name, target_dir],
            Some(repo_root),
        )
        .await?;
    if !out.success() {
        bail!(
            "git worktree add failed for branch '{}': {}",
            branch_name,
            out.stderr.trim()
        );
    }
    Ok(WorktreeInfo {
        path: target_dir.to_string(),
        branch: Some(branch_name.to_string()),
        head: None,
        is_main: false,
    })
}

/// Creates an aggregated multi-repo worktree workspace:
/// - Each selected child repository gets an isolated `git worktree add -b <branch_name>`.
/// - Other non-hidden sibling entries (docs, configs, unselected repos) are symlinked for read context.
/// - On partial failure, rolls back all already-created child worktrees cleanly.
pub async fn create_multi_repo_worktree(
    env: &ExecutionEnv,
    repo_root: &str,
    selected_repos: &[String],
    branch_name: &str,
    target_root: &str,
) -> Result<WorktreeInfo> {
    if selected_repos.is_empty() {
        bail!("请至少选择一个需要隔离的子仓库");
    }

    let host_target = env.to_host_path(target_root);
    tokio::fs::create_dir_all(&host_target)
        .await
        .with_context(|| format!("failed to create worktree root '{}'", host_target.display()))?;

    let mut created: Vec<(String, String)> = Vec::new();
    for repo_name in selected_repos {
        let sub_src = format!("{}/{}", repo_root.trim_end_matches('/'), repo_name);
        let sub_dst = format!("{}/{}", target_root.trim_end_matches('/'), repo_name);
        let out = env
            .exec(
                "git",
                &["worktree", "add", "-b", branch_name, &sub_dst],
                Some(&sub_src),
            )
            .await;

        match out {
            Ok(res) if res.success() => {
                created.push((sub_src, sub_dst));
            }
            Ok(res) => {
                rollback_multi_worktrees(env, &created, &host_target).await;
                bail!(
                    "子仓库 '{}' 创建 Worktree 失败 (branch '{}'): {}",
                    repo_name,
                    branch_name,
                    res.stderr.trim()
                );
            }
            Err(err) => {
                rollback_multi_worktrees(env, &created, &host_target).await;
                return Err(err);
            }
        }
    }

    // Symlink remaining non-hidden sibling entries so docs/configs/reference repos stay accessible.
    let host_src_root = env.to_host_path(repo_root);
    if let Ok(entries) = std::fs::read_dir(&host_src_root) {
        for entry in entries.flatten() {
            let Some(name) = entry.file_name().to_str().map(ToOwned::to_owned) else {
                continue;
            };
            if name.starts_with('.') || selected_repos.iter().any(|s| s == &name) {
                continue;
            }
            let link_dst = host_target.join(&name);
            let link_src = entry.path();
            if !link_dst.exists() {
                let _ = create_symlink(&link_src, &link_dst);
            }
        }
    }

    // Persist manifest so teardown knows exact sub-repo worktrees vs symlinks.
    let manifest = MultiWorktreeManifest {
        repo_root: repo_root.to_string(),
        branch: branch_name.to_string(),
        selected_repos: selected_repos.to_vec(),
    };
    let manifest_bytes = serde_json::to_vec_pretty(&manifest)?;
    tokio::fs::write(host_target.join(MULTI_WORKTREE_MANIFEST), manifest_bytes).await?;

    Ok(WorktreeInfo {
        path: target_root.to_string(),
        branch: Some(branch_name.to_string()),
        head: None,
        is_main: false,
    })
}

async fn rollback_multi_worktrees(
    env: &ExecutionEnv,
    created: &[(String, String)],
    host_target: &Path,
) {
    for (sub_src, sub_dst) in created {
        let _ = env
            .exec("git", &["worktree", "remove", "--force", sub_dst], Some(sub_src))
            .await;
    }
    let _ = tokio::fs::remove_dir_all(host_target).await;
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
/// without touching original source repositories behind symlinks.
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
            let sub_src = format!(
                "{}/{}",
                manifest.repo_root.trim_end_matches('/'),
                repo_name
            );
            let sub_dst = format!("{}/{}", worktree_path.trim_end_matches('/'), repo_name);
            let _ = remove_worktree(env, &sub_src, &sub_dst, force).await;
        }
        // Unlink symlinks and remove manifest/root safely.
        if let Ok(entries) = std::fs::read_dir(&host_wt) {
            for entry in entries.flatten() {
                let p = entry.path();
                if p.is_symlink() || p.is_file() {
                    let _ = std::fs::remove_file(&p);
                }
            }
        }
        let _ = tokio::fs::remove_dir_all(&host_wt).await;
        return Ok(());
    }
    remove_worktree(env, repo_root, worktree_path, force).await
}

/// Returns changed files for either a single Git repo or aggregated across child repos in a multi-repo directory.
pub async fn changed_files(env: &ExecutionEnv, cwd: &str) -> Result<Vec<ChangedFile>> {
    match detect_repo_kind(env, cwd) {
        RepoKind::SingleGit => changed_files_single(env, cwd, None).await,
        RepoKind::MultiRepo(sub_repos) => {
            let host_cwd = env.to_host_path(cwd);
            let mut all = Vec::new();
            for repo_name in sub_repos {
                // Skip symlinked read-only reference repos inside a multi-repo worktree.
                if host_cwd.join(&repo_name).is_symlink() {
                    continue;
                }
                let sub_cwd = format!("{}/{}", cwd.trim_end_matches('/'), repo_name);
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
                let sub_cwd = format!("{}/{}", cwd.trim_end_matches('/'), first);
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

#[cfg(unix)]
fn create_symlink(src: &Path, dst: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(src, dst)
}

#[cfg(windows)]
fn create_symlink(src: &Path, dst: &Path) -> std::io::Result<()> {
    if src.is_dir() {
        std::os::windows::fs::symlink_dir(src, dst)
    } else {
        std::os::windows::fs::symlink_file(src, dst)
    }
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
    async fn detects_creates_diffs_and_cleans_multi_repo_worktree() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let root = tmp.path().join("erp");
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
        )
        .await
        .expect("create multi worktree");
        assert_eq!(wt.branch.as_deref(), Some("aio/test-multi"));
        assert!(wt_dir.join("backend/.git").exists());
        assert!(wt_dir.join("frontend").is_symlink());
        assert!(wt_dir.join("docs").is_symlink());

        // Modify a file inside the isolated backend worktree and verify aggregated diff
        std::fs::write(wt_dir.join("backend/README.md"), "hello\nmodified\n").expect("edit");
        let changed = changed_files(&env, &wt_str).await.expect("changed files");
        assert_eq!(changed.len(), 1);
        assert_eq!(changed[0].path, "backend/README.md");

        let diff = file_diff(&env, &wt_str, "backend/README.md")
            .await
            .expect("diff");
        assert!(diff.contains("+modified"));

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
