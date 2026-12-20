//! Subproject root discovery and display-name disambiguation inside a polyglot workspace.
//!
//! A single workspace directory (e.g. `~/project/erp`) commonly holds multiple independent
//! repositories across Java (Maven/Gradle), Go, Python, Rust, and TypeScript. Starting an LSP
//! at the workspace root would either fail (missing root `go.mod` / `Cargo.toml`) or import
//! every sibling repository at once. We therefore resolve each opened file to its owning
//! subproject root, strictly bounded within the workspace root.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use ide_core::LanguageId;
use serde::{Deserialize, Serialize};

/// Primary language families with dedicated subproject-root and LSP rules.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CodeLanguage {
    Java,
    Go,
    Python,
    Rust,
    TypeScript,
    Other,
}

impl CodeLanguage {
    pub fn from_language_id(id: &LanguageId) -> Self {
        match id.as_str() {
            "java" | "kotlin" => Self::Java,
            "go" => Self::Go,
            "python" => Self::Python,
            "rust" => Self::Rust,
            "typescript" | "tsx" | "javascript" | "jsx" | "vue" | "svelte" => Self::TypeScript,
            _ => Self::Other,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Java => "Java",
            Self::Go => "Go",
            Self::Python => "Python",
            Self::Rust => "Rust",
            Self::TypeScript => "TypeScript",
            Self::Other => "Other",
        }
    }
}

/// Unique key for a lazily spawned LSP manager instance.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SubprojectKey {
    pub root: PathBuf,
    pub language: CodeLanguage,
}

/// Discovered subproject inside a workspace root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubprojectInfo {
    pub root: PathBuf,
    pub rel_path: String,
    pub display_name: String,
    pub language: CodeLanguage,
    pub marker: &'static str,
}

const JAVA_MARKERS: &[&str] = &[
    "pom.xml",
    "settings.gradle.kts",
    "settings.gradle",
    "build.gradle.kts",
    "build.gradle",
];
const TS_MARKERS: &[&str] = &["tsconfig.json", "jsconfig.json", "package.json"];
const PYTHON_MARKERS: &[&str] = &[
    "pyproject.toml",
    "pyrightconfig.json",
    "setup.py",
    "requirements.txt",
];

/// Resolves the LSP project root for `file_path`, strictly bounded inside `workspace_root`.
///
/// - **Java**: outermost Maven/Gradle build root within `workspace_root` so multi-module builds
///   resolve cross-module symbols without bleeding into sibling repositories.
/// - **Go**: outermost `go.work` within `workspace_root`, otherwise nearest `go.mod`.
/// - **Rust**: outermost `Cargo.toml` declaring `[workspace]` within `workspace_root`,
///   otherwise nearest `Cargo.toml`.
/// - **TypeScript/JS**: nearest `tsconfig.json` / `jsconfig.json` / `package.json`.
/// - **Python**: nearest `pyproject.toml` / `pyrightconfig.json` / `setup.py` /
///   `requirements.txt`, falling back to nearest `.git` directory inside `workspace_root`.
pub fn detect_subproject_root(
    workspace_root: &Path,
    file_path: &Path,
    language: CodeLanguage,
) -> PathBuf {
    let ws = canonical_or_owned(workspace_root);
    let target = canonical_or_owned(file_path);
    let start_dir = if target.is_dir() {
        target
    } else {
        target.parent().unwrap_or(&ws).to_path_buf()
    };

    if !start_dir.starts_with(&ws) {
        return start_dir;
    }

    let ancestors = bounded_ancestors(&start_dir, &ws);
    match language {
        CodeLanguage::Java => outermost_with_any(&ancestors, JAVA_MARKERS)
            .or_else(|| nearest_with_any(&ancestors, &[".git"]))
            .unwrap_or(ws),
        CodeLanguage::Go => outermost_with_any(&ancestors, &["go.work"])
            .or_else(|| nearest_with_any(&ancestors, &["go.mod"]))
            .or_else(|| nearest_with_any(&ancestors, &[".git"]))
            .unwrap_or(ws),
        CodeLanguage::Rust => outermost_cargo_workspace(&ancestors)
            .or_else(|| nearest_with_any(&ancestors, &["Cargo.toml"]))
            .or_else(|| nearest_with_any(&ancestors, &[".git"]))
            .unwrap_or(ws),
        CodeLanguage::TypeScript => nearest_with_any(&ancestors, TS_MARKERS)
            .or_else(|| nearest_with_any(&ancestors, &[".git"]))
            .unwrap_or(ws),
        CodeLanguage::Python => nearest_with_any(&ancestors, PYTHON_MARKERS)
            .or_else(|| nearest_with_any(&ancestors, &[".git"]))
            .unwrap_or(ws),
        CodeLanguage::Other => nearest_with_any(&ancestors, &[".git"]).unwrap_or(ws),
    }
}

/// Scans `workspace_root` (top level + direct children) to list subprojects across languages.
pub fn discover_subprojects(workspace_root: &Path) -> Vec<SubprojectInfo> {
    let ws = canonical_or_owned(workspace_root);
    let mut candidates = vec![ws.clone()];
    if let Ok(entries) = fs::read_dir(&ws) {
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name();
            let name_str = name.to_string_lossy();
            if name_str.starts_with('.') || matches!(name_str.as_ref(), "target" | "node_modules") {
                continue;
            }
            if path.is_dir() {
                candidates.push(canonical_or_owned(&path));
            }
        }
    }
    candidates.sort();
    candidates.dedup();

    let mut found = Vec::new();
    for dir in candidates {
        let Some((language, marker)) = primary_marker(&dir) else {
            continue;
        };
        let rel_path = dir
            .strip_prefix(&ws)
            .ok()
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .unwrap_or_default();
        let display_name = dir
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| dir.to_string_lossy().into_owned());
        found.push(SubprojectInfo {
            root: dir,
            rel_path,
            display_name,
            language,
            marker,
        });
    }

    disambiguate_display_names(&mut found);
    found
}

/// Disambiguates duplicate directory basenames by appending parent segment(s),
/// e.g. `backend (company-a)` / `backend (company-b)`.
pub fn disambiguate_display_names(items: &mut [SubprojectInfo]) {
    let mut counts: HashMap<String, usize> = HashMap::new();
    for item in items.iter() {
        *counts.entry(item.display_name.clone()).or_default() += 1;
    }
    for item in items.iter_mut() {
        if counts.get(&item.display_name).copied().unwrap_or(0) > 1
            && let Some(parent) = item
                .root
                .parent()
                .and_then(|p| p.file_name())
                .map(|n| n.to_string_lossy())
        {
            item.display_name = format!("{} ({parent})", item.display_name);
        }
    }
}

fn bounded_ancestors(start: &Path, root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut cur = Some(start);
    while let Some(dir) = cur {
        out.push(dir.to_path_buf());
        if dir == root {
            break;
        }
        cur = dir.parent();
    }
    out
}

fn nearest_with_any(ancestors: &[PathBuf], markers: &[&str]) -> Option<PathBuf> {
    ancestors
        .iter()
        .find(|dir| markers.iter().any(|m| dir.join(m).exists()))
        .cloned()
}

fn outermost_with_any(ancestors: &[PathBuf], markers: &[&str]) -> Option<PathBuf> {
    ancestors
        .iter()
        .rev()
        .find(|dir| markers.iter().any(|m| dir.join(m).exists()))
        .cloned()
}

fn outermost_cargo_workspace(ancestors: &[PathBuf]) -> Option<PathBuf> {
    ancestors
        .iter()
        .rev()
        .find(|dir| {
            let cargo = dir.join("Cargo.toml");
            cargo.is_file()
                && fs::read_to_string(&cargo)
                    .map(|s| s.lines().any(|l| l.trim() == "[workspace]"))
                    .unwrap_or(false)
        })
        .cloned()
}

fn primary_marker(dir: &Path) -> Option<(CodeLanguage, &'static str)> {
    for &m in JAVA_MARKERS {
        if dir.join(m).is_file() {
            return Some((CodeLanguage::Java, m));
        }
    }
    if dir.join("go.work").is_file() {
        return Some((CodeLanguage::Go, "go.work"));
    }
    if dir.join("go.mod").is_file() {
        return Some((CodeLanguage::Go, "go.mod"));
    }
    if dir.join("Cargo.toml").is_file() {
        return Some((CodeLanguage::Rust, "Cargo.toml"));
    }
    for &m in TS_MARKERS {
        if dir.join(m).is_file() {
            return Some((CodeLanguage::TypeScript, m));
        }
    }
    for &m in PYTHON_MARKERS {
        if dir.join(m).is_file() {
            return Some((CodeLanguage::Python, m));
        }
    }
    None
}

fn canonical_or_owned(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn java_multi_module_resolves_to_outermost_pom_within_workspace() {
        let ws = tempdir().unwrap();
        let backend = ws.path().join("workhub-backend");
        let order_mod = backend.join("order-service");
        let java_dir = order_mod.join("src/main/java/com/demo");
        fs::create_dir_all(&java_dir).unwrap();
        fs::write(backend.join("pom.xml"), "<project/>").unwrap();
        fs::write(order_mod.join("pom.xml"), "<project/>").unwrap();
        let java_file = java_dir.join("OrderService.java");
        fs::write(&java_file, "class OrderService {}").unwrap();

        let root = detect_subproject_root(ws.path(), &java_file, CodeLanguage::Java);
        assert_eq!(root, fs::canonicalize(&backend).unwrap());
    }

    #[test]
    fn rust_workspace_member_resolves_to_workspace_root() {
        let ws = tempdir().unwrap();
        let repo = ws.path().join("all-in-one");
        let member = repo.join("crates/code/src");
        fs::create_dir_all(&member).unwrap();
        fs::write(repo.join("Cargo.toml"), "[workspace]\nmembers = [\"crates/code\"]\n").unwrap();
        fs::write(repo.join("crates/code/Cargo.toml"), "[package]\nname = \"aio-code\"\n").unwrap();
        let rs_file = member.join("lib.rs");
        fs::write(&rs_file, "pub fn hi() {}").unwrap();

        let root = detect_subproject_root(ws.path(), &rs_file, CodeLanguage::Rust);
        assert_eq!(root, fs::canonicalize(&repo).unwrap());
    }

    #[test]
    fn polyglot_workspace_isolates_sibling_repos_and_disambiguates_names() {
        let ws = tempdir().unwrap();
        let a = ws.path().join("company-a/backend");
        let b = ws.path().join("company-b/backend");
        fs::create_dir_all(&a).unwrap();
        fs::create_dir_all(&b).unwrap();

        let mut items = vec![
            SubprojectInfo {
                root: a,
                rel_path: "company-a/backend".into(),
                display_name: "backend".into(),
                language: CodeLanguage::Java,
                marker: "pom.xml",
            },
            SubprojectInfo {
                root: b,
                rel_path: "company-b/backend".into(),
                display_name: "backend".into(),
                language: CodeLanguage::Go,
                marker: "go.mod",
            },
        ];
        disambiguate_display_names(&mut items);
        assert_eq!(items[0].display_name, "backend (company-a)");
        assert_eq!(items[1].display_name, "backend (company-b)");
    }
}
