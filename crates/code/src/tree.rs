//! Lazy project file tree with IDEA-style Compact Middle Packages and Git repo markers.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use ide_vfs::natural_cmp;

/// Directories hidden by default unless `show_hidden` is enabled.
const DEFAULT_HIDDEN_DIRS: &[&str] = &[
    ".git",
    ".idea",
    ".worktrees",
    "target",
    "node_modules",
    "__pycache__",
    ".pytest_cache",
    ".mypy_cache",
];

/// A single flattened visible row in the lazy Project tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeRow {
    pub path: PathBuf,
    pub display_name: String,
    pub is_dir: bool,
    pub is_git_repo: bool,
    pub is_hidden: bool,
    pub depth: usize,
    pub expanded: bool,
}

#[derive(Debug, Clone)]
struct RawEntry {
    path: PathBuf,
    name: String,
    is_dir: bool,
    is_git_repo: bool,
    is_hidden: bool,
}

/// Builds the visible flattened rows of `workspace_root`, reading only directories present
/// in `expanded` (strictly lazy).
pub fn flatten_tree(
    workspace_root: &Path,
    expanded: &HashSet<PathBuf>,
    show_hidden: bool,
    compact_packages: bool,
) -> Vec<TreeRow> {
    let mut rows = Vec::new();
    append_children(
        workspace_root,
        0,
        expanded,
        show_hidden,
        compact_packages,
        &mut rows,
    );
    rows
}

/// Expands every ancestor directory between `workspace_root` and `file_path` so
/// "Select Opened File" reveals `file_path` in the flattened tree.
pub fn expand_ancestors_to_file(
    workspace_root: &Path,
    file_path: &Path,
    expanded: &mut HashSet<PathBuf>,
    show_hidden: bool,
    compact_packages: bool,
) {
    let ws = fs::canonicalize(workspace_root).unwrap_or_else(|_| workspace_root.to_path_buf());
    let target = fs::canonicalize(file_path).unwrap_or_else(|_| file_path.to_path_buf());
    if !target.starts_with(&ws) {
        return;
    }

    // Walk top-down so compacted package chains add their terminal compacted directory path.
    let mut current_dir = ws;
    loop {
        let children = list_display_children(&current_dir, show_hidden, compact_packages);
        let Some(next) = children
            .into_iter()
            .find(|entry| entry.is_dir && target.starts_with(&entry.path) && target != entry.path)
        else {
            break;
        };
        expanded.insert(next.path.clone());
        current_dir = next.path;
    }
}

fn append_children(
    dir: &Path,
    depth: usize,
    expanded: &HashSet<PathBuf>,
    show_hidden: bool,
    compact_packages: bool,
    out: &mut Vec<TreeRow>,
) {
    let entries = list_display_children(dir, show_hidden, compact_packages);
    for entry in entries {
        let is_expanded = entry.is_dir && expanded.contains(&entry.path);
        let path = entry.path.clone();
        out.push(TreeRow {
            path: entry.path,
            display_name: entry.name,
            is_dir: entry.is_dir,
            is_git_repo: entry.is_git_repo,
            is_hidden: entry.is_hidden,
            depth,
            expanded: is_expanded,
        });
        if is_expanded {
            append_children(
                &path,
                depth + 1,
                expanded,
                show_hidden,
                compact_packages,
                out,
            );
        }
    }
}

fn list_display_children(dir: &Path, show_hidden: bool, compact_packages: bool) -> Vec<RawEntry> {
    let mut entries = read_dir_filtered(dir, show_hidden);
    if compact_packages {
        for entry in &mut entries {
            if entry.is_dir && !entry.is_git_repo {
                compact_single_child_chain(entry, show_hidden);
            }
        }
    }
    entries.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| natural_cmp(&a.name, &b.name))
    });
    entries
}

fn read_dir_filtered(dir: &Path, show_hidden: bool) -> Vec<RawEntry> {
    let Ok(read_dir) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in read_dir.flatten() {
        let name = item.file_name().to_string_lossy().into_owned();
        let path = item.path();
        let is_dir = item.file_type().map(|t| t.is_dir()).unwrap_or(false);
        let is_hidden =
            name.starts_with('.') || (is_dir && DEFAULT_HIDDEN_DIRS.contains(&name.as_str()));
        if !show_hidden && is_hidden {
            continue;
        }
        let is_git_repo = is_dir && path.join(".git").exists();
        out.push(RawEntry {
            path,
            name,
            is_dir,
            is_git_repo,
            is_hidden,
        });
    }
    out
}

/// IDEA-style Compact Middle Packages: collapses a chain of directories that each contain
/// only one visible subdirectory (and no files) into a single display row.
/// Uses `.` inside JVM source roots (`src/main/java`, `src/test/java`, `src/main/kotlin`)
/// and `/` elsewhere.
fn compact_single_child_chain(entry: &mut RawEntry, show_hidden: bool) {
    let mut guard = 0usize;
    while guard < 16 {
        guard += 1;
        // Stop compacting at JVM source root boundaries so `src/main/java` stays distinct
        // from the Java package row (`com.acme.order.service`) directly beneath it.
        if is_jvm_source_root(&entry.path) {
            break;
        }
        let children = read_dir_filtered(&entry.path, show_hidden);
        if children.len() != 1 || !children[0].is_dir || children[0].is_git_repo {
            break;
        }
        let only = &children[0];
        let sep = if is_jvm_package_dir(&entry.path) {
            '.'
        } else {
            '/'
        };
        entry.name.push(sep);
        entry.name.push_str(&only.name);
        entry.path = only.path.clone();
    }
}

fn is_jvm_source_root(path: &Path) -> bool {
    let norm = path.to_string_lossy().replace('\\', "/");
    norm.ends_with("/src/main/java")
        || norm.ends_with("/src/test/java")
        || norm.ends_with("/src/main/kotlin")
        || norm.ends_with("/src/test/kotlin")
}

fn is_jvm_package_dir(path: &Path) -> bool {
    let norm = path.to_string_lossy().replace('\\', "/");
    norm.contains("/src/main/java/")
        || norm.contains("/src/test/java/")
        || norm.contains("/src/main/kotlin/")
        || norm.contains("/src/test/kotlin/")
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn compacts_java_middle_packages_and_reveals_nested_file() {
        let ws = tempdir().unwrap();
        let pkg = ws.path().join("svc/src/main/java/com/acme/order/service");
        fs::create_dir_all(&pkg).unwrap();
        fs::create_dir_all(ws.path().join("svc/.git")).unwrap();
        let file = pkg.join("OrderService.java");
        fs::write(&file, "class OrderService {}").unwrap();

        let mut expanded = HashSet::new();
        expand_ancestors_to_file(ws.path(), &file, &mut expanded, false, true);
        let rows = flatten_tree(ws.path(), &expanded, false, true);

        assert!(
            rows.iter()
                .any(|r| r.display_name == "com.acme.order.service" && r.is_dir),
            "expected compacted Java package row, got: {rows:?}"
        );
        assert!(
            rows.iter()
                .any(|r| r.display_name == "OrderService.java" && !r.is_dir),
            "expected revealed Java file row"
        );
        assert!(rows[0].is_git_repo, "svc should be marked as a git repo");
    }
}
