//! Unified Windows / WSL / POSIX path normalization and display helpers.
//!
//! Centralizes handling of Windows extended prefixes (`\\?\`, `\\?\UNC\`) and WSL UNC variants
//! (`\\wsl.localhost\<distro>\...`, `\\wsl$\<distro>\...`) so workspace containment checks,
//! breadcrumbs, tab deduplication, build commands, and copy-path references never drift apart.

use std::path::Path;

use aio_platform::ExecutionEnv;
use aio_platform::env::{detect_wsl_env_from_host_path, map_host_to_wsl_path};

/// Strips Windows extended-length prefixes (`\\?\UNC\` -> `\\`, `\\?\` -> ``).
pub fn strip_windows_extended_prefix(raw: &str) -> String {
    if let Some(rest) = raw.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = raw.strip_prefix(r"\\?\") {
        rest.to_owned()
    } else {
        raw.to_owned()
    }
}

/// Normalizes a host path into a canonical `/`-separated form for prefix/containment checks:
/// - Strips `\\?\UNC\` and `\\?\`
/// - Converts `\` to `/`
/// - Unifies `//wsl$/` and `//wsl.localhost/` (case-insensitive) to `//wsl.localhost/`
/// - Trims trailing `/`
pub fn normalize_comparable_path(path: &Path) -> String {
    let raw = path.to_string_lossy();
    let stripped = strip_windows_extended_prefix(&raw);
    let slash = stripped.replace('\\', "/");
    let lower = slash.to_ascii_lowercase();
    let unified = if let Some(rest_idx) = lower
        .strip_prefix("//wsl$/")
        .map(|_| "//wsl$/".len())
        .or_else(|| {
            lower
                .strip_prefix("//wsl.localhost/")
                .map(|_| "//wsl.localhost/".len())
        }) {
        format!("//wsl.localhost/{}", &slash[rest_idx..])
    } else {
        slash
    };
    unified.trim_end_matches('/').to_owned()
}

/// Strips `workspace_root` from `path` across `\\?\UNC\`, `\\wsl.localhost\`, `\\wsl$\`, and
/// slash differences, returning a clean `/`-separated relative path.
pub fn strip_workspace_prefix(path: &Path, workspace_root: &Path) -> Option<String> {
    if let Ok(rel) = path.strip_prefix(workspace_root) {
        let relative = rel.to_string_lossy().replace('\\', "/");
        if !relative.is_empty() {
            return Some(relative);
        }
    }
    let norm_path = normalize_comparable_path(path);
    let norm_root = normalize_comparable_path(workspace_root);
    if norm_root.is_empty() {
        return None;
    }
    if let Some(rest) = norm_path.strip_prefix(&norm_root)
        && let Some(relative) = rest.strip_prefix('/')
        && !relative.is_empty()
    {
        return Some(relative.to_owned());
    }
    let lower_path = norm_path.to_ascii_lowercase();
    let lower_root = norm_root.to_ascii_lowercase();
    if lower_path.starts_with(&lower_root)
        && norm_path.len() > norm_root.len()
        && norm_path.as_bytes().get(norm_root.len()) == Some(&b'/')
    {
        return Some(norm_path[norm_root.len() + 1..].to_owned());
    }
    None
}

/// Formats an absolute host path cleanly for UI display or copy-path actions:
/// converts WSL UNC paths to clean POSIX paths (`/home/...`) and strips Windows `\\?\` prefixes.
pub fn format_clean_host_path(path: &Path) -> String {
    let raw = path.to_string_lossy();
    match detect_wsl_env_from_host_path(path) {
        ExecutionEnv::Wsl { distro } => map_host_to_wsl_path(&distro, &raw),
        ExecutionEnv::Local => strip_windows_extended_prefix(&raw),
    }
}

/// Formats a workspace root path concisely for switcher badges (`WSL · ~/project/demo`).
pub fn format_workspace_display_path(raw: &str) -> String {
    match detect_wsl_env_from_host_path(Path::new(raw)) {
        ExecutionEnv::Wsl { distro } => {
            let posix = map_host_to_wsl_path(&distro, raw);
            format!("WSL · {}", compact_posix_path(&posix))
        }
        ExecutionEnv::Local => {
            let clean = strip_windows_extended_prefix(raw);
            compact_posix_path(&clean)
        }
    }
}

/// Shortens `/home/<user>/...` to `~/...` and compacts deep middle segments.
pub fn compact_posix_path(path: &str) -> String {
    let shortened = if let Some(rest) = path.strip_prefix("/home/") {
        match rest.split_once('/') {
            Some((_, tail)) => format!("~/{tail}"),
            None => "~".to_owned(),
        }
    } else {
        path.to_owned()
    };
    let parts: Vec<&str> = shortened.split('/').filter(|s| !s.is_empty()).collect();
    if parts.len() > 4 {
        let head = parts[0];
        let tail = parts[parts.len() - 2..].join("/");
        if shortened.starts_with("~/") {
            format!("~/…/{tail}")
        } else {
            format!("/{head}/…/{tail}")
        }
    } else {
        shortened
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_and_strips_wsl_and_windows_extended_prefixes() {
        let ws_extended = Path::new(r"\\?\UNC\wsl.localhost\Ubuntu-24.04\home\dev\finance");
        let file_unc = Path::new(
            r"\\wsl.localhost\Ubuntu-24.04\home\dev\finance\backend\src\App.java",
        );
        let file_wsl_dollar =
            Path::new(r"\\wsl$\ubuntu-24.04\home\dev\finance\backend\src\App.java");

        assert_eq!(
            strip_workspace_prefix(file_unc, ws_extended).as_deref(),
            Some("backend/src/App.java")
        );
        assert_eq!(
            strip_workspace_prefix(file_wsl_dollar, ws_extended).as_deref(),
            Some("backend/src/App.java")
        );
        assert_eq!(
            format_clean_host_path(file_unc),
            "/home/dev/finance/backend/src/App.java"
        );
        assert_eq!(
            format_workspace_display_path(r"\\?\UNC\wsl.localhost\Ubuntu-24.04\home\dev\project\finance"),
            "WSL · ~/project/finance"
        );
    }

    #[test]
    fn compacts_deep_posix_paths_cleanly() {
        assert_eq!(
            compact_posix_path("/home/alice/work/org/team/repo"),
            "~/…/team/repo"
        );
        assert_eq!(
            compact_posix_path("/opt/services/a/b/c/app"),
            "/opt/…/c/app"
        );
    }
}
