//! IDEA-style Run Configurations engine (zero GPUI dependency).
//!
//! - Auto-discovers runnable entrypoints across polyglot workspaces:
//!   - Spring Boot (`@SpringBootApplication`) and Java (`public static void main`)
//!   - Node (`package.json` `dev` / `start` / `serve` scripts)
//!   - Go (`package main` + `func main(`)
//!   - Cargo (`[[bin]]` / `src/main.rs`)
//!   - Python (`app.py`, `main.py`, `manage.py`)
//! - Persists user overrides (Active Profiles, VM options, Program args, Env vars, custom Shell)
//!   per workspace in SQLite (`code.run_configs.v1`).
//! - Produces `BuildCommandSpec` respecting workspace Maven/JDK/toolchain settings and WSL routing.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;

use aio_platform::Database;
use aio_platform::env::{ExecutionEnv, detect_wsl_env_from_host_path, map_host_to_wsl_path};
use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::build::{BuildCommandSpec, WorkspaceBuildConfig};

const RUN_CONFIG_KV_KEY: &str = "code.run_configs.v1";
pub const CURRENT_FILE_CONFIG_ID: &str = "__current_file__";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunConfigKind {
    SpringBoot,
    JavaMain,
    NodeScript,
    GoMain,
    CargoBin,
    PythonScript,
    ShellCustom,
}

impl RunConfigKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::SpringBoot => "Spring Boot",
            Self::JavaMain => "Java Application",
            Self::NodeScript => "Node Script",
            Self::GoMain => "Go Build",
            Self::CargoBin => "Cargo Run",
            Self::PythonScript => "Python",
            Self::ShellCustom => "Shell Script",
        }
    }

    pub fn is_jvm(self) -> bool {
        matches!(self, Self::SpringBoot | Self::JavaMain)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunConfiguration {
    pub id: String,
    pub name: String,
    pub kind: RunConfigKind,
    /// Working directory relative to the workspace root (empty = workspace root).
    #[serde(default)]
    pub working_dir_rel: String,
    /// Maven parent root relative to workspace root (when inside a Maven project).
    #[serde(default)]
    pub maven_root_rel: Option<String>,
    /// Maven sub-module relative to `maven_root_rel` (for `-pl <module>`).
    #[serde(default)]
    pub maven_module_rel: Option<String>,
    /// Main class FQN, npm script name, Go package, Cargo bin name, Python script, or shell cmd.
    pub target: String,
    /// Optional source file path relative to workspace root.
    #[serde(default)]
    pub source_file_rel: Option<String>,
    /// Spring Boot active profiles (e.g. `dev` or `dev,local`).
    #[serde(default)]
    pub active_profiles: String,
    /// JVM options (e.g. `-Xmx1g -Dfile.encoding=UTF-8`).
    #[serde(default)]
    pub vm_options: String,
    /// Program arguments (e.g. `--server.port=8081`).
    #[serde(default)]
    pub program_args: String,
    /// Environment variables (`KEY=VALUE` separated by `;` or newline).
    #[serde(default)]
    pub env_vars_text: String,
    /// True if auto-discovered and not yet explicitly customized by the user.
    #[serde(default)]
    pub auto_discovered: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct WorkspaceRunConfigs {
    #[serde(default)]
    pub selected_id: Option<String>,
    #[serde(default)]
    pub configs: Vec<RunConfiguration>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RunConfigStore {
    #[serde(default)]
    pub workspaces: HashMap<String, WorkspaceRunConfigs>,
}

impl RunConfigStore {
    pub fn load(db: &Database) -> Self {
        db.get_kv(RUN_CONFIG_KV_KEY)
            .ok()
            .flatten()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, db: &Database) -> Result<()> {
        let json = serde_json::to_string(self)?;
        db.set_kv(RUN_CONFIG_KV_KEY, &json)
    }

    pub fn get(&self, workspace_id: &str) -> WorkspaceRunConfigs {
        self.workspaces
            .get(workspace_id)
            .cloned()
            .unwrap_or_default()
    }

    pub fn set(&mut self, workspace_id: String, state: WorkspaceRunConfigs) {
        self.workspaces.insert(workspace_id, state);
    }
}

/// Merges newly auto-discovered run configurations with previously persisted workspace entries,
/// preserving any user edits (profiles, VM options, args, env vars) and custom shell configs.
pub fn merge_run_configurations(
    saved: &[RunConfiguration],
    discovered: Vec<RunConfiguration>,
) -> Vec<RunConfiguration> {
    let saved_by_id: HashMap<&str, &RunConfiguration> =
        saved.iter().map(|c| (c.id.as_str(), c)).collect();
    let mut merged = Vec::new();
    let mut seen_ids = HashSet::new();

    for mut disc in discovered {
        if let Some(prev) = saved_by_id.get(disc.id.as_str()) {
            disc.name = prev.name.clone();
            disc.active_profiles = prev.active_profiles.clone();
            disc.vm_options = prev.vm_options.clone();
            disc.program_args = prev.program_args.clone();
            disc.env_vars_text = prev.env_vars_text.clone();
            disc.auto_discovered = prev.auto_discovered;
            if !prev.working_dir_rel.is_empty() {
                disc.working_dir_rel = prev.working_dir_rel.clone();
            }
        }
        seen_ids.insert(disc.id.clone());
        merged.push(disc);
    }

    // Keep user-created custom configurations that were not auto-discovered.
    for s in saved {
        if !s.auto_discovered && seen_ids.insert(s.id.clone()) {
            merged.push(s.clone());
        }
    }

    merged.sort_by(|a, b| {
        kind_rank(a.kind)
            .cmp(&kind_rank(b.kind))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    merged
}

fn kind_rank(kind: RunConfigKind) -> u8 {
    match kind {
        RunConfigKind::SpringBoot => 0,
        RunConfigKind::JavaMain => 1,
        RunConfigKind::GoMain => 2,
        RunConfigKind::CargoBin => 3,
        RunConfigKind::NodeScript => 4,
        RunConfigKind::PythonScript => 5,
        RunConfigKind::ShellCustom => 6,
    }
}

/// Auto-discovers runnable applications and scripts inside a workspace.
pub fn discover_run_configurations(workspace_root: &Path) -> Vec<RunConfiguration> {
    let mut found = Vec::new();
    let mut seen_ids = HashSet::new();
    scan_dir_for_run_configs(workspace_root, workspace_root, 0, &mut found, &mut seen_ids);
    found.sort_by(|a, b| {
        kind_rank(a.kind)
            .cmp(&kind_rank(b.kind))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    found
}

const SKIP_DIRS: &[&str] = &[
    ".git",
    ".idea",
    ".vscode",
    ".cursor",
    ".worktrees",
    ".venv",
    "venv",
    "node_modules",
    "target",
    "dist",
    "build",
    "out",
    "vendor",
    "backups",
    "__pycache__",
];

fn scan_dir_for_run_configs(
    workspace_root: &Path,
    dir: &Path,
    depth: usize,
    out: &mut Vec<RunConfiguration>,
    seen_ids: &mut HashSet<String>,
) {
    if depth > 10 || out.len() >= 64 {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut subdirs = Vec::new();
    let mut files = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if path.is_dir() {
            if !SKIP_DIRS.contains(&name.as_str()) && !name.starts_with('.') {
                subdirs.push(path);
            }
        } else if path.is_file() {
            files.push((name, path));
        }
    }
    subdirs.sort();
    files.sort_by(|a, b| a.0.cmp(&b.0));

    for (name, path) in files {
        if name.ends_with(".java") {
            if let Some(cfg) = inspect_java_entrypoint(workspace_root, &path)
                && seen_ids.insert(cfg.id.clone())
            {
                out.push(cfg);
            }
        } else if name == "package.json" && depth <= 2 {
            for cfg in inspect_node_run_scripts(workspace_root, &path) {
                if seen_ids.insert(cfg.id.clone()) {
                    out.push(cfg);
                }
            }
        } else if name == "main.go" && depth <= 4 {
            if let Some(cfg) = inspect_go_main(workspace_root, &path)
                && seen_ids.insert(cfg.id.clone())
            {
                out.push(cfg);
            }
        } else if name == "Cargo.toml" && depth <= 2 {
            if let Some(cfg) = inspect_cargo_bin(workspace_root, &path)
                && seen_ids.insert(cfg.id.clone())
            {
                out.push(cfg);
            }
        } else if matches!(name.as_str(), "app.py" | "main.py" | "manage.py") && depth <= 2
            && let Some(cfg) = inspect_python_entry(workspace_root, &path, &name)
            && seen_ids.insert(cfg.id.clone())
        {
            out.push(cfg);
        }
    }

    for sub in subdirs {
        scan_dir_for_run_configs(workspace_root, &sub, depth + 1, out, seen_ids);
    }
}

fn inspect_java_entrypoint(workspace_root: &Path, java_file: &Path) -> Option<RunConfiguration> {
    // Skip test sources (`src/test/java`) so test runners do not clutter App run configurations.
    let norm = java_file.to_string_lossy().replace('\\', "/");
    if norm.contains("/src/test/") {
        return None;
    }
    let raw = read_prefix_utf8(java_file, 16 * 1024)?;
    let is_spring = raw.contains("@SpringBootApplication")
        || raw.contains("SpringApplication.run(");
    let has_main = raw.contains("public static void main(")
        || raw.contains("static public void main(");
    if !is_spring && !has_main {
        return None;
    }

    let class_name = java_file.file_stem()?.to_str()?.to_owned();
    let package = raw.lines().find_map(|line| {
        let trimmed = line.trim();
        trimmed
            .strip_prefix("package ")
            .and_then(|rest| rest.strip_suffix(';'))
            .map(|p| p.trim().to_owned())
    });
    let fqn = match package {
        Some(pkg) if !pkg.is_empty() => format!("{pkg}.{class_name}"),
        _ => class_name.clone(),
    };

    let (maven_root_rel, maven_module_rel, working_dir_rel) =
        resolve_maven_module_for_file(workspace_root, java_file);
    let source_file_rel = rel_posix(workspace_root, java_file);
    let kind = if is_spring {
        RunConfigKind::SpringBoot
    } else {
        RunConfigKind::JavaMain
    };

    Some(RunConfiguration {
        id: format!("java:{}:{fqn}", working_dir_rel),
        name: class_name,
        kind,
        working_dir_rel,
        maven_root_rel,
        maven_module_rel,
        target: fqn,
        source_file_rel: Some(source_file_rel),
        active_profiles: String::new(),
        vm_options: String::new(),
        program_args: String::new(),
        env_vars_text: String::new(),
        auto_discovered: true,
    })
}

fn resolve_maven_module_for_file(
    workspace_root: &Path,
    file: &Path,
) -> (Option<String>, Option<String>, String) {
    let mut pom_ancestors = Vec::new();
    let mut cur = file.parent();
    while let Some(dir) = cur {
        if dir.join("pom.xml").is_file() {
            pom_ancestors.push(dir.to_path_buf());
        }
        if dir == workspace_root {
            break;
        }
        cur = dir.parent();
    }

    if pom_ancestors.is_empty() {
        let wd = file
            .parent()
            .map(|p| rel_posix(workspace_root, p))
            .unwrap_or_default();
        return (None, None, wd);
    }

    let nearest_pom_dir = &pom_ancestors[0];
    let outermost_pom_dir = pom_ancestors.last().unwrap_or(nearest_pom_dir);
    let maven_root_rel = rel_posix(workspace_root, outermost_pom_dir);
    let working_dir_rel = rel_posix(workspace_root, nearest_pom_dir);
    let maven_module_rel = if nearest_pom_dir != outermost_pom_dir {
        nearest_pom_dir
            .strip_prefix(outermost_pom_dir)
            .ok()
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .filter(|s| !s.is_empty())
    } else {
        None
    };

    (Some(maven_root_rel), maven_module_rel, working_dir_rel)
}

fn inspect_node_run_scripts(workspace_root: &Path, pkg_json: &Path) -> Vec<RunConfiguration> {
    let Ok(raw) = fs::read_to_string(pkg_json) else {
        return Vec::new();
    };
    let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) else {
        return Vec::new();
    };
    let Some(scripts) = val.get("scripts").and_then(|s| s.as_object()) else {
        return Vec::new();
    };
    let dir = pkg_json.parent().unwrap_or(workspace_root);
    let wd_rel = rel_posix(workspace_root, dir);
    let pkg_name = val
        .get("name")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| {
            dir.file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("node")
                .to_owned()
        });

    let mut out = Vec::new();
    for script in ["dev", "start", "serve"] {
        if scripts.contains_key(script) {
            out.push(RunConfiguration {
                id: format!("node:{wd_rel}:{script}"),
                name: format!("{pkg_name} ({script})"),
                kind: RunConfigKind::NodeScript,
                working_dir_rel: wd_rel.clone(),
                maven_root_rel: None,
                maven_module_rel: None,
                target: script.to_owned(),
                source_file_rel: Some(rel_posix(workspace_root, pkg_json)),
                active_profiles: String::new(),
                vm_options: String::new(),
                program_args: String::new(),
                env_vars_text: String::new(),
                auto_discovered: true,
            });
        }
    }
    out
}

fn inspect_go_main(workspace_root: &Path, go_file: &Path) -> Option<RunConfiguration> {
    let raw = read_prefix_utf8(go_file, 8 * 1024)?;
    if !raw.contains("package main") || !raw.contains("func main(") {
        return None;
    }
    let dir = go_file.parent().unwrap_or(workspace_root);
    let wd_rel = rel_posix(workspace_root, dir);
    let name = dir
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("go-app")
        .to_owned();
    Some(RunConfiguration {
        id: format!("go:{wd_rel}"),
        name: format!("go run {name}"),
        kind: RunConfigKind::GoMain,
        working_dir_rel: wd_rel,
        maven_root_rel: None,
        maven_module_rel: None,
        target: ".".to_owned(),
        source_file_rel: Some(rel_posix(workspace_root, go_file)),
        active_profiles: String::new(),
        vm_options: String::new(),
        program_args: String::new(),
        env_vars_text: String::new(),
        auto_discovered: true,
    })
}

fn inspect_cargo_bin(workspace_root: &Path, cargo_toml: &Path) -> Option<RunConfiguration> {
    let dir = cargo_toml.parent()?;
    if !dir.join("src").join("main.rs").is_file() {
        return None;
    }
    let wd_rel = rel_posix(workspace_root, dir);
    let name = dir
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("cargo")
        .to_owned();
    Some(RunConfiguration {
        id: format!("cargo:{wd_rel}"),
        name: format!("cargo run ({name})"),
        kind: RunConfigKind::CargoBin,
        working_dir_rel: wd_rel,
        maven_root_rel: None,
        maven_module_rel: None,
        target: String::new(),
        source_file_rel: Some(rel_posix(workspace_root, &dir.join("src").join("main.rs"))),
        active_profiles: String::new(),
        vm_options: String::new(),
        program_args: String::new(),
        env_vars_text: String::new(),
        auto_discovered: true,
    })
}

fn inspect_python_entry(
    workspace_root: &Path,
    py_file: &Path,
    file_name: &str,
) -> Option<RunConfiguration> {
    let dir = py_file.parent()?;
    let wd_rel = rel_posix(workspace_root, dir);
    let proj_name = dir
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("python");
    Some(RunConfiguration {
        id: format!("py:{wd_rel}:{file_name}"),
        name: format!("{proj_name}/{file_name}"),
        kind: RunConfigKind::PythonScript,
        working_dir_rel: wd_rel,
        maven_root_rel: None,
        maven_module_rel: None,
        target: file_name.to_owned(),
        source_file_rel: Some(rel_posix(workspace_root, py_file)),
        active_profiles: String::new(),
        vm_options: String::new(),
        program_args: if file_name == "manage.py" {
            "runserver".to_owned()
        } else {
            String::new()
        },
        env_vars_text: String::new(),
        auto_discovered: true,
    })
}

/// Builds a transient `RunConfiguration` for the currently active editor file (`Current File`).
pub fn build_current_file_run_config(
    workspace_root: &Path,
    active_file: &Path,
) -> Option<RunConfiguration> {
    let ext = active_file
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())?;
    let file_name = active_file.file_name()?.to_str()?.to_owned();
    let parent = active_file.parent().unwrap_or(workspace_root);
    let wd_rel = rel_posix(workspace_root, parent);

    match ext.as_str() {
        "java" => {
            if let Some(cfg) = inspect_java_entrypoint(workspace_root, active_file) {
                return Some(cfg);
            }
            Some(RunConfiguration {
                id: CURRENT_FILE_CONFIG_ID.to_owned(),
                name: format!("Current File ({file_name})"),
                kind: RunConfigKind::JavaMain,
                working_dir_rel: wd_rel,
                maven_root_rel: None,
                maven_module_rel: None,
                target: file_name,
                source_file_rel: Some(rel_posix(workspace_root, active_file)),
                active_profiles: String::new(),
                vm_options: String::new(),
                program_args: String::new(),
                env_vars_text: String::new(),
                auto_discovered: true,
            })
        }
        "py" => Some(RunConfiguration {
            id: CURRENT_FILE_CONFIG_ID.to_owned(),
            name: format!("Current File ({file_name})"),
            kind: RunConfigKind::PythonScript,
            working_dir_rel: wd_rel,
            maven_root_rel: None,
            maven_module_rel: None,
            target: file_name,
            source_file_rel: Some(rel_posix(workspace_root, active_file)),
            active_profiles: String::new(),
            vm_options: String::new(),
            program_args: String::new(),
            env_vars_text: String::new(),
            auto_discovered: true,
        }),
        "go" => Some(RunConfiguration {
            id: CURRENT_FILE_CONFIG_ID.to_owned(),
            name: format!("Current File ({file_name})"),
            kind: RunConfigKind::GoMain,
            working_dir_rel: wd_rel,
            maven_root_rel: None,
            maven_module_rel: None,
            target: file_name,
            source_file_rel: Some(rel_posix(workspace_root, active_file)),
            active_profiles: String::new(),
            vm_options: String::new(),
            program_args: String::new(),
            env_vars_text: String::new(),
            auto_discovered: true,
        }),
        "sh" => Some(RunConfiguration {
            id: CURRENT_FILE_CONFIG_ID.to_owned(),
            name: format!("Current File ({file_name})"),
            kind: RunConfigKind::ShellCustom,
            working_dir_rel: wd_rel,
            maven_root_rel: None,
            maven_module_rel: None,
            target: format!("sh ./{file_name}"),
            source_file_rel: Some(rel_posix(workspace_root, active_file)),
            active_profiles: String::new(),
            vm_options: String::new(),
            program_args: String::new(),
            env_vars_text: String::new(),
            auto_discovered: true,
        }),
        _ => None,
    }
}

/// Translates a `RunConfiguration` + workspace `WorkspaceBuildConfig` into an executable
/// cross-environment `BuildCommandSpec` (Local or WSL).
pub fn build_run_command_spec(
    cfg: &RunConfiguration,
    workspace_root: &Path,
    build_cfg: &WorkspaceBuildConfig,
) -> BuildCommandSpec {
    let env = detect_wsl_env_from_host_path(workspace_root);
    let host_wd = if cfg.working_dir_rel.is_empty() {
        workspace_root.to_path_buf()
    } else {
        workspace_root.join(&cfg.working_dir_rel)
    };
    let maven_host_root = cfg
        .maven_root_rel
        .as_deref()
        .map(|rel| {
            if rel.is_empty() {
                workspace_root.to_path_buf()
            } else {
                workspace_root.join(rel)
            }
        })
        .unwrap_or_else(|| host_wd.clone());

    let effective_host_cwd = if cfg.kind.is_jvm() && cfg.maven_root_rel.is_some() {
        maven_host_root.clone()
    } else {
        host_wd.clone()
    };
    let cwd = to_env_path(&env, &effective_host_cwd);

    let mut env_vars = parse_env_vars_text(&cfg.env_vars_text);
    if cfg.kind.is_jvm()
        && !build_cfg.java_home.trim().is_empty()
        && !env_vars.iter().any(|(k, _)| k == "JAVA_HOME")
    {
        env_vars.push(("JAVA_HOME".to_owned(), build_cfg.java_home.trim().to_owned()));
    }

    let (program, args) = match cfg.kind {
        RunConfigKind::SpringBoot => {
            let prog = resolve_maven_program(&maven_host_root, &env, build_cfg);
            let mut args = Vec::new();
            append_maven_common_flags(&mut args, build_cfg);
            if let Some(ref module) = cfg.maven_module_rel
                && !module.is_empty()
            {
                args.push("-pl".to_owned());
                args.push(module.clone());
            }
            args.push("spring-boot:run".to_owned());
            if !cfg.target.trim().is_empty() {
                args.push(format!("-Dspring-boot.run.main-class={}", cfg.target.trim()));
            }
            if !cfg.active_profiles.trim().is_empty() {
                args.push(format!(
                    "-Dspring-boot.run.profiles={}",
                    cfg.active_profiles.trim()
                ));
            }
            if !cfg.vm_options.trim().is_empty() {
                args.push(format!(
                    "-Dspring-boot.run.jvmArguments={}",
                    cfg.vm_options.trim()
                ));
            }
            if !cfg.program_args.trim().is_empty() {
                args.push(format!(
                    "-Dspring-boot.run.arguments={}",
                    cfg.program_args.trim()
                ));
            }
            (prog, args)
        }
        RunConfigKind::JavaMain => {
            if cfg.maven_root_rel.is_some() {
                let prog = resolve_maven_program(&maven_host_root, &env, build_cfg);
                let mut args = Vec::new();
                append_maven_common_flags(&mut args, build_cfg);
                if let Some(ref module) = cfg.maven_module_rel
                    && !module.is_empty()
                {
                    args.push("-pl".to_owned());
                    args.push(module.clone());
                }
                args.push("compile".to_owned());
                args.push("exec:java".to_owned());
                args.push(format!("-Dexec.mainClass={}", cfg.target.trim()));
                if !cfg.program_args.trim().is_empty() {
                    args.push(format!("-Dexec.args={}", cfg.program_args.trim()));
                }
                (prog, args)
            } else {
                let mut args = split_args(&cfg.vm_options);
                args.push(cfg.target.trim().to_owned());
                args.extend(split_args(&cfg.program_args));
                ("java".to_owned(), args)
            }
        }
        RunConfigKind::NodeScript => {
            let pm = build_cfg
                .node_package_manager
                .command_name(&host_wd)
                .to_owned();
            let mut args = vec!["run".to_owned(), cfg.target.trim().to_owned()];
            let extra = split_args(&cfg.program_args);
            if !extra.is_empty() {
                args.push("--".to_owned());
                args.extend(extra);
            }
            (pm, args)
        }
        RunConfigKind::GoMain => {
            let go_bin = if build_cfg.go_executable.trim().is_empty() {
                "go".to_owned()
            } else {
                build_cfg.go_executable.trim().to_owned()
            };
            let mut args = vec!["run".to_owned(), cfg.target.trim().to_owned()];
            args.extend(split_args(&cfg.program_args));
            (go_bin, args)
        }
        RunConfigKind::CargoBin => {
            let cargo_bin = if build_cfg.cargo_executable.trim().is_empty() {
                "cargo".to_owned()
            } else {
                build_cfg.cargo_executable.trim().to_owned()
            };
            let mut args = vec!["run".to_owned()];
            if !cfg.target.trim().is_empty() {
                args.push("--bin".to_owned());
                args.push(cfg.target.trim().to_owned());
            }
            let extra = split_args(&cfg.program_args);
            if !extra.is_empty() {
                args.push("--".to_owned());
                args.extend(extra);
            }
            (cargo_bin, args)
        }
        RunConfigKind::PythonScript => {
            let py_bin = if !build_cfg.python_executable.trim().is_empty() {
                build_cfg.python_executable.trim().to_owned()
            } else if host_wd.join(".venv/bin/python").is_file() {
                ".venv/bin/python".to_owned()
            } else if host_wd.join(".venv/Scripts/python.exe").is_file() {
                ".venv\\Scripts\\python.exe".to_owned()
            } else if cfg!(windows) && matches!(env, ExecutionEnv::Local) {
                "python".to_owned()
            } else {
                "python3".to_owned()
            };
            let mut args = vec![cfg.target.trim().to_owned()];
            args.extend(split_args(&cfg.program_args));
            (py_bin, args)
        }
        RunConfigKind::ShellCustom => {
            let full_cmd = if cfg.program_args.trim().is_empty() {
                cfg.target.trim().to_owned()
            } else {
                format!("{} {}", cfg.target.trim(), cfg.program_args.trim())
            };
            if cfg!(windows) && matches!(env, ExecutionEnv::Local) {
                ("cmd.exe".to_owned(), vec!["/C".to_owned(), full_cmd])
            } else {
                ("sh".to_owned(), vec!["-lc".to_owned(), full_cmd])
            }
        }
    };

    let display_cmdline = if args.is_empty() {
        program.clone()
    } else {
        format!("{program} {}", args.join(" "))
    };

    BuildCommandSpec {
        title: format!("Run · {}", cfg.name),
        display_cmdline,
        env,
        cwd,
        host_root: workspace_root.to_path_buf(),
        program,
        args,
        env_vars,
    }
}

fn resolve_maven_program(
    maven_host_root: &Path,
    env: &ExecutionEnv,
    build_cfg: &WorkspaceBuildConfig,
) -> String {
    if !build_cfg.maven_executable.trim().is_empty() {
        return build_cfg.maven_executable.trim().to_owned();
    }
    if matches!(env, ExecutionEnv::Local) && cfg!(windows) {
        if maven_host_root.join("mvnw.cmd").is_file() {
            return ".\\mvnw.cmd".to_owned();
        }
    } else if maven_host_root.join("mvnw").is_file() {
        return "./mvnw".to_owned();
    }
    "mvn".to_owned()
}

fn append_maven_common_flags(args: &mut Vec<String>, build_cfg: &WorkspaceBuildConfig) {
    if !build_cfg.maven_settings_xml.trim().is_empty() {
        args.push("-s".to_owned());
        args.push(build_cfg.maven_settings_xml.trim().to_owned());
    }
    if !build_cfg.maven_local_repo.trim().is_empty() {
        args.push(format!(
            "-Dmaven.repo.local={}",
            build_cfg.maven_local_repo.trim()
        ));
    }
    if build_cfg.maven_offline {
        args.push("-o".to_owned());
    }
}

fn parse_env_vars_text(raw: &str) -> Vec<(String, String)> {
    raw.split(['\n', ';'])
        .filter_map(|part| {
            let trimmed = part.trim();
            let (k, v) = trimmed.split_once('=')?;
            let key = k.trim();
            if key.is_empty() {
                return None;
            }
            Some((key.to_owned(), v.trim().to_owned()))
        })
        .collect()
}

fn split_args(raw: &str) -> Vec<String> {
    raw.split_whitespace().map(ToOwned::to_owned).collect()
}

fn to_env_path(env: &ExecutionEnv, host_path: &Path) -> String {
    let host_str = host_path.to_string_lossy().into_owned();
    match env {
        ExecutionEnv::Wsl { distro } => map_host_to_wsl_path(distro, &host_str),
        ExecutionEnv::Local => host_str,
    }
}

fn rel_posix(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .ok()
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .unwrap_or_default()
}

fn read_prefix_utf8(path: &Path, max_bytes: usize) -> Option<String> {
    use std::io::Read;
    let mut f = fs::File::open(path).ok()?;
    let mut buf = vec![0u8; max_bytes];
    let n = f.read(&mut buf).ok()?;
    buf.truncate(n);
    Some(String::from_utf8_lossy(&buf).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovers_spring_boot_apps_in_multi_module_maven_and_builds_run_command() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        fs::create_dir_all(root.join("finance-backend/server/src/main/java/com/demo")).unwrap();
        fs::write(root.join("finance-backend/pom.xml"), "<project/>").unwrap();
        fs::write(root.join("finance-backend/server/pom.xml"), "<project/>").unwrap();
        fs::write(
            root.join(
                "finance-backend/server/src/main/java/com/demo/FinancePlatformApplication.java",
            ),
            "package com.demo;\n@SpringBootApplication\npublic class FinancePlatformApplication {\n  public static void main(String[] args) {}\n}\n",
        )
        .unwrap();

        let configs = discover_run_configurations(root);
        assert_eq!(configs.len(), 1);
        let mut app = configs[0].clone();
        assert_eq!(app.kind, RunConfigKind::SpringBoot);
        assert_eq!(app.name, "FinancePlatformApplication");
        assert_eq!(app.target, "com.demo.FinancePlatformApplication");
        assert_eq!(app.maven_root_rel.as_deref(), Some("finance-backend"));
        assert_eq!(app.maven_module_rel.as_deref(), Some("server"));

        app.active_profiles = "dev".into();
        app.vm_options = "-Xmx1g".into();
        app.program_args = "--server.port=8081".into();
        app.env_vars_text = "APP_ENV=dev;LOG_LEVEL=INFO".into();

        let build_cfg = WorkspaceBuildConfig {
            maven_settings_xml: "/home/dev/.m2/settings.xml".into(),
            java_home: "/usr/lib/jvm/java-17".into(),
            ..Default::default()
        };
        let spec = build_run_command_spec(&app, root, &build_cfg);
        assert_eq!(spec.program, "mvn");
        assert!(spec.args.contains(&"-pl".to_owned()));
        assert!(spec.args.contains(&"server".to_owned()));
        assert!(spec.args.contains(&"spring-boot:run".to_owned()));
        assert!(
            spec.args
                .contains(&"-Dspring-boot.run.main-class=com.demo.FinancePlatformApplication".to_owned())
        );
        assert!(spec.args.contains(&"-Dspring-boot.run.profiles=dev".to_owned()));
        assert!(spec.args.contains(&"-Dspring-boot.run.jvmArguments=-Xmx1g".to_owned()));
        assert!(spec.env_vars.contains(&("APP_ENV".into(), "dev".into())));
        assert!(
            spec.env_vars
                .contains(&("JAVA_HOME".into(), "/usr/lib/jvm/java-17".into()))
        );
    }
}
