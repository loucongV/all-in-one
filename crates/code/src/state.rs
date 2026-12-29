//! Persistent state and safe file I/O for the independent Code Workbench.
//!
//! All workspace metadata, open tabs, split panes, expanded tree nodes, recent files,
//! and cursor/scroll positions are stored in AIO's SQLite `app_kv` table under
//! `code.workbench.v1` — zero files are ever written into target project repositories.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use aio_platform::Database;
use aio_platform::env::resolve_wsl_symlink_host_path;
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

const CODE_WORKBENCH_KV_KEY: &str = "code.workbench.v1";
const MAX_OPEN_FILE_BYTES: u64 = 8 * 1024 * 1024;
const MAX_RECENT_FILES: usize = 50;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SavedCursor {
    pub line: u32,
    pub col: u32,
    pub scroll_y: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CodeWorkspaceState {
    pub id: String,
    pub name: String,
    pub root_path: String,
    #[serde(default)]
    pub expanded_dirs: Vec<String>,
    #[serde(default)]
    pub open_files: Vec<String>,
    #[serde(default)]
    pub active_file: Option<String>,
    #[serde(default)]
    pub split_files: Vec<String>,
    #[serde(default)]
    pub active_split_file: Option<String>,
    #[serde(default)]
    pub recent_files: Vec<String>,
    #[serde(default)]
    pub cursors: HashMap<String, SavedCursor>,
    #[serde(default = "default_true")]
    pub compact_packages: bool,
    #[serde(default)]
    pub show_hidden: bool,
}

fn default_true() -> bool {
    true
}

impl CodeWorkspaceState {
    pub fn new(root_path: &Path) -> Result<Self> {
        let canonical = fs::canonicalize(root_path)
            .with_context(|| format!("目录不存在: {}", root_path.display()))?;
        if !canonical.is_dir() {
            bail!("路径不是目录: {}", canonical.display());
        }
        let name = canonical
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| canonical.to_string_lossy().into_owned());
        Ok(Self {
            id: Uuid::new_v4().to_string(),
            name,
            root_path: canonical.to_string_lossy().into_owned(),
            expanded_dirs: Vec::new(),
            open_files: Vec::new(),
            active_file: None,
            split_files: Vec::new(),
            active_split_file: None,
            recent_files: Vec::new(),
            cursors: HashMap::new(),
            compact_packages: true,
            show_hidden: false,
        })
    }

    pub fn root(&self) -> PathBuf {
        PathBuf::from(&self.root_path)
    }

    pub fn record_recent(&mut self, path: &str) {
        self.recent_files.retain(|p| p != path);
        self.recent_files.insert(0, path.to_owned());
        self.recent_files.truncate(MAX_RECENT_FILES);
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CodeWorkbenchStoreState {
    #[serde(default)]
    pub workspaces: Vec<CodeWorkspaceState>,
    #[serde(default)]
    pub active_workspace_id: Option<String>,
}

impl CodeWorkbenchStoreState {
    pub fn load(db: &Database) -> Self {
        db.get_kv(CODE_WORKBENCH_KV_KEY)
            .ok()
            .flatten()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, db: &Database) -> Result<()> {
        let json = serde_json::to_string(self)?;
        db.set_kv(CODE_WORKBENCH_KV_KEY, &json)
    }

    pub fn disambiguated_workspace_labels(&self) -> HashMap<String, String> {
        let mut counts: HashMap<&str, usize> = HashMap::new();
        for ws in &self.workspaces {
            *counts.entry(ws.name.as_str()).or_default() += 1;
        }
        let mut labels = HashMap::with_capacity(self.workspaces.len());
        for ws in &self.workspaces {
            let label = if counts.get(ws.name.as_str()).copied().unwrap_or(0) > 1 {
                Path::new(&ws.root_path)
                    .parent()
                    .and_then(|p| p.file_name())
                    .map(|p| format!("{} ({})", ws.name, p.to_string_lossy()))
                    .unwrap_or_else(|| ws.name.clone())
            } else {
                ws.name.clone()
            };
            labels.insert(ws.id.clone(), label);
        }
        labels
    }
}

use crate::paths::{format_clean_host_path, normalize_comparable_path, strip_workspace_prefix};

fn format_file_display_label(workspace_root: &Path, path: &Path) -> String {
    strip_workspace_prefix(path, workspace_root).unwrap_or_else(|| format_clean_host_path(path))
}

/// Returns `true` for external library/dependency sources that should automatically open read-only.
///
/// Symlinks that live logically inside `workspace_root` (e.g. shared docs/configs in multi-repo
/// worktrees) remain editable as long as neither the logical path nor target lies inside a
/// dependency cache (`node_modules`, `.m2`, `.cargo/registry`, `.venv`, `site-packages`).
pub fn is_external_readonly(workspace_root: &Path, file_path: &Path) -> bool {
    let is_dep_cache = |norm: &str| {
        norm.contains("/node_modules/")
            || norm.contains("/.m2/")
            || norm.contains("/.cargo/registry/")
            || norm.contains("/.venv/")
            || norm.contains("/site-packages/")
    };

    let logical_ws = normalize_comparable_path(workspace_root);
    let logical_file = normalize_comparable_path(file_path);
    if is_dep_cache(&logical_file) {
        return true;
    }

    // Always inspect the resolved symlink target for dependency-cache membership so a symlink
    // inside the workspace pointing into `node_modules` / `.cargo/registry` stays read-only.
    let resolved_file = resolve_wsl_symlink_host_path(file_path);
    let file_canon = fs::canonicalize(&resolved_file)
        .map(|p| normalize_comparable_path(&p))
        .unwrap_or_else(|_| normalize_comparable_path(&resolved_file));
    if is_dep_cache(&file_canon) {
        return true;
    }

    let inside_logical = logical_file == logical_ws
        || logical_file
            .strip_prefix(&logical_ws)
            .is_some_and(|rest| rest.starts_with('/'));
    if inside_logical {
        return false;
    }

    let ws_canon = fs::canonicalize(workspace_root)
        .map(|p| normalize_comparable_path(&p))
        .unwrap_or_else(|_| logical_ws);

    let inside_canon = file_canon == ws_canon
        || file_canon
            .strip_prefix(&ws_canon)
            .is_some_and(|rest| rest.starts_with('/'));

    !inside_canon
}

#[derive(Debug, Clone)]
pub struct LoadedFile {
    pub text: String,
    pub mtime_ms: f64,
    pub disk_len: u64,
    pub readonly: bool,
}

fn load_file_text_resolved(
    workspace_root: &Path,
    logical_path: &Path,
    effective: &Path,
    meta: &fs::Metadata,
) -> Result<LoadedFile> {
    let display = format_file_display_label(workspace_root, logical_path);
    if !meta.is_file() {
        bail!("不是普通文件: {display}");
    }
    if meta.len() > MAX_OPEN_FILE_BYTES {
        bail!(
            "文件过大 ({:.1} MiB)，超过编辑器 8 MiB 限制",
            meta.len() as f64 / (1024.0 * 1024.0)
        );
    }
    let bytes =
        fs::read(effective).with_context(|| format!("读取文件失败: {display}"))?;
    let sample_len = bytes.len().min(8192);
    if bytes[..sample_len].contains(&0) {
        bail!("二进制文件不支持文本编辑: {display}");
    }
    let raw = String::from_utf8_lossy(&bytes);
    let text = if raw.contains("\r\n") {
        raw.replace("\r\n", "\n")
    } else {
        raw.into_owned()
    };
    let readonly = meta.permissions().readonly() || is_external_readonly(workspace_root, logical_path);
    Ok(LoadedFile {
        text,
        mtime_ms: ide_vfs::mtime_ms(meta),
        disk_len: meta.len(),
        readonly,
    })
}

/// Loads a text file safely (bounded size, rejects obvious binary files, normalizes `\r\n` to `\n`).
pub fn load_file_text(workspace_root: &Path, path: &Path) -> Result<LoadedFile> {
    let effective = resolve_wsl_symlink_host_path(path);
    let display = format_file_display_label(workspace_root, path);
    let meta = match fs::metadata(&effective) {
        Ok(meta) => meta,
        Err(err) => {
            if err.kind() == std::io::ErrorKind::NotFound {
                let target_display = if effective != path {
                    Some(format_clean_host_path(&effective))
                } else {
                    fs::read_link(path)
                        .ok()
                        .map(|t| format_clean_host_path(&t))
                };
                if let Some(target) = target_display {
                    bail!("软链接目标不存在: {display} → {target}");
                }
                if fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) {
                    bail!("软链接目标不存在: {display}");
                }
                bail!("文件不存在: {display}");
            }
            return Err(err).with_context(|| format!("无法访问文件: {display}"));
        }
    };
    load_file_text_resolved(workspace_root, path, &effective, &meta)
}

/// Checks whether `path` has been modified on disk since `(prev_mtime_ms, prev_disk_len)` and
/// reloads its normalized text only when metadata actually changed.
pub fn reload_file_if_changed(
    workspace_root: &Path,
    path: &Path,
    prev_mtime_ms: f64,
    prev_disk_len: u64,
) -> Option<LoadedFile> {
    let effective = resolve_wsl_symlink_host_path(path);
    let meta = fs::metadata(&effective).ok()?;
    if !meta.is_file() {
        return None;
    }
    let mtime_ms = ide_vfs::mtime_ms(&meta);
    let disk_len = meta.len();
    if (mtime_ms - prev_mtime_ms).abs() < 0.5 && disk_len == prev_disk_len {
        return None;
    }
    load_file_text_resolved(workspace_root, path, &effective, &meta).ok()
}

/// Checks if the file on disk changed since `loaded_mtime_ms` and saves atomically when safe.
pub fn save_file_text(path: &Path, text: &str, loaded_mtime_ms: Option<f64>, force: bool) -> Result<f64> {
    let effective = resolve_wsl_symlink_host_path(path);
    if !force
        && let Some(expected) = loaded_mtime_ms
        && let Ok(meta) = fs::metadata(&effective)
    {
        let current = ide_vfs::mtime_ms(&meta);
        if (current - expected).abs() > 1.0 {
            bail!("文件已在外部被修改，请先刷新或确认覆盖");
        }
    }
    ide_vfs::write_atomic(&effective, text.as_bytes())
        .map_err(|e| anyhow::anyhow!("保存文件失败: {e}"))?;
    let clean_display = format_clean_host_path(path);
    let meta = fs::metadata(&effective)
        .with_context(|| format!("保存后读取元信息失败: {clean_display}"))?;
    Ok(ide_vfs::mtime_ms(&meta))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn store_roundtrips_independent_workspaces_in_sqlite() {
        let db = Database::open_in_memory().unwrap();
        let dir = tempdir().unwrap();
        let mut ws = CodeWorkspaceState::new(dir.path()).unwrap();
        ws.record_recent("/tmp/a.java");
        ws.record_recent("/tmp/b.go");
        ws.record_recent("/tmp/a.java");
        assert_eq!(ws.recent_files, vec!["/tmp/a.java", "/tmp/b.go"]);

        let store = CodeWorkbenchStoreState {
            active_workspace_id: Some(ws.id.clone()),
            workspaces: vec![ws.clone()],
        };
        store.save(&db).unwrap();

        let loaded = CodeWorkbenchStoreState::load(&db);
        assert_eq!(loaded.workspaces.len(), 1);
        assert_eq!(loaded.workspaces[0].root_path, ws.root_path);
        assert_eq!(loaded.active_workspace_id, Some(ws.id));
    }

    #[test]
    fn external_files_and_node_modules_are_marked_readonly() {
        let ws = tempdir().unwrap();
        let ext = tempdir().unwrap();
        let inside = ws.path().join("src/App.tsx");
        let dep = ws.path().join("node_modules/pkg/index.d.ts");
        let outside = ext.path().join("String.java");
        fs::create_dir_all(inside.parent().unwrap()).unwrap();
        fs::create_dir_all(dep.parent().unwrap()).unwrap();
        fs::write(&inside, "export {}").unwrap();
        fs::write(&dep, "export {}").unwrap();
        fs::write(&outside, "class String {}").unwrap();

        assert!(!is_external_readonly(ws.path(), &inside));
        assert!(is_external_readonly(ws.path(), &dep));
        assert!(is_external_readonly(ws.path(), &outside));

        #[cfg(unix)]
        {
            let linked = ws.path().join("ROADMAP.md");
            std::os::unix::fs::symlink(&outside, &linked).unwrap();
            assert!(!is_external_readonly(ws.path(), &linked));

            // A symlink inside the workspace pointing into a dependency cache must stay read-only.
            let dep_dir = ext.path().join("node_modules/pkg");
            fs::create_dir_all(&dep_dir).unwrap();
            let dep_file = dep_dir.join("index.d.ts");
            fs::write(&dep_file, "export const x: number;").unwrap();
            let dep_link = ws.path().join("linked-dep.d.ts");
            std::os::unix::fs::symlink(&dep_file, &dep_link).unwrap();
            assert!(is_external_readonly(ws.path(), &dep_link));
        }
    }

    #[test]
    fn reloads_file_only_when_modified_externally() {
        let dir = tempdir().unwrap();
        let ws = dir.path();
        let file = ws.join("Service.java");
        fs::write(&file, "class Service { int v = 1; }\n").unwrap();

        let initial = load_file_text(ws, &file).unwrap();
        assert!(
            reload_file_if_changed(ws, &file, initial.mtime_ms, initial.disk_len).is_none(),
            "unchanged file should not trigger reload"
        );

        fs::write(&file, "class Service { int v = 2; /* updated by agent */ }\n").unwrap();
        let updated = reload_file_if_changed(ws, &file, initial.mtime_ms, initial.disk_len)
            .expect("externally modified file must reload");
        assert!(updated.text.contains("updated by agent"));
        assert_ne!(updated.disk_len, initial.disk_len);
    }

    #[test]
    fn load_file_text_reports_broken_symlink_and_missing_file_cleanly() {
        let dir = tempdir().unwrap();
        let ws = dir.path();
        let missing = ws.join("missing.md");
        let err = load_file_text(ws, &missing).unwrap_err().to_string();
        assert!(err.contains("文件不存在"), "unexpected error: {err}");
        assert!(err.contains("missing.md"), "unexpected error: {err}");

        #[cfg(unix)]
        {
            let target = ws.join("deleted_upstream.md");
            let broken = ws.join("ROADMAP.md");
            std::os::unix::fs::symlink(&target, &broken).unwrap();
            let sym_err = load_file_text(ws, &broken).unwrap_err().to_string();
            assert!(
                sym_err.contains("软链接目标不存在"),
                "expected broken symlink message, got: {sym_err}"
            );
            assert!(
                sym_err.contains("ROADMAP.md") && sym_err.contains("deleted_upstream.md"),
                "expected link + target in error, got: {sym_err}"
            );
        }
    }
}
