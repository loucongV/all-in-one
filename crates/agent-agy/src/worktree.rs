use aio_platform::ExecutionEnv;
use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};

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

/// Creates a new isolated git worktree + branch inside `env` so concurrent sessions
/// never collide on the same working directory.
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

pub async fn changed_files(env: &ExecutionEnv, cwd: &str) -> Result<Vec<ChangedFile>> {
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
            let path = line[3..].trim().to_string();
            if path.is_empty() {
                None
            } else {
                Some(ChangedFile { status, path })
            }
        })
        .collect();
    Ok(files)
}

pub async fn file_diff(env: &ExecutionEnv, cwd: &str, rel_path: &str) -> Result<String> {
    let out = env
        .exec("git", &["diff", "--", rel_path], Some(cwd))
        .await?;
    if !out.success() {
        bail!("git diff failed: {}", out.stderr.trim());
    }
    Ok(out.stdout)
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
}
