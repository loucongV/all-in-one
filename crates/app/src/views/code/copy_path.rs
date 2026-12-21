//! JetBrains IDEA-style `Copy Path / Reference` formatting and resolution for project tree
//! rows (files & directories), open tabs, source editors, and Markdown previews.

use std::path::{Path, PathBuf};

use aio_code::{CodeWorkspaceState, format_clean_host_path, strip_workspace_prefix};
use gpui::{App, ClipboardItem, Context};

use super::CodeWorkbenchView;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CopyPathKind {
    Absolute,
    FileName,
    ContentRoot,
    RepositoryRoot,
    SourceRoot,
    PathWithLine,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct CopyPathOption {
    pub kind: CopyPathKind,
    pub label: &'static str,
    pub toast: &'static str,
    pub value: String,
}

impl CodeWorkbenchView {
    pub(super) fn build_copy_path_options(
        &self,
        path: &Path,
        is_dir: bool,
        cx: &App,
    ) -> Vec<CopyPathOption> {
        let ws_root = self.active_workspace().map(CodeWorkspaceState::root);
        let repo_root = self.find_containing_git_repo_root(path);
        let line_1 = (!is_dir)
            .then(|| {
                self.buffers
                    .get(path)
                    .map(|buf| buf.editor.read(cx).cursor_position().line + 1)
            })
            .flatten();
        build_copy_path_options_from_roots(
            path,
            is_dir,
            ws_root.as_deref(),
            repo_root.as_deref(),
            line_1,
        )
    }

    /// Finds the deepest in-memory Git repository root containing `path` (0 disk I/O).
    fn find_containing_git_repo_root(&self, path: &Path) -> Option<PathBuf> {
        self.git
            .repos
            .iter()
            .filter(|repo| strip_workspace_prefix(path, &repo.host_root).is_some())
            .max_by_key(|repo| repo.host_root.as_os_str().len())
            .map(|repo| repo.host_root.clone())
    }

    pub(super) fn copy_path_value(
        &mut self,
        value: String,
        toast_label: &'static str,
        cx: &mut Context<Self>,
    ) {
        cx.write_to_clipboard(ClipboardItem::new_string(value));
        self.set_transient_notice(toast_label, 2, cx);
        cx.notify();
    }
}

fn build_copy_path_options_from_roots(
    path: &Path,
    is_dir: bool,
    ws_root: Option<&Path>,
    repo_root: Option<&Path>,
    line_1: Option<u32>,
) -> Vec<CopyPathOption> {
    let absolute = format_clean_host_path(path);
    let content_rel = ws_root.and_then(|root| strip_workspace_prefix(path, root));
    let repo_rel = repo_root.and_then(|root| strip_workspace_prefix(path, root));
    let base_name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .filter(|name| !name.is_empty());

    let mut options = Vec::with_capacity(6);
    options.push(CopyPathOption {
        kind: CopyPathKind::Absolute,
        label: "绝对路径",
        toast: "已复制绝对路径",
        value: absolute.clone(),
    });

    if let Some(name) = base_name {
        options.push(CopyPathOption {
            kind: CopyPathKind::FileName,
            label: if is_dir { "目录名" } else { "文件名" },
            toast: if is_dir { "已复制目录名" } else { "已复制文件名" },
            value: name,
        });
    }

    if let Some(ref rel) = content_rel
        && !rel.is_empty()
        && *rel != absolute
    {
        options.push(CopyPathOption {
            kind: CopyPathKind::ContentRoot,
            label: "相对项目根路径",
            toast: "已复制相对项目根路径",
            value: rel.clone(),
        });
    }

    if let Some(ref repo_relative) = repo_rel
        && !repo_relative.is_empty()
        && Some(repo_relative.as_str()) != content_rel.as_deref()
        && *repo_relative != absolute
    {
        options.push(CopyPathOption {
            kind: CopyPathKind::RepositoryRoot,
            label: "相对仓库根路径",
            toast: "已复制相对仓库根路径",
            value: repo_relative.clone(),
        });
    }

    let source_basis = repo_rel.as_deref().or(content_rel.as_deref());
    if let Some(src_rel) = source_basis.and_then(strip_source_root_prefix)
        && Some(src_rel.as_str()) != content_rel.as_deref()
        && Some(src_rel.as_str()) != repo_rel.as_deref()
    {
        options.push(CopyPathOption {
            kind: CopyPathKind::SourceRoot,
            label: "相对源码根路径",
            toast: "已复制相对源码根路径",
            value: src_rel,
        });
    }

    if !is_dir
        && let Some(line_num) = line_1
    {
        let display_rel = content_rel
            .as_deref()
            .or(repo_rel.as_deref())
            .unwrap_or(&absolute);
        options.push(CopyPathOption {
            kind: CopyPathKind::PathWithLine,
            label: "路径与行号",
            toast: "已复制路径与行号",
            value: format!("{display_rel}:{line_num}"),
        });
    }

    options
}

/// Extracts the path relative to a conventional language source root (e.g. `src/main/java/`,
/// `src/test/java/`, `src/main/resources/`, `src/`) matching JetBrains IDEA's
/// `Path From Source Root`.
fn strip_source_root_prefix(relative_posix: &str) -> Option<String> {
    const MARKERS: &[&str] = &[
        "src/main/java/",
        "src/test/java/",
        "src/main/kotlin/",
        "src/test/kotlin/",
        "src/main/scala/",
        "src/test/scala/",
        "src/main/resources/",
        "src/test/resources/",
        "src/",
    ];
    for marker in MARKERS {
        if let Some(rest) = relative_posix.strip_prefix(marker)
            && !rest.is_empty()
        {
            return Some(rest.to_owned());
        }
        let nested = format!("/{marker}");
        if let Some(idx) = relative_posix.find(&nested) {
            let rest = &relative_posix[idx + nested.len()..];
            if !rest.is_empty() {
                return Some(rest.to_owned());
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_all_copy_path_reference_variants_for_files_and_dirs() {
        let ws_root = Path::new("/home/dev/erp");
        let repo_root = Path::new("/home/dev/erp/workhub-admin");
        let file = Path::new("/home/dev/erp/workhub-admin/src/main/java/com/demo/App.java");

        let file_opts =
            build_copy_path_options_from_roots(file, false, Some(ws_root), Some(repo_root), Some(42));
        fn find_val(opts: &[CopyPathOption], kind: CopyPathKind) -> Option<(&'static str, &str)> {
            opts.iter()
                .find(|o| o.kind == kind)
                .map(|o| (o.label, o.value.as_str()))
        }
        assert_eq!(
            find_val(&file_opts, CopyPathKind::Absolute),
            Some((
                "绝对路径",
                "/home/dev/erp/workhub-admin/src/main/java/com/demo/App.java"
            ))
        );
        assert_eq!(
            find_val(&file_opts, CopyPathKind::FileName),
            Some(("文件名", "App.java"))
        );
        assert_eq!(
            find_val(&file_opts, CopyPathKind::ContentRoot),
            Some(("相对项目根路径", "workhub-admin/src/main/java/com/demo/App.java"))
        );
        assert_eq!(
            find_val(&file_opts, CopyPathKind::RepositoryRoot),
            Some(("相对仓库根路径", "src/main/java/com/demo/App.java"))
        );
        assert_eq!(
            find_val(&file_opts, CopyPathKind::SourceRoot),
            Some(("相对源码根路径", "com/demo/App.java"))
        );
        assert_eq!(
            find_val(&file_opts, CopyPathKind::PathWithLine),
            Some(("路径与行号", "workhub-admin/src/main/java/com/demo/App.java:42"))
        );

        let dir = Path::new("/home/dev/erp/workhub-admin/src/main/java/com/demo");
        let dir_opts =
            build_copy_path_options_from_roots(dir, true, Some(ws_root), Some(repo_root), None);
        assert_eq!(
            find_val(&dir_opts, CopyPathKind::FileName),
            Some(("目录名", "demo"))
        );
        assert_eq!(
            find_val(&dir_opts, CopyPathKind::RepositoryRoot),
            Some(("相对仓库根路径", "src/main/java/com/demo"))
        );
        assert_eq!(
            find_val(&dir_opts, CopyPathKind::SourceRoot),
            Some(("相对源码根路径", "com/demo"))
        );
        assert_eq!(find_val(&dir_opts, CopyPathKind::PathWithLine), None);

        // Single-repo workspace: repo root equals workspace root -> omit duplicate RepositoryRoot.
        let single_opts =
            build_copy_path_options_from_roots(file, false, Some(repo_root), Some(repo_root), None);
        assert_eq!(find_val(&single_opts, CopyPathKind::RepositoryRoot), None);
        assert_eq!(
            find_val(&single_opts, CopyPathKind::ContentRoot),
            Some(("相对项目根路径", "src/main/java/com/demo/App.java"))
        );
    }
}
