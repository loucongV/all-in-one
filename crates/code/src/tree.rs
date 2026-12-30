//! Lazy project file tree with IDEA-style semantic directory roles (Module, SourceRoot,
//! TestSourceRoot, ResourcesRoot, Excluded) and Compact Middle Packages.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use ide_vfs::natural_cmp;

/// Build/generated directories shown with muted excluded styling (like IDEA's `target`).
const EXCLUDED_DIRS: &[&str] = &[
    "target",
    "node_modules",
    "dist",
    "build",
    "__pycache__",
    ".pytest_cache",
    ".mypy_cache",
];

/// Internal VCS/IDE metadata directories hidden unless `show_hidden` is enabled.
const ALWAYS_HIDDEN_DIRS: &[&str] = &[".git", ".idea", ".worktrees"];

const MODULE_MARKERS: &[&str] = &[
    "pom.xml",
    "build.gradle",
    "build.gradle.kts",
    "settings.gradle",
    "settings.gradle.kts",
    "go.mod",
    "go.work",
    "Cargo.toml",
    "package.json",
    "pyproject.toml",
];

/// Semantic role of a directory row for IDEA-style visual hierarchy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TreeDirRole {
    Normal,
    Module,
    SourceRoot,
    TestSourceRoot,
    ResourcesRoot,
    Excluded,
}

/// A single flattened visible row in the lazy Project tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeRow {
    pub path: PathBuf,
    pub display_name: String,
    pub is_dir: bool,
    pub dir_role: TreeDirRole,
    pub is_git_repo: bool,
    pub is_dotfile: bool,
    pub depth: usize,
    pub expanded: bool,
}

#[derive(Debug, Clone)]
struct RawEntry {
    path: PathBuf,
    name: String,
    is_dir: bool,
    dir_role: TreeDirRole,
    is_git_repo: bool,
    is_dotfile: bool,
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

/// Builds the visible flattened subtree beneath a single expanded directory `dir` starting at
/// `child_depth`, allowing incremental folder expansion without re-reading the entire workspace.
pub fn flatten_dir_subtree(
    dir: &Path,
    child_depth: usize,
    expanded: &HashSet<PathBuf>,
    show_hidden: bool,
    compact_packages: bool,
) -> Vec<TreeRow> {
    let mut rows = Vec::new();
    append_children(
        dir,
        child_depth,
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
    // Prefer logical workspace containment first so symlinked files inside the workspace
    // reveal under their logical path rather than failing canonical prefix matching.
    let target = if let Some(rel) = crate::paths::strip_workspace_prefix(file_path, workspace_root)
    {
        let mut p = workspace_root.to_path_buf();
        for seg in rel.split('/').filter(|s| !s.is_empty()) {
            p.push(seg);
        }
        p
    } else {
        let ws_canon =
            fs::canonicalize(workspace_root).unwrap_or_else(|_| workspace_root.to_path_buf());
        let target_canon = fs::canonicalize(file_path).unwrap_or_else(|_| file_path.to_path_buf());
        let Ok(rel) = target_canon.strip_prefix(&ws_canon) else {
            return;
        };
        workspace_root.join(rel)
    };

    // Walk from the caller's `workspace_root` representation so inserted `expanded` keys match
    // `flatten_tree(workspace_root, ...)` on Windows (where `canonicalize` adds a `\\?\` prefix)
    // and macOS (where `/var` symlinks to `/private/var`).
    let mut current_dir = workspace_root.to_path_buf();
    let mut depth = 0usize;
    loop {
        let children = list_display_children(&current_dir, depth, show_hidden, compact_packages);
        let Some(next) = children
            .into_iter()
            .find(|entry| entry.is_dir && target.starts_with(&entry.path) && target != entry.path)
        else {
            break;
        };
        expanded.insert(next.path.clone());
        current_dir = next.path;
        depth += 1;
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
    let entries = list_display_children(dir, depth, show_hidden, compact_packages);
    for entry in entries {
        let is_expanded = entry.is_dir && expanded.contains(&entry.path);
        let path = entry.path.clone();
        out.push(TreeRow {
            path: entry.path,
            display_name: entry.name,
            is_dir: entry.is_dir,
            dir_role: entry.dir_role,
            is_git_repo: entry.is_git_repo,
            is_dotfile: entry.is_dotfile,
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

fn list_display_children(
    dir: &Path,
    depth: usize,
    show_hidden: bool,
    compact_packages: bool,
) -> Vec<RawEntry> {
    let mut entries = read_dir_filtered(dir, depth, show_hidden);
    if compact_packages && is_jvm_package_parent(dir) {
        for entry in &mut entries {
            if entry.is_dir && entry.dir_role == TreeDirRole::Normal && !entry.is_git_repo {
                compact_single_child_package_chain(entry, depth, show_hidden);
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

fn read_dir_filtered(dir: &Path, depth: usize, show_hidden: bool) -> Vec<RawEntry> {
    let effective_dir = aio_platform::env::resolve_wsl_symlink_host_path(dir);
    let preserve_logical = effective_dir != dir;
    let Ok(read_dir) = fs::read_dir(&effective_dir) else {
        return Vec::new();
    };

    // Collect entries in one pass and batch-resolve any symlinks whose target metadata cannot
    // be read directly over Windows' WSL 9P share (1 subprocess instead of N).
    let mut pending: Vec<(String, PathBuf, PathBuf, Option<fs::FileType>)> = Vec::new();
    let mut symlinks_to_resolve: Vec<PathBuf> = Vec::new();
    for item in read_dir.flatten() {
        let raw_name = item.file_name();
        let name = raw_name.to_string_lossy().into_owned();
        let physical_path = item.path();
        let logical_path = if preserve_logical {
            dir.join(&raw_name)
        } else {
            physical_path.clone()
        };
        let ft = item.file_type().ok();
        if ft.as_ref().is_some_and(|t| t.is_symlink()) {
            symlinks_to_resolve.push(physical_path.clone());
        }
        pending.push((name, logical_path, physical_path, ft));
    }

    let resolved_symlinks = if symlinks_to_resolve.is_empty() {
        std::collections::HashMap::new()
    } else {
        aio_platform::env::resolve_wsl_symlinks_batch_meta(&symlinks_to_resolve)
    };

    // `.git` and Maven/Cargo/Node module markers live at shallow project/submodule levels;
    // skipping those `stat()` probes per folder at deep levels keeps large trees & symlinks fast.
    let probe_project_markers = depth <= 2;

    let mut out = Vec::with_capacity(pending.len());
    for (name, logical_path, physical_path, ft) in pending {
        if !show_hidden && name.ends_with(":Zone.Identifier") {
            continue;
        }
        let is_symlink = ft.as_ref().is_some_and(|t| t.is_symlink());
        let (resolved_path, is_dir) = if is_symlink {
            if let Some((target, kind_opt)) = resolved_symlinks.get(&physical_path) {
                match kind_opt {
                    Some(dir_flag) => (target.as_path(), *dir_flag),
                    None => {
                        if !show_hidden {
                            continue;
                        }
                        (target.as_path(), false)
                    }
                }
            } else {
                match fs::metadata(&physical_path) {
                    Ok(meta) => (physical_path.as_path(), meta.is_dir()),
                    Err(err) if !show_hidden && err.kind() == std::io::ErrorKind::NotFound => {
                        continue;
                    }
                    Err(_) => (physical_path.as_path(), false),
                }
            }
        } else {
            (
                physical_path.as_path(),
                ft.as_ref().is_some_and(|t| t.is_dir()),
            )
        };
        let is_dotfile = name.starts_with('.');

        if is_dir && !show_hidden && ALWAYS_HIDDEN_DIRS.contains(&name.as_str()) {
            continue;
        }
        // Keep common project dotfiles (`.gitignore`, `.env`, `.editorconfig`) visible like IDEA;
        // hide noisy dot-directories unless `show_hidden` is enabled.
        if is_dir && is_dotfile && !show_hidden {
            continue;
        }

        let is_excluded = is_dir && EXCLUDED_DIRS.contains(&name.as_str());
        let is_git_repo =
            is_dir && !is_excluded && probe_project_markers && resolved_path.join(".git").exists();
        let dir_role = if is_dir {
            classify_dir_role(resolved_path, &name, probe_project_markers)
        } else {
            TreeDirRole::Normal
        };

        out.push(RawEntry {
            path: logical_path,
            name,
            is_dir,
            dir_role,
            is_git_repo,
            is_dotfile,
        });
    }
    out
}

fn classify_dir_role(path: &Path, name: &str, probe_module_markers: bool) -> TreeDirRole {
    if EXCLUDED_DIRS.contains(&name) {
        return TreeDirRole::Excluded;
    }
    let norm = path.to_string_lossy().replace('\\', "/");
    if norm.ends_with("/src/main/java") || norm.ends_with("/src/main/kotlin") {
        return TreeDirRole::SourceRoot;
    }
    if norm.ends_with("/src/test/java") || norm.ends_with("/src/test/kotlin") {
        return TreeDirRole::TestSourceRoot;
    }
    if norm.ends_with("/src/main/resources") || norm.ends_with("/src/test/resources") {
        return TreeDirRole::ResourcesRoot;
    }
    if probe_module_markers && MODULE_MARKERS.iter().any(|m| path.join(m).is_file()) {
        return TreeDirRole::Module;
    }
    TreeDirRole::Normal
}

/// IDEA Compact Middle Packages: collapses single-subdirectory package chains beneath
/// JVM source roots (`com` -> `workhub` -> `devops` becomes `com.workhub.devops`),
/// while keeping `src -> main -> java` cleanly separate like IDEA.
fn compact_single_child_package_chain(entry: &mut RawEntry, depth: usize, show_hidden: bool) {
    let mut guard = 0usize;
    while guard < 16 {
        guard += 1;
        let children = read_dir_filtered(&entry.path, depth + guard, show_hidden);
        if children.len() != 1 || !children[0].is_dir || children[0].is_git_repo {
            break;
        }
        let only = &children[0];
        entry.name.push('.');
        entry.name.push_str(&only.name);
        entry.path = only.path.clone();
    }
}

fn is_jvm_package_parent(dir: &Path) -> bool {
    let norm = dir.to_string_lossy().replace('\\', "/");
    let trimmed = norm.trim_end_matches('/');
    trimmed.ends_with("/src/main/java")
        || trimmed.ends_with("/src/test/java")
        || trimmed.ends_with("/src/main/kotlin")
        || trimmed.ends_with("/src/test/kotlin")
        || trimmed.contains("/src/main/java/")
        || trimmed.contains("/src/test/java/")
        || trimmed.contains("/src/main/kotlin/")
        || trimmed.contains("/src/test/kotlin/")
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn classifies_module_source_resources_excluded_and_compacts_java_packages() {
        let ws = tempdir().unwrap();
        let svc = ws.path().join("svc");
        let pkg = svc.join("src/main/java/com/acme/order/service");
        let res = svc.join("src/main/resources");
        let target = svc.join("target");
        fs::create_dir_all(&pkg).unwrap();
        fs::create_dir_all(&res).unwrap();
        fs::create_dir_all(&target).unwrap();
        fs::create_dir_all(svc.join(".git")).unwrap();
        fs::write(svc.join("pom.xml"), "<project/>").unwrap();
        let file = pkg.join("OrderService.java");
        fs::write(&file, "class OrderService {}").unwrap();

        let mut expanded = HashSet::new();
        expand_ancestors_to_file(ws.path(), &file, &mut expanded, false, true);
        let rows = flatten_tree(ws.path(), &expanded, false, true);

        assert_eq!(rows[0].dir_role, TreeDirRole::Module);
        assert!(rows[0].is_git_repo);
        assert!(rows.iter().any(|r| r.display_name == "java" && r.dir_role == TreeDirRole::SourceRoot));
        assert!(rows.iter().any(|r| r.display_name == "resources" && r.dir_role == TreeDirRole::ResourcesRoot));
        assert!(rows.iter().any(|r| r.display_name == "target" && r.dir_role == TreeDirRole::Excluded));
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
    }

    #[test]
    fn hides_broken_symlinks_and_zone_identifier_unless_show_hidden() {
        let ws = tempdir().unwrap();
        let real_file = ws.path().join("README.md");
        fs::write(&real_file, "# ok").unwrap();
        fs::write(ws.path().join("deck.pptx:Zone.Identifier"), "[ZoneTransfer]").unwrap();

        #[cfg(unix)]
        {
            let valid_link = ws.path().join("VALID.md");
            let broken_link = ws.path().join("ROADMAP.md");
            std::os::unix::fs::symlink(&real_file, &valid_link).unwrap();
            std::os::unix::fs::symlink(ws.path().join("deleted-target.md"), &broken_link).unwrap();
        }

        let expanded = HashSet::new();
        let default_rows = flatten_tree(ws.path(), &expanded, false, true);
        assert!(default_rows.iter().any(|r| r.display_name == "README.md"));
        assert!(!default_rows.iter().any(|r| r.display_name.ends_with(":Zone.Identifier")));
        #[cfg(unix)]
        {
            assert!(default_rows.iter().any(|r| r.display_name == "VALID.md"));
            assert!(!default_rows.iter().any(|r| r.display_name == "ROADMAP.md"));
        }

        let hidden_rows = flatten_tree(ws.path(), &expanded, true, true);
        assert!(hidden_rows.iter().any(|r| r.display_name.ends_with(":Zone.Identifier")));
        #[cfg(unix)]
        assert!(hidden_rows.iter().any(|r| r.display_name == "ROADMAP.md"));
    }
}
