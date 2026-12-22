use std::collections::HashMap;
use std::path::Path;

use aio_platform::worktree::{self, ChangedFile, RepoKind};
use anyhow::{Result, anyhow};

use super::{ExistingWorktreeInfo, WorkbenchService, is_image_path};
use crate::models::PreviewContent;

impl WorkbenchService {
    pub fn project_repo_kind(&self, project_id: &str) -> RepoKind {
        let Some(project) = self.get_project(project_id) else {
            return RepoKind::Plain;
        };
        worktree::detect_repo_kind(&project.env, &project.root_path)
    }

    pub async fn list_worktree_base_refs(
        &self,
        project_id: &str,
        selected_repos: Vec<String>,
    ) -> Vec<String> {
        let Some(project) = self.get_project(project_id) else {
            return Vec::new();
        };
        worktree::list_base_refs(&project.env, &project.root_path, &selected_repos).await
    }

    pub fn inspect_session_multi_worktree(
        &self,
        session_id: &str,
    ) -> Option<worktree::MultiWorktreeStatus> {
        let (project_id, cwd) = self.with_session(session_id, |snap| {
            snap.record
                .worktree_branch
                .as_ref()
                .map(|_| (snap.record.project_id.clone(), snap.record.cwd.clone()))
        })??;
        let project = self.get_project(&project_id)?;
        worktree::inspect_multi_worktree(&project.env, &cwd)
            .ok()
            .flatten()
    }

    pub async fn promote_session_worktree_repo(
        &self,
        session_id: &str,
        repo_name: &str,
        base_ref: Option<String>,
        fetch_remote: bool,
    ) -> Result<worktree::MultiWorktreeStatus> {
        let snap = self
            .session_snapshot(session_id)
            .ok_or_else(|| anyhow!("session not found: {session_id}"))?;
        let project = self
            .get_project(&snap.record.project_id)
            .ok_or_else(|| anyhow!("project not found"))?;
        worktree::promote_subrepo_to_worktree(
            &project.env,
            &snap.record.cwd,
            repo_name,
            &worktree::WorktreeCreateOptions {
                base_ref,
                fetch_remote,
                reuse_worktree: None,
            },
        )
        .await
    }

    pub fn list_project_worktrees(&self, project_id: &str) -> Vec<ExistingWorktreeInfo> {
        let mut by_cwd: HashMap<String, ExistingWorktreeInfo> = HashMap::new();
        let guard = self.sessions.read().expect("sessions lock");
        for snap in guard.values() {
            if snap.record.project_id != project_id || snap.record.archived {
                continue;
            }
            let Some(branch) = &snap.record.worktree_branch else {
                continue;
            };
            by_cwd
                .entry(snap.record.cwd.clone())
                .and_modify(|info| info.session_count += 1)
                .or_insert_with(|| ExistingWorktreeInfo {
                    cwd: snap.record.cwd.clone(),
                    branch: branch.clone(),
                    session_count: 1,
                });
        }
        let mut out: Vec<ExistingWorktreeInfo> = by_cwd.into_values().collect();
        out.sort_by(|a, b| a.branch.cmp(&b.branch));
        out
    }

    pub fn worktree_shared_count(&self, session_id: &str) -> usize {
        let guard = self.sessions.read().expect("sessions lock");
        let Some(target) = guard.get(session_id) else {
            return 0;
        };
        if target.record.worktree_branch.is_none() {
            return 0;
        }
        guard
            .values()
            .filter(|s| s.record.worktree_branch.is_some() && s.record.cwd == target.record.cwd)
            .count()
    }

    pub async fn demote_session_worktree_repo(
        &self,
        session_id: &str,
        repo_name: &str,
    ) -> Result<worktree::MultiWorktreeStatus> {
        let snap = self
            .session_snapshot(session_id)
            .ok_or_else(|| anyhow!("session not found: {session_id}"))?;
        let project = self
            .get_project(&snap.record.project_id)
            .ok_or_else(|| anyhow!("project not found"))?;
        worktree::demote_subrepo_from_worktree(&project.env, &snap.record.cwd, repo_name).await
    }

    pub async fn changed_files(&self, session_id: &str) -> Result<Vec<ChangedFile>> {
        let snap = self
            .session_snapshot(session_id)
            .ok_or_else(|| anyhow!("session not found"))?;
        let project = self
            .get_project(&snap.record.project_id)
            .ok_or_else(|| anyhow!("project not found"))?;
        worktree::changed_files(&project.env, &snap.record.cwd).await
    }

    pub async fn load_preview(&self, session_id: &str, raw_path: &str) -> PreviewContent {
        let Some(snap) = self.session_snapshot(session_id) else {
            return PreviewContent::Error {
                path: raw_path.to_string(),
                message: "会话不存在".to_string(),
            };
        };
        let Some(project) = self.get_project(&snap.record.project_id) else {
            return PreviewContent::Error {
                path: raw_path.to_string(),
                message: "项目不存在".to_string(),
            };
        };

        let resolved =
            if raw_path.starts_with('/') || aio_platform::env::is_windows_host_path(raw_path) {
                raw_path.to_string()
            } else {
                format!("{}/{}", snap.record.cwd.trim_end_matches('/'), raw_path)
            };

        if is_image_path(&resolved) {
            let host_path = project.env.to_host_path(&resolved);
            if tokio::fs::metadata(&host_path).await.is_ok() {
                return PreviewContent::Image {
                    path: resolved,
                    host_path,
                };
            }
        }

        match project
            .env
            .read_file_bytes(&resolved, 2 * 1024 * 1024)
            .await
        {
            Ok(bytes) => PreviewContent::Text {
                path: resolved,
                content: String::from_utf8_lossy(&bytes).into_owned(),
                is_diff: false,
            },
            Err(err) => PreviewContent::Error {
                path: resolved,
                message: err.to_string(),
            },
        }
    }

    pub async fn load_file_diff(&self, session_id: &str, rel_path: &str) -> PreviewContent {
        let Some(snap) = self.session_snapshot(session_id) else {
            return PreviewContent::Error {
                path: rel_path.to_string(),
                message: "会话不存在".to_string(),
            };
        };
        let Some(project) = self.get_project(&snap.record.project_id) else {
            return PreviewContent::Error {
                path: rel_path.to_string(),
                message: "项目不存在".to_string(),
            };
        };
        match worktree::file_diff(&project.env, &snap.record.cwd, rel_path).await {
            Ok(diff) if !diff.trim().is_empty() => PreviewContent::Text {
                path: rel_path.to_string(),
                content: diff,
                is_diff: true,
            },
            Ok(_) => self.load_preview(session_id, rel_path).await,
            Err(err) => PreviewContent::Error {
                path: rel_path.to_string(),
                message: err.to_string(),
            },
        }
    }
}

/// Fast bounded file walk for `@` file path autocomplete (skips VCS & build output folders).
pub fn list_workspace_files(root_dir: &str, max_files: usize) -> Vec<String> {
    let root = Path::new(root_dir);
    if !root.is_dir() {
        return Vec::new();
    }
    const SKIP_DIRS: &[&str] = &[
        ".git",
        "target",
        "node_modules",
        "dist",
        "build",
        ".next",
        ".venv",
        "__pycache__",
        ".idea",
        ".cache",
        "vendor",
    ];
    let mut stack = vec![root.to_path_buf()];
    let mut out = Vec::new();
    while let Some(dir) = stack.pop() {
        if out.len() >= max_files {
            break;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut child_dirs = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            if path.is_dir() {
                if !SKIP_DIRS.contains(&name) {
                    child_dirs.push(path);
                }
            } else if path.is_file()
                && let Ok(rel) = path.strip_prefix(root)
            {
                out.push(rel.to_string_lossy().replace('\\', "/"));
                if out.len() >= max_files {
                    break;
                }
            }
        }
        for d in child_dirs.into_iter().rev() {
            stack.push(d);
        }
    }
    out.sort();
    out
}
