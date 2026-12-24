//! Shared Local/WSL directory browsing utilities used by both the Agent "Add Project" modal
//! and the Code Workbench "Open Workspace" modal so path normalization, hidden-directory
//! filtering, and repository classification stay in a single source of truth.

use std::path::PathBuf;

use aio_platform::ExecutionEnv;
use aio_platform::worktree::{RepoKind, detect_repo_kind_local};
use aio_workbench::is_image_path;

/// A single subdirectory returned by [`list_subdirectories`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirEntry {
    pub name: String,
    pub env_path: String,
    pub host_path: PathBuf,
    pub repo_kind: RepoKind,
}

/// Returns a sensible starting directory string (env-native) for `env`.
pub fn initial_env_browse_dir(env: &ExecutionEnv) -> String {
    if env.is_wsl() {
        if env.to_host_path("/home").is_dir() {
            "/home".to_string()
        } else {
            "/".to_string()
        }
    } else {
        dirs::home_dir()
            .map(|d| d.to_string_lossy().into_owned())
            .unwrap_or_else(|| "/".to_string())
    }
}

/// Resolves a user-entered path (which may be `~/...`, Windows UNC, or WSL POSIX)
/// into a host-readable `PathBuf` for `env`.
pub fn resolve_input_host_path(env: &ExecutionEnv, trimmed: &str) -> PathBuf {
    if aio_platform::env::is_windows_host_path(trimmed) {
        return PathBuf::from(trimmed);
    }
    if env.is_wsl() {
        return env.to_host_path(trimmed);
    }
    if let Some(rest) = trimmed.strip_prefix("~/") {
        dirs::home_dir()
            .map(|h| h.join(rest))
            .unwrap_or_else(|| PathBuf::from(trimmed))
    } else {
        PathBuf::from(trimmed)
    }
}

/// Lists child directories of `dir_path` inside `env`, classified as SingleGit, MultiRepo, or Plain.
///
/// Maps WSL POSIX paths to Windows UNC (`\\wsl.localhost\<distro>\...`) when browsing a WSL
/// environment from a Windows host, and maps discovered entries back to env-native paths.
pub fn list_subdirectories(
    env: &ExecutionEnv,
    dir_path: &str,
    include_hidden: bool,
) -> Vec<DirEntry> {
    let trimmed = dir_path.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let host_dir = env.to_host_path(trimmed);
    let Ok(entries) = std::fs::read_dir(&host_dir) else {
        return Vec::new();
    };
    let mut dirs = Vec::new();
    for entry in entries.flatten() {
        let host_path = entry.path();
        if !host_path.is_dir() {
            continue;
        }
        let Some(name) = host_path.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        if name == ".git" || (!include_hidden && name.starts_with('.')) {
            continue;
        }
        let repo_kind = detect_repo_kind_local(&host_path);
        let env_path = env.to_env_path(&host_path);
        dirs.push(DirEntry {
            name: name.to_string(),
            env_path,
            host_path,
            repo_kind,
        });
    }
    dirs.sort_by_key(|a| a.name.to_lowercase());
    dirs.truncate(200);
    dirs
}

/// Lists subdirectories and image files under a host-readable directory path.
pub fn list_dirs_and_images(dir_path: &str) -> Vec<(String, String, bool)> {
    let trimmed = dir_path.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let Ok(entries) = std::fs::read_dir(trimmed) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        if name.starts_with('.') {
            continue;
        }
        let full = path.to_string_lossy().into_owned();
        if path.is_dir() {
            out.push((name.to_string(), full, true));
        } else if path.is_file() && is_image_path(&full) {
            out.push((name.to_string(), full, false));
        }
    }
    out.sort_by(|a, b| {
        b.2.cmp(&a.2)
            .then_with(|| a.0.to_lowercase().cmp(&b.0.to_lowercase()))
    });
    out.truncate(200);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_hidden_and_git_dirs_and_sorts_case_insensitively() {
        let root = std::env::temp_dir().join(format!("aio-dir-browser-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::create_dir_all(root.join(".hidden")).unwrap();
        std::fs::create_dir_all(root.join("zeta")).unwrap();
        std::fs::create_dir_all(root.join("Alpha/.git")).unwrap();
        std::fs::write(root.join("plain.txt"), "x").unwrap();

        let visible = list_subdirectories(&ExecutionEnv::Local, &root.to_string_lossy(), false);
        let names: Vec<_> = visible.iter().map(|d| d.name.as_str()).collect();
        assert_eq!(names, vec!["Alpha", "zeta"]);
        assert_eq!(visible[0].repo_kind, RepoKind::SingleGit);
        assert_eq!(visible[1].repo_kind, RepoKind::Plain);

        let with_hidden = list_subdirectories(&ExecutionEnv::Local, &root.to_string_lossy(), true);
        let names_hidden: Vec<_> = with_hidden.iter().map(|d| d.name.as_str()).collect();
        assert_eq!(names_hidden, vec![".hidden", "Alpha", "zeta"]);

        let _ = std::fs::remove_dir_all(&root);
    }
}
