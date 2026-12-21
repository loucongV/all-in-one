//! IDEA-style Maven & polyglot build system engine (zero GPUI dependency).
//!
//! - Parses single- and multi-module Maven `pom.xml` (modules, profiles, lifecycles),
//!   plus `package.json` scripts, `go.mod`, `Cargo.toml`, and Python project tasks.
//! - Stores per-workspace build tool settings (`settings.xml`, `.m2/repository`, `JAVA_HOME`,
//!   `-DskipTests`, `-o`, active profiles, extra args, Node/Go/Python/Cargo overrides) in SQLite.
//! - Builds cross-environment command specs (`Local` or `Wsl { distro }`) so Windows users
//!   opening WSL repositories execute `mvn` / `pnpm` / `go` / `cargo` natively inside WSL.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use aio_platform::Database;
use aio_platform::env::{
    ExecutionEnv, detect_wsl_env_from_host_path, map_host_to_wsl_path, map_wsl_to_host_path,
};
use anyhow::Result;
use serde::{Deserialize, Serialize};

const BUILD_CONFIG_KV_KEY: &str = "code.build_config.v1";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NodePackageManager {
    #[default]
    Auto,
    Pnpm,
    Npm,
    Yarn,
    Bun,
}

impl NodePackageManager {
    pub const ALL: [Self; 5] = [Self::Auto, Self::Pnpm, Self::Npm, Self::Yarn, Self::Bun];

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "自动",
            Self::Pnpm => "pnpm",
            Self::Npm => "npm",
            Self::Yarn => "yarn",
            Self::Bun => "bun",
        }
    }

    pub fn command_name(self, project_root: &Path) -> &'static str {
        match self {
            Self::Pnpm => "pnpm",
            Self::Npm => "npm",
            Self::Yarn => "yarn",
            Self::Bun => "bun",
            Self::Auto => {
                if project_root.join("pnpm-lock.yaml").exists() {
                    "pnpm"
                } else if project_root.join("yarn.lock").exists() {
                    "yarn"
                } else if project_root.join("bun.lock").exists()
                    || project_root.join("bun.lockb").exists()
                {
                    "bun"
                } else {
                    "npm"
                }
            }
        }
    }
}

/// Per-workspace Maven & polyglot build tool configuration (IDEA Build Tools equivalent).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceBuildConfig {
    /// Custom `mvn` executable path (empty = auto-detect `./mvnw` or `mvn`).
    #[serde(default)]
    pub maven_executable: String,
    /// Custom Maven `settings.xml` path (`-s <path>`).
    #[serde(default)]
    pub maven_settings_xml: String,
    /// Custom Maven local repository path (`-Dmaven.repo.local=<path>`).
    #[serde(default)]
    pub maven_local_repo: String,
    /// Custom `JAVA_HOME` directory passed to Maven/Java builds.
    #[serde(default)]
    pub java_home: String,
    /// Extra Maven CLI arguments (e.g. `-T 1C -Denv=dev`).
    #[serde(default)]
    pub maven_extra_args: String,
    /// Pass `-DskipTests` to Maven commands.
    #[serde(default)]
    pub maven_skip_tests: bool,
    /// Pass `-o` (offline) to Maven commands.
    #[serde(default)]
    pub maven_offline: bool,
    /// Active Maven profile IDs (`-Pprof1,prof2`).
    #[serde(default)]
    pub maven_active_profiles: Vec<String>,
    /// Preferred Node package manager for `package.json` scripts.
    #[serde(default)]
    pub node_package_manager: NodePackageManager,
    /// Custom `go` binary path (empty = `go`).
    #[serde(default)]
    pub go_executable: String,
    /// Custom `python` binary path (empty = auto-detect `.venv` or `python3`).
    #[serde(default)]
    pub python_executable: String,
    /// Custom `cargo` binary path (empty = `cargo`).
    #[serde(default)]
    pub cargo_executable: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct BuildConfigStore {
    #[serde(default)]
    pub workspaces: HashMap<String, WorkspaceBuildConfig>,
}

impl BuildConfigStore {
    pub fn load(db: &Database) -> Self {
        db.get_kv(BUILD_CONFIG_KV_KEY)
            .ok()
            .flatten()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, db: &Database) -> Result<()> {
        let json = serde_json::to_string(self)?;
        db.set_kv(BUILD_CONFIG_KV_KEY, &json)
    }

    pub fn get(&self, workspace_id: &str) -> WorkspaceBuildConfig {
        self.workspaces
            .get(workspace_id)
            .cloned()
            .unwrap_or_default()
    }

    pub fn set(&mut self, workspace_id: String, cfg: WorkspaceBuildConfig) {
        self.workspaces.insert(workspace_id, cfg);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuildKind {
    Maven,
    Node,
    Go,
    Cargo,
    Python,
}

impl BuildKind {
    pub fn badge(self) -> &'static str {
        match self {
            Self::Maven => "M",
            Self::Node => "JS",
            Self::Go => "Go",
            Self::Cargo => "Rs",
            Self::Python => "Py",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Maven => "Maven",
            Self::Node => "Node",
            Self::Go => "Go",
            Self::Cargo => "Cargo",
            Self::Python => "Python",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildTaskItem {
    /// Display name (e.g. `compile`, `clean install`, `build`, `dev`).
    pub label: String,
    /// Arguments specific to this task (e.g. `["clean", "compile"]` or `["run", "build"]`).
    pub goals: Vec<String>,
    /// Optional description (e.g. the underlying npm script body).
    pub detail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MavenModuleInfo {
    pub name: String,
    pub rel_path: String,
    pub host_root: PathBuf,
    pub profiles: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildProject {
    pub id: String,
    pub name: String,
    pub kind: BuildKind,
    pub host_root: PathBuf,
    pub env: ExecutionEnv,
    pub env_root: String,
    pub has_mvnw: bool,
    pub profiles: Vec<String>,
    pub modules: Vec<MavenModuleInfo>,
    pub tasks: Vec<BuildTaskItem>,
}

/// Concrete command prepared for execution inside `ExecutionEnv`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildCommandSpec {
    pub title: String,
    pub display_cmdline: String,
    pub env: ExecutionEnv,
    pub cwd: String,
    pub host_root: PathBuf,
    pub program: String,
    pub args: Vec<String>,
    pub env_vars: Vec<(String, String)>,
}

/// Parsed clickable compiler error location extracted from a build log line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildErrorLoc {
    pub host_path: PathBuf,
    pub line: u32,
    pub col: u32,
}

pub fn default_maven_lifecycles() -> Vec<BuildTaskItem> {
    vec![
        BuildTaskItem {
            label: "clean".into(),
            goals: vec!["clean".into()],
            detail: None,
        },
        BuildTaskItem {
            label: "validate".into(),
            goals: vec!["validate".into()],
            detail: None,
        },
        BuildTaskItem {
            label: "compile".into(),
            goals: vec!["compile".into()],
            detail: None,
        },
        BuildTaskItem {
            label: "test".into(),
            goals: vec!["test".into()],
            detail: None,
        },
        BuildTaskItem {
            label: "package".into(),
            goals: vec!["package".into()],
            detail: None,
        },
        BuildTaskItem {
            label: "verify".into(),
            goals: vec!["verify".into()],
            detail: None,
        },
        BuildTaskItem {
            label: "install".into(),
            goals: vec!["install".into()],
            detail: None,
        },
        BuildTaskItem {
            label: "clean compile".into(),
            goals: vec!["clean".into(), "compile".into()],
            detail: Some("清理并重新编译".into()),
        },
        BuildTaskItem {
            label: "clean install".into(),
            goals: vec!["clean".into(), "install".into()],
            detail: Some("清理并安装到本地仓库".into()),
        },
    ]
}

/// Discovers Maven, Node (`package.json`), Go, Cargo, and Python build projects inside
/// `workspace_root` (scanning root and immediate non-hidden child directories for multi-repo workspaces).
pub fn discover_build_projects(workspace_root: &Path) -> Vec<BuildProject> {
    let mut candidate_dirs = vec![workspace_root.to_path_buf()];
    if let Ok(entries) = fs::read_dir(workspace_root) {
        let mut children: Vec<PathBuf> = entries
            .flatten()
            .filter_map(|e| {
                let p = e.path();
                let name = p.file_name()?.to_str()?;
                if name.starts_with('.')
                    || matches!(
                        name,
                        "node_modules" | "target" | "build" | "dist" | "out" | ".git"
                    )
                {
                    return None;
                }
                p.is_dir().then_some(p)
            })
            .collect();
        children.sort_by_key(|p| p.to_string_lossy().to_lowercase());
        candidate_dirs.extend(children);
    }

    let mut projects = Vec::new();
    let mut maven_module_roots: HashSet<PathBuf> = HashSet::new();

    // First pass: discover root-level & child-repo Maven projects and record their declared submodules
    // so submodules aren't duplicated as top-level Maven projects.
    for dir in &candidate_dirs {
        if maven_module_roots.contains(dir) {
            continue;
        }
        let pom = dir.join("pom.xml");
        if pom.is_file()
            && let Some(proj) = load_maven_project(dir, &pom)
        {
            for m in &proj.modules {
                maven_module_roots.insert(m.host_root.clone());
            }
            projects.push(proj);
        }
    }

    // Second pass: Node, Go, Cargo, Python projects.
    for dir in &candidate_dirs {
        if dir.join("package.json").is_file()
            && let Some(proj) = load_node_project(dir)
        {
            projects.push(proj);
        }
        if dir.join("go.mod").is_file() {
            projects.push(load_go_project(dir));
        }
        if dir.join("Cargo.toml").is_file() {
            projects.push(load_cargo_project(dir));
        }
        if dir.join("pyproject.toml").is_file() || dir.join("requirements.txt").is_file() {
            projects.push(load_python_project(dir));
        }
    }

    // Put Maven projects first (matching IDEA Java priority), then alphabetical by name.
    projects.sort_by(|a, b| {
        let rank = |k: BuildKind| match k {
            BuildKind::Maven => 0,
            BuildKind::Node => 1,
            BuildKind::Go => 2,
            BuildKind::Cargo => 3,
            BuildKind::Python => 4,
        };
        rank(a.kind)
            .cmp(&rank(b.kind))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });

    projects
}

fn env_and_root(host_root: &Path) -> (ExecutionEnv, String) {
    let env = detect_wsl_env_from_host_path(host_root);
    let env_root = match &env {
        ExecutionEnv::Local => {
            let raw = host_root.to_string_lossy();
            if let Some(rest) = raw.strip_prefix(r"\\?\UNC\") {
                format!(r"\\{rest}")
            } else if let Some(rest) = raw.strip_prefix(r"\\?\") {
                rest.to_owned()
            } else {
                raw.into_owned()
            }
        }
        ExecutionEnv::Wsl { distro } => map_host_to_wsl_path(distro, &host_root.to_string_lossy()),
    };
    (env, env_root)
}

fn dir_basename(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| path.to_string_lossy().into_owned())
}

fn load_maven_project(dir: &Path, pom_path: &Path) -> Option<BuildProject> {
    let xml = fs::read_to_string(pom_path).ok()?;
    let parsed = parse_pom_xml(&xml);
    let name = parsed
        .name
        .or(parsed.artifact_id)
        .unwrap_or_else(|| dir_basename(dir));
    let (env, env_root) = env_and_root(dir);
    let has_mvnw = dir.join("mvnw").is_file() || dir.join("mvnw.cmd").is_file();

    let mut all_profiles = parsed.profiles.clone();
    let mut modules = Vec::new();
    for rel_mod in parsed.modules {
        let clean_rel = rel_mod.trim().trim_matches('/');
        if clean_rel.is_empty() {
            continue;
        }
        let mod_root = dir.join(clean_rel);
        let mod_pom = mod_root.join("pom.xml");
        if !mod_pom.is_file() {
            continue;
        }
        let mod_parsed = fs::read_to_string(&mod_pom)
            .ok()
            .map(|s| parse_pom_xml(&s))
            .unwrap_or_default();
        for p in &mod_parsed.profiles {
            if !all_profiles.contains(p) {
                all_profiles.push(p.clone());
            }
        }
        let mod_name = mod_parsed
            .artifact_id
            .or(mod_parsed.name)
            .unwrap_or_else(|| clean_rel.to_owned());
        modules.push(MavenModuleInfo {
            name: mod_name,
            rel_path: clean_rel.replace('\\', "/"),
            host_root: mod_root,
            profiles: mod_parsed.profiles,
        });
    }

    Some(BuildProject {
        id: format!("maven:{}", dir.display()),
        name,
        kind: BuildKind::Maven,
        host_root: dir.to_path_buf(),
        env,
        env_root,
        has_mvnw,
        profiles: all_profiles,
        modules,
        tasks: default_maven_lifecycles(),
    })
}

fn load_node_project(dir: &Path) -> Option<BuildProject> {
    let raw = fs::read_to_string(dir.join("package.json")).ok()?;
    let val: serde_json::Value = serde_json::from_str(&raw).ok()?;
    let scripts_obj = val.get("scripts")?.as_object()?;
    if scripts_obj.is_empty() {
        return None;
    }
    let name = val
        .get("name")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| dir_basename(dir));

    let ordered: BTreeMap<&String, &serde_json::Value> = scripts_obj.iter().collect();
    let tasks = ordered
        .into_iter()
        .map(|(k, v)| BuildTaskItem {
            label: k.clone(),
            goals: vec!["run".into(), k.clone()],
            detail: v.as_str().map(ToOwned::to_owned),
        })
        .collect();

    let (env, env_root) = env_and_root(dir);
    Some(BuildProject {
        id: format!("node:{}", dir.display()),
        name,
        kind: BuildKind::Node,
        host_root: dir.to_path_buf(),
        env,
        env_root,
        has_mvnw: false,
        profiles: Vec::new(),
        modules: Vec::new(),
        tasks,
    })
}

fn load_go_project(dir: &Path) -> BuildProject {
    let name = fs::read_to_string(dir.join("go.mod"))
        .ok()
        .and_then(|raw| {
            raw.lines()
                .find_map(|l| l.trim().strip_prefix("module "))
                .map(|m| m.trim().rsplit('/').next().unwrap_or(m.trim()).to_owned())
        })
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| dir_basename(dir));
    let (env, env_root) = env_and_root(dir);
    BuildProject {
        id: format!("go:{}", dir.display()),
        name,
        kind: BuildKind::Go,
        host_root: dir.to_path_buf(),
        env,
        env_root,
        has_mvnw: false,
        profiles: Vec::new(),
        modules: Vec::new(),
        tasks: vec![
            BuildTaskItem {
                label: "build".into(),
                goals: vec!["build".into(), "./...".into()],
                detail: Some("go build ./...".into()),
            },
            BuildTaskItem {
                label: "test".into(),
                goals: vec!["test".into(), "./...".into()],
                detail: Some("go test ./...".into()),
            },
            BuildTaskItem {
                label: "vet".into(),
                goals: vec!["vet".into(), "./...".into()],
                detail: Some("go vet ./...".into()),
            },
            BuildTaskItem {
                label: "mod tidy".into(),
                goals: vec!["mod".into(), "tidy".into()],
                detail: Some("go mod tidy".into()),
            },
        ],
    }
}

fn load_cargo_project(dir: &Path) -> BuildProject {
    let name = dir_basename(dir);
    let (env, env_root) = env_and_root(dir);
    BuildProject {
        id: format!("cargo:{}", dir.display()),
        name,
        kind: BuildKind::Cargo,
        host_root: dir.to_path_buf(),
        env,
        env_root,
        has_mvnw: false,
        profiles: Vec::new(),
        modules: Vec::new(),
        tasks: vec![
            BuildTaskItem {
                label: "check".into(),
                goals: vec!["check".into()],
                detail: Some("cargo check".into()),
            },
            BuildTaskItem {
                label: "build".into(),
                goals: vec!["build".into()],
                detail: Some("cargo build".into()),
            },
            BuildTaskItem {
                label: "test".into(),
                goals: vec!["test".into()],
                detail: Some("cargo test".into()),
            },
            BuildTaskItem {
                label: "clippy".into(),
                goals: vec!["clippy".into(), "--all-targets".into()],
                detail: Some("cargo clippy --all-targets".into()),
            },
        ],
    }
}

fn load_python_project(dir: &Path) -> BuildProject {
    let name = dir_basename(dir);
    let (env, env_root) = env_and_root(dir);
    BuildProject {
        id: format!("python:{}", dir.display()),
        name,
        kind: BuildKind::Python,
        host_root: dir.to_path_buf(),
        env,
        env_root,
        has_mvnw: false,
        profiles: Vec::new(),
        modules: Vec::new(),
        tasks: vec![
            BuildTaskItem {
                label: "pytest".into(),
                goals: vec!["-m".into(), "pytest".into()],
                detail: Some("python -m pytest".into()),
            },
            BuildTaskItem {
                label: "compileall".into(),
                goals: vec!["-m".into(), "compileall".into(), ".".into()],
                detail: Some("语法校验所有 .py 文件".into()),
            },
        ],
    }
}

/// Constructs a cross-environment command specification for a build task.
///
/// For Maven submodules, passes `-pl <module_rel> -am` from the parent reactor root (IDEA's
/// recommended multi-module build strategy so sibling module dependencies resolve cleanly).
pub fn build_command_spec(
    project: &BuildProject,
    module_rel: Option<&str>,
    task: &BuildTaskItem,
    cfg: &WorkspaceBuildConfig,
) -> BuildCommandSpec {
    let mut env_vars: Vec<(String, String)> = Vec::new();
    let (program, args) = match project.kind {
        BuildKind::Maven => {
            let program = if !cfg.maven_executable.trim().is_empty() {
                cfg.maven_executable.trim().to_owned()
            } else if project.has_mvnw {
                if matches!(project.env, ExecutionEnv::Local) && cfg!(windows) {
                    ".\\mvnw.cmd".to_owned()
                } else {
                    "./mvnw".to_owned()
                }
            } else {
                "mvn".to_owned()
            };

            let mut args = Vec::new();
            if !cfg.maven_settings_xml.trim().is_empty() {
                args.push("-s".to_owned());
                args.push(cfg.maven_settings_xml.trim().to_owned());
            }
            if !cfg.maven_local_repo.trim().is_empty() {
                args.push(format!("-Dmaven.repo.local={}", cfg.maven_local_repo.trim()));
            }
            if cfg.maven_offline {
                args.push("-o".to_owned());
            }
            if !cfg.maven_active_profiles.is_empty() {
                let valid_profiles: Vec<&str> = cfg
                    .maven_active_profiles
                    .iter()
                    .filter(|p| project.profiles.iter().any(|avail| avail == *p))
                    .map(String::as_str)
                    .collect();
                if !valid_profiles.is_empty() {
                    args.push(format!("-P{}", valid_profiles.join(",")));
                }
            }
            if let Some(mrel) = module_rel.filter(|s| !s.is_empty()) {
                args.push("-pl".to_owned());
                args.push(mrel.to_owned());
                args.push("-am".to_owned());
            }
            args.extend(task.goals.iter().cloned());
            if cfg.maven_skip_tests && !task.goals.iter().any(|g| g == "test") {
                args.push("-DskipTests".to_owned());
            }
            if !cfg.maven_extra_args.trim().is_empty() {
                args.extend(
                    cfg.maven_extra_args
                        .split_whitespace()
                        .map(ToOwned::to_owned),
                );
            }
            if !cfg.java_home.trim().is_empty() {
                env_vars.push(("JAVA_HOME".to_owned(), cfg.java_home.trim().to_owned()));
            }
            (program, args)
        }
        BuildKind::Node => {
            let pm = cfg.node_package_manager.command_name(&project.host_root);
            (pm.to_owned(), task.goals.clone())
        }
        BuildKind::Go => {
            let prog = if cfg.go_executable.trim().is_empty() {
                "go".to_owned()
            } else {
                cfg.go_executable.trim().to_owned()
            };
            (prog, task.goals.clone())
        }
        BuildKind::Cargo => {
            let prog = if cfg.cargo_executable.trim().is_empty() {
                "cargo".to_owned()
            } else {
                cfg.cargo_executable.trim().to_owned()
            };
            (prog, task.goals.clone())
        }
        BuildKind::Python => {
            let prog = if !cfg.python_executable.trim().is_empty() {
                cfg.python_executable.trim().to_owned()
            } else if project.host_root.join(".venv/bin/python").is_file() {
                ".venv/bin/python".to_owned()
            } else if project.host_root.join(".venv/Scripts/python.exe").is_file() {
                ".venv/Scripts/python.exe".to_owned()
            } else {
                "python3".to_owned()
            };
            (prog, task.goals.clone())
        }
    };

    let target_name = match module_rel {
        Some(m) => format!("{} / {m}", project.name),
        None => project.name.clone(),
    };
    let display_cmdline = if args.is_empty() {
        program.clone()
    } else {
        format!("{program} {}", args.join(" "))
    };

    BuildCommandSpec {
        title: format!("{target_name} · {}", task.label),
        display_cmdline,
        env: project.env.clone(),
        cwd: project.env_root.clone(),
        host_root: project.host_root.clone(),
        program,
        args,
        env_vars,
    }
}

/// Parses a compiler error file/line reference from Maven/javac, Cargo, Go, or TypeScript output.
pub fn parse_build_error_location(
    line: &str,
    env: &ExecutionEnv,
    project_host_root: &Path,
) -> Option<BuildErrorLoc> {
    let trimmed = line.trim();

    // 1. Maven / javac: `[ERROR] /path/Foo.java:[120,15] ...` or `[ERROR] C:\path\Foo.java:[120,15]`
    if let Some(bracket_idx) = trimmed.find(":[") {
        let before = trimmed[..bracket_idx]
            .strip_prefix("[ERROR]")
            .or_else(|| trimmed[..bracket_idx].strip_prefix("[WARNING]"))
            .unwrap_or(&trimmed[..bracket_idx])
            .trim();
        let after = &trimmed[bracket_idx + 2..];
        if let Some(close) = after.find(']') {
            let coords = &after[..close];
            let mut nums = coords.split(',');
            if let Some(ln) = nums.next().and_then(|s| s.trim().parse::<u32>().ok()) {
                let col = nums
                    .next()
                    .and_then(|s| s.trim().parse::<u32>().ok())
                    .unwrap_or(1);
                if let Some(host_path) = resolve_error_path(before, env, project_host_root) {
                    return Some(BuildErrorLoc {
                        host_path,
                        line: ln.saturating_sub(1),
                        col: col.saturating_sub(1),
                    });
                }
            }
        }
    }

    // 2. Cargo: `--> crates/app/src/main.rs:42:10`
    if let Some(after_arrow) = trimmed.strip_prefix("--> ")
        && let Some((path_str, ln, col)) = split_path_line_col(after_arrow)
        && let Some(host_path) = resolve_error_path(path_str, env, project_host_root)
    {
        return Some(BuildErrorLoc {
            host_path,
            line: ln.saturating_sub(1),
            col: col.saturating_sub(1),
        });
    }

    // 3. Go / TS / Vite: `path/to/file.go:88:12: ...` or `src/App.tsx:45:12`
    let first_tok = trimmed.split_whitespace().next()?;
    let clean_tok = first_tok.trim_end_matches(':');
    if let Some((path_str, ln, col)) = split_path_line_col(clean_tok)
        && looks_like_source_file(path_str)
        && let Some(host_path) = resolve_error_path(path_str, env, project_host_root)
    {
        return Some(BuildErrorLoc {
            host_path,
            line: ln.saturating_sub(1),
            col: col.saturating_sub(1),
        });
    }

    None
}

fn split_path_line_col(token: &str) -> Option<(&str, u32, u32)> {
    let min_colon = if token.as_bytes().get(1) == Some(&b':') {
        2
    } else {
        0
    };
    let last_colon = token.rfind(':')?;
    if last_colon < min_colon {
        return None;
    }
    let last_num: u32 = token[last_colon + 1..].parse().ok()?;
    let head = &token[..last_colon];
    if let Some(prev_colon) = head.rfind(':')
        && prev_colon >= min_colon
        && let Ok(ln) = head[prev_colon + 1..].parse::<u32>()
    {
        return Some((&head[..prev_colon], ln, last_num));
    }
    Some((head, last_num, 1))
}

fn looks_like_source_file(path: &str) -> bool {
    matches!(
        Path::new(path).extension().and_then(|e| e.to_str()),
        Some(
            "java"
                | "kt"
                | "rs"
                | "go"
                | "ts"
                | "tsx"
                | "js"
                | "jsx"
                | "vue"
                | "py"
                | "xml"
                | "yml"
                | "yaml"
        )
    )
}

fn resolve_error_path(
    raw_path: &str,
    env: &ExecutionEnv,
    project_host_root: &Path,
) -> Option<PathBuf> {
    let clean = raw_path.trim();
    if clean.is_empty() {
        return None;
    }
    if clean.starts_with('/') {
        let host = match env {
            ExecutionEnv::Wsl { distro } => map_wsl_to_host_path(distro, clean, cfg!(windows)),
            ExecutionEnv::Local => PathBuf::from(clean),
        };
        return Some(host);
    }
    if clean.as_bytes().get(1) == Some(&b':') {
        return Some(PathBuf::from(clean));
    }
    Some(project_host_root.join(clean))
}

#[derive(Debug, Default)]
struct ParsedPom {
    artifact_id: Option<String>,
    name: Option<String>,
    modules: Vec<String>,
    profiles: Vec<String>,
}

/// Lightweight XML extractor for `pom.xml` (strips XML comments, extracts top-level
/// `<artifactId>`, `<name>`, `<modules><module>`, and `<profiles><profile><id>`).
fn parse_pom_xml(raw: &str) -> ParsedPom {
    let cleaned = strip_xml_comments(raw);
    let mut out = ParsedPom::default();

    // Extract top-level artifactId & name (skipping <parent>...</parent> block).
    let without_parent = strip_xml_blocks(&cleaned, "parent");
    let without_deps = strip_xml_blocks(&without_parent, "dependencies");
    let without_build = strip_xml_blocks(&without_deps, "build");
    let without_profiles = strip_xml_blocks(&without_build, "profiles");
    out.artifact_id = extract_first_tag_text(&without_profiles, "artifactId");
    out.name = extract_first_tag_text(&without_profiles, "name");

    // Extract <modules><module>...</module></modules>
    for block in extract_all_tag_blocks(&cleaned, "modules") {
        for m in extract_all_tag_texts(&block, "module") {
            if !out.modules.contains(&m) {
                out.modules.push(m);
            }
        }
    }

    // Extract <profiles><profile><id>...</id></profile></profiles>
    for block in extract_all_tag_blocks(&cleaned, "profiles") {
        for prof in extract_all_tag_blocks(&block, "profile") {
            if let Some(id) = extract_first_tag_text(&prof, "id")
                && !out.profiles.contains(&id)
            {
                out.profiles.push(id);
            }
        }
    }

    out
}

fn strip_xml_comments(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(start) = rest.find("<!--") {
        out.push_str(&rest[..start]);
        if let Some(end) = rest[start + 4..].find("-->") {
            rest = &rest[start + 4 + end + 3..];
        } else {
            return out;
        }
    }
    out.push_str(rest);
    out
}

fn strip_xml_blocks(raw: &str, tag: &str) -> String {
    let open = format!("<{tag}");
    let close = format!("</{tag}>");
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(start) = rest.find(&open) {
        let after_tag = rest.as_bytes().get(start + open.len()).copied();
        if !matches!(after_tag, Some(b'>' | b' ' | b'\t' | b'\r' | b'\n')) {
            out.push_str(&rest[..start + open.len()]);
            rest = &rest[start + open.len()..];
            continue;
        }
        out.push_str(&rest[..start]);
        if let Some(end) = rest[start..].find(&close) {
            rest = &rest[start + end + close.len()..];
        } else {
            return out;
        }
    }
    out.push_str(rest);
    out
}

fn extract_all_tag_blocks(raw: &str, tag: &str) -> Vec<String> {
    let open = format!("<{tag}");
    let close = format!("</{tag}>");
    let mut out = Vec::new();
    let mut rest = raw;
    while let Some(start) = rest.find(&open) {
        let after_name = &rest[start + open.len()..];
        let Some(gt) = after_name.find('>') else {
            break;
        };
        if !matches!(after_name.as_bytes().first(), Some(b'>' | b' ' | b'\t' | b'\r' | b'\n')) {
            rest = after_name;
            continue;
        }
        let body_start = start + open.len() + gt + 1;
        let Some(end_rel) = rest[body_start..].find(&close) else {
            break;
        };
        out.push(rest[body_start..body_start + end_rel].to_owned());
        rest = &rest[body_start + end_rel + close.len()..];
    }
    out
}

fn extract_all_tag_texts(raw: &str, tag: &str) -> Vec<String> {
    extract_all_tag_blocks(raw, tag)
        .into_iter()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty() && !s.contains('<'))
        .collect()
}

fn extract_first_tag_text(raw: &str, tag: &str) -> Option<String> {
    extract_all_tag_texts(raw, tag).into_iter().next()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_multi_module_pom_and_builds_maven_command_with_settings_and_profiles() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        fs::write(
            root.join("pom.xml"),
            r#"<project>
  <parent>
    <groupId>org.springframework.boot</groupId>
    <artifactId>spring-boot-starter-parent</artifactId>
  </parent>
  <artifactId>workhub-parent</artifactId>
  <modules>
    <module>workhub-api</module>
    <module>workhub-server</module>
  </modules>
  <profiles>
    <profile><id>dev</id></profile>
    <profile><id>prod</id></profile>
  </profiles>
</project>"#,
        )
        .unwrap();
        fs::create_dir_all(root.join("workhub-api")).unwrap();
        fs::write(
            root.join("workhub-api/pom.xml"),
            "<project><artifactId>workhub-api</artifactId></project>",
        )
        .unwrap();
        fs::create_dir_all(root.join("workhub-server")).unwrap();
        fs::write(
            root.join("workhub-server/pom.xml"),
            "<project><artifactId>workhub-server</artifactId></project>",
        )
        .unwrap();

        let projects = discover_build_projects(root);
        assert_eq!(projects.len(), 1);
        let mvn = &projects[0];
        assert_eq!(mvn.kind, BuildKind::Maven);
        assert_eq!(mvn.name, "workhub-parent");
        assert_eq!(mvn.modules.len(), 2);
        assert_eq!(mvn.profiles, vec!["dev", "prod"]);

        let cfg = WorkspaceBuildConfig {
            maven_settings_xml: "/home/dev/.m2/corp-settings.xml".into(),
            maven_local_repo: "/data/m2".into(),
            java_home: "/usr/lib/jvm/java-17".into(),
            maven_skip_tests: true,
            maven_offline: true,
            maven_active_profiles: vec!["dev".into()],
            maven_extra_args: "-T 1C".into(),
            ..Default::default()
        };
        let compile_task = &mvn.tasks[2]; // compile
        let spec = build_command_spec(mvn, Some("workhub-server"), compile_task, &cfg);
        assert_eq!(spec.program, "mvn");
        assert!(spec.args.contains(&"-s".to_owned()));
        assert!(spec.args.contains(&"/home/dev/.m2/corp-settings.xml".to_owned()));
        assert!(spec.args.contains(&"-Dmaven.repo.local=/data/m2".to_owned()));
        assert!(spec.args.contains(&"-o".to_owned()));
        assert!(spec.args.contains(&"-Pdev".to_owned()));
        assert!(spec.args.contains(&"-pl".to_owned()));
        assert!(spec.args.contains(&"workhub-server".to_owned()));
        assert!(spec.args.contains(&"-am".to_owned()));
        assert!(spec.args.contains(&"-DskipTests".to_owned()));
        assert!(spec.args.contains(&"-T".to_owned()));
        assert_eq!(
            spec.env_vars,
            vec![("JAVA_HOME".to_owned(), "/usr/lib/jvm/java-17".to_owned())]
        );
    }

    #[test]
    fn parses_maven_and_cargo_compiler_error_locations() {
        let root = Path::new("/home/dev/repo");
        let loc = parse_build_error_location(
            "[ERROR] /home/dev/repo/server/src/Main.java:[120,15] cannot find symbol",
            &ExecutionEnv::Local,
            root,
        )
        .expect("maven error");
        assert_eq!(loc.host_path, PathBuf::from("/home/dev/repo/server/src/Main.java"));
        assert_eq!(loc.line, 119);
        assert_eq!(loc.col, 14);

        let rust_loc = parse_build_error_location(
            "  --> crates/app/src/main.rs:42:10",
            &ExecutionEnv::Local,
            root,
        )
        .expect("cargo error");
        assert_eq!(rust_loc.host_path, root.join("crates/app/src/main.rs"));
        assert_eq!(rust_loc.line, 41);
        assert_eq!(rust_loc.col, 9);
    }
}
