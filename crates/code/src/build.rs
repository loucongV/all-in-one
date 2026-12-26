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
    /// Preferred Node package manager for `package.json` scripts (legacy enum fallback).
    #[serde(default)]
    pub node_package_manager: NodePackageManager,
    /// Custom `node` runtime binary path (empty = auto-detect from PATH / version manager).
    #[serde(default)]
    pub node_executable: String,
    /// Custom Node package manager binary path (empty = auto-detect by lockfile).
    #[serde(default)]
    pub node_package_manager_executable: String,
    /// Custom `go` binary path (empty = `go`).
    #[serde(default)]
    pub go_executable: String,
    /// Custom `GOROOT` directory (empty = follow Go default).
    #[serde(default)]
    pub go_root: String,
    /// Custom `GOPATH` directory (empty = follow `go env GOPATH`).
    #[serde(default)]
    pub go_path: String,
    /// Custom `GOPROXY` value (e.g. `https://goproxy.cn,direct`, empty = follow `go env GOPROXY`).
    #[serde(default)]
    pub go_proxy: String,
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

/// A discovered local or WSL toolchain / config file candidate shown in Build Settings dropdowns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolchainCandidate {
    /// Human-readable display title (e.g. `Apache Maven 3.9.9`, `JDK 17.0.12`, `settings.xml`).
    pub label: String,
    /// Concrete path/command in target `ExecutionEnv` path format.
    pub value: String,
    /// Optional secondary hint (e.g. `工作区 Wrapper`, `环境变量 JAVA_HOME`, or linked `<localRepository>`).
    pub detail: Option<String>,
}

/// All auto-probed build toolchains & Maven configs for a workspace's `ExecutionEnv`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorkspaceToolchainProbe {
    pub env: ExecutionEnv,
    pub maven_executables: Vec<ToolchainCandidate>,
    pub maven_settings_files: Vec<ToolchainCandidate>,
    pub maven_local_repos: Vec<ToolchainCandidate>,
    pub java_homes: Vec<ToolchainCandidate>,
    pub go_executables: Vec<ToolchainCandidate>,
    pub go_roots: Vec<ToolchainCandidate>,
    pub go_paths: Vec<ToolchainCandidate>,
    pub go_proxies: Vec<ToolchainCandidate>,
    pub python_executables: Vec<ToolchainCandidate>,
    pub cargo_executables: Vec<ToolchainCandidate>,
    pub node_executables: Vec<ToolchainCandidate>,
    pub node_managers: Vec<ToolchainCandidate>,
}

impl WorkspaceToolchainProbe {
    pub fn env_display_label(&self) -> String {
        match &self.env {
            ExecutionEnv::Local => "本地环境".to_owned(),
            ExecutionEnv::Wsl { distro } => format!("WSL · {distro}"),
        }
    }
}

/// Extracts `<localRepository>...</localRepository>` from a Maven `settings.xml`, ignoring comments.
pub fn extract_maven_local_repository(xml: &str) -> Option<String> {
    let cleaned = strip_xml_comments(xml);
    extract_first_tag_text(&cleaned, "localRepository")
}

/// Picks a POSIX-compatible login shell on macOS so `sh`-syntax probe/build scripts work
/// even when the user's `$SHELL` is `fish`, `nu`, or `tcsh`.
pub fn macos_posix_login_shell() -> String {
    resolve_posix_login_shell(std::env::var("SHELL").ok().as_deref())
}

fn resolve_posix_login_shell(shell_env: Option<&str>) -> String {
    const POSIX_SHELLS: &[&str] = &["zsh", "bash", "sh", "ksh", "dash"];
    if let Some(raw) = shell_env.map(str::trim).filter(|s| !s.is_empty()) {
        let base = Path::new(raw)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default();
        if POSIX_SHELLS.contains(&base) {
            return raw.to_owned();
        }
    }
    "/bin/zsh".to_owned()
}

/// Probes installed Maven, settings.xml, local repos, JDKs, Go, Python, Cargo, and Node package
/// managers in the workspace's target `ExecutionEnv` (Local or WSL).
pub async fn probe_workspace_toolchains(workspace_root: &Path) -> WorkspaceToolchainProbe {
    let env = detect_wsl_env_from_host_path(workspace_root);
    let host_str = workspace_root.to_string_lossy().into_owned();
    let env_root = match &env {
        ExecutionEnv::Wsl { distro } => map_host_to_wsl_path(distro, &host_str),
        ExecutionEnv::Local => host_str,
    };

    if matches!(env, ExecutionEnv::Wsl { .. }) || !cfg!(windows) {
        let shell = if matches!(env, ExecutionEnv::Local) && cfg!(target_os = "macos") {
            macos_posix_login_shell()
        } else {
            "sh".to_owned()
        };
        if let Ok(output) = env
            .exec(&shell, &["-lc", UNIX_TOOLCHAIN_PROBE_SCRIPT], Some(&env_root))
            .await
        {
            return parse_toolchain_probe_output(&output.stdout, env);
        }
        return WorkspaceToolchainProbe {
            env,
            ..Default::default()
        };
    }

    probe_windows_local_toolchains(workspace_root.to_path_buf()).await
}

const UNIX_TOOLCHAIN_PROBE_SCRIPT: &str = r#"
# Ensure Homebrew, SDKMAN current, and common user/toolchain bin directories are searchable
# even in non-interactive shells (WSL `sh -lc` or macOS Finder/Dock launchd PATH).
for extra_bin in \
  "$HOME/.sdkman/candidates/java/current/bin" \
  "$HOME/.sdkman/candidates/maven/current/bin" \
  "$HOME/.local/share/vite-plus/fallback-bin" \
  "$HOME/.local/share/pnpm" \
  "$HOME/.local/share/mise/shims" \
  "$HOME/.volta/bin" \
  "$HOME/.cargo/bin" \
  "$HOME/go/bin" \
  /usr/local/go/bin \
  /opt/homebrew/bin \
  /opt/homebrew/sbin \
  /usr/local/bin \
  "$HOME/.local/bin"; do
  if [ -d "$extra_bin" ]; then
    case ":$PATH:" in
      *":$extra_bin:"*) ;;
      *) PATH="$extra_bin:$PATH" ;;
    esac
  fi
done
if [ -z "${JAVA_HOME:-}" ] && [ -d "$HOME/.sdkman/candidates/java/current" ]; then
  JAVA_HOME=$(readlink -f "$HOME/.sdkman/candidates/java/current" 2>/dev/null || printf '%s' "$HOME/.sdkman/candidates/java/current")
  export JAVA_HOME
fi
export PATH

emit() { printf '%s|%s|%s|%s\n' "$1" "$2" "$3" "$4"; }

# 1. Maven executables (workspace wrapper, PATH, SDKMAN, /opt, /usr/share)
for mw in "./mvnw" ./*/mvnw; do
  if [ -f "$mw" ]; then
    abs=$(readlink -f "$mw" 2>/dev/null || printf '%s/%s' "$PWD" "${mw#./}")
    emit "MVN" "Maven Wrapper (${mw#./})" "$abs" "工作区自带 Wrapper"
  fi
done
if p=$(command -v mvn 2>/dev/null); then
  ver=$(mvn -v 2>/dev/null | head -n 1 | sed 's/\r//g')
  [ -z "$ver" ] && ver="mvn"
  emit "MVN" "$ver" "$p" "PATH 默认"
fi
for cand in "$HOME"/.sdkman/candidates/maven/*/bin/mvn /opt/homebrew/bin/mvn /opt/*maven*/bin/mvn /usr/share/maven/bin/mvn /usr/local/apache-maven*/bin/mvn; do
  if [ -x "$cand" ]; then
    real_cand=$(readlink -f "$cand" 2>/dev/null || printf '%s' "$cand")
    dir=$(dirname "$(dirname "$real_cand")")
    emit "MVN" "Maven ($(basename "$dir"))" "$real_cand" "本机已安装"
  fi
done

# 2. Maven settings.xml files + <localRepository> extraction
scan_settings() {
  f="$1"; src="$2"
  [ -f "$f" ] || return 0
  repo=$(tr '\n' ' ' < "$f" | sed 's/<!--[^>]*-->//g' | sed -n 's/.*<localRepository>[[:space:]]*\([^<[:space:]][^<]*\)[[:space:]]*<\/localRepository>.*/\1/p' | head -n 1)
  emit "SETTINGS" "$(basename "$f")" "$f" "$src${repo:+ :: $repo}"
  if [ -n "$repo" ]; then
    emit "REPO" "配置仓库 ($(basename "$f"))" "$repo" "来自 $f"
  fi
}
for f in "$HOME"/.m2/settings*.xml; do scan_settings "$f" "~/.m2"; done
for f in ./settings*.xml ./*/settings*.xml; do
  [ -f "$f" ] && scan_settings "$(readlink -f "$f" 2>/dev/null || printf '%s' "$f")" "工作区"
done
[ -n "$MAVEN_HOME" ] && scan_settings "$MAVEN_HOME/conf/settings.xml" "MAVEN_HOME"
scan_settings "/etc/maven/settings.xml" "系统全局"

# 3. Default ~/.m2/repository
if [ -d "$HOME/.m2/repository" ]; then
  emit "REPO" "默认本地仓库 (~/.m2/repository)" "$HOME/.m2/repository" "Maven 默认"
fi

# 4. JDKs (JAVA_HOME, PATH java, /usr/lib/jvm, ~/.jdks, SDKMAN, /opt)
emit_jdk() {
  jh="$1"; src="$2"
  [ -x "$jh/bin/java" ] || return 0
  jh=$(readlink -f "$jh" 2>/dev/null || printf '%s' "$jh")
  ver=""
  if [ -f "$jh/release" ]; then
    ver=$(sed -n 's/^JAVA_VERSION="\([^"]*\)".*/\1/p' "$jh/release" | head -n 1)
  fi
  if [ -n "$ver" ]; then
    emit "JDK" "JDK $ver ($(basename "$jh"))" "$jh" "$src"
  else
    emit "JDK" "$(basename "$jh")" "$jh" "$src"
  fi
}
[ -n "$JAVA_HOME" ] && emit_jdk "$JAVA_HOME" "环境变量 JAVA_HOME"
if jp=$(command -v java 2>/dev/null); then
  real_j=$(readlink -f "$jp" 2>/dev/null || printf '%s' "$jp")
  emit_jdk "$(dirname "$(dirname "$real_j")")" "PATH 默认"
fi
for d in /usr/lib/jvm/* "$HOME"/.jdks/* "$HOME"/.sdkman/candidates/java/* /opt/jdk* /opt/java* /usr/local/jdk* /Library/Java/JavaVirtualMachines/*/Contents/Home "$HOME"/Library/Java/JavaVirtualMachines/*/Contents/Home /opt/homebrew/opt/*/libexec/openjdk.jdk/Contents/Home; do
  if [ -d "$d" ]; then
    real_d=$(readlink -f "$d" 2>/dev/null || printf '%s' "$d")
    emit_jdk "$real_d" "本机已安装"
  fi
done

# 5. Go (executable + GOROOT + GOPATH + GOPROXY)
if gp=$(command -v go 2>/dev/null); then
  gv=$(go version 2>/dev/null | awk '{print $3}')
  emit "GO" "Go ${gv#go}" "$gp" "PATH 默认"
  gr=$(go env GOROOT 2>/dev/null)
  [ -n "$gr" ] && [ -d "$gr" ] && emit "GOROOT" "Go ${gv#go} ($(basename "$gr"))" "$gr" "go env GOROOT"
  gpath=$(go env GOPATH 2>/dev/null)
  [ -n "$gpath" ] && emit "GOPATH" "$(basename "$gpath")" "$gpath" "go env GOPATH"
  gproxy=$(go env GOPROXY 2>/dev/null)
  [ -n "$gproxy" ] && emit "GOPROXY" "$gproxy" "$gproxy" "go env GOPROXY"
fi
[ -n "$GOROOT" ] && [ -d "$GOROOT" ] && emit "GOROOT" "GOROOT ($(basename "$GOROOT"))" "$GOROOT" "环境变量 GOROOT"
[ -n "$GOPATH" ] && emit "GOPATH" "$(basename "$GOPATH")" "$GOPATH" "环境变量 GOPATH"
[ -d "$HOME/go" ] && emit "GOPATH" "默认 GOPATH (~/go)" "$HOME/go" "Go 默认"
for g in /usr/local/go/bin/go "$HOME"/sdk/go*/bin/go "$HOME"/.gvm/gos/*/bin/go /opt/homebrew/opt/go/libexec/bin/go; do
  if [ -x "$g" ]; then
    gv=$("$g" version 2>/dev/null | awk '{print $3}')
    root_dir=$(dirname "$(dirname "$g")")
    emit "GO" "Go ${gv#go}" "$g" "本机已安装"
    emit "GOROOT" "Go ${gv#go} ($(basename "$root_dir"))" "$root_dir" "本机已安装"
  fi
done

# 6. Python
for pv in ./.venv/bin/python ./venv/bin/python ./*/.venv/bin/python ./*/venv/bin/python; do
  if [ -x "$pv" ]; then
    abs=$(readlink -f "$pv" 2>/dev/null || printf '%s' "$pv")
    ver=$("$pv" --version 2>&1 | head -n 1)
    emit "PY" "${ver:-Python} (.venv)" "$abs" "项目虚拟环境"
  fi
done
for cmd in python3 python; do
  if pp=$(command -v "$cmd" 2>/dev/null); then
    ver=$("$pp" --version 2>&1 | head -n 1)
    emit "PY" "${ver:-$cmd}" "$pp" "PATH 默认"
  fi
done
for pp in "$HOME"/.pyenv/versions/*/bin/python; do
  [ -x "$pp" ] && emit "PY" "pyenv ($(basename "$(dirname "$(dirname "$pp")")"))" "$pp" "pyenv"
done

# 7. Cargo
if cp=$(command -v cargo 2>/dev/null); then
  cv=$(cargo --version 2>/dev/null | head -n 1)
  emit "CARGO" "${cv:-cargo}" "$cp" "PATH 默认"
elif [ -x "$HOME/.cargo/bin/cargo" ]; then
  emit "CARGO" "cargo" "$HOME/.cargo/bin/cargo" "~/.cargo"
fi

# 8. Node.js runtimes (PATH + nvm / fnm / volta / mise / asdf / vite-plus)
if node_p=$(command -v node 2>/dev/null); then
  node_v=$("$node_p" --version 2>/dev/null | head -n 1 | sed 's/^v//')
  emit "NODERUN" "node" "$node_p" "${node_v:-PATH 默认}"
fi
for np in \
  "$HOME"/.nvm/versions/node/*/bin/node \
  "$HOME"/.fnm/node-versions/*/installation/bin/node \
  "$HOME"/.volta/tools/image/node/*/bin/node \
  "$HOME"/.local/share/mise/installs/node/*/bin/node \
  "$HOME"/.asdf/installs/nodejs/*/bin/node \
  "$HOME"/.local/share/vite-plus/fallback-bin/node; do
  if [ -x "$np" ]; then
    node_v=$("$np" --version 2>/dev/null | head -n 1 | sed 's/^v//')
    emit "NODERUN" "node" "$np" "${node_v:-本机已安装}"
  fi
done

# 9. Node package managers
for pm in pnpm npm yarn bun; do
  if np=$(command -v "$pm" 2>/dev/null); then
    nv=$("$pm" --version 2>/dev/null | head -n 1 | sed 's/^v//')
    emit "NODE" "$pm" "$np" "${nv:-PATH 默认}"
  fi
done
"#;

/// Parses structured probe lines (`KIND|LABEL|VALUE|DETAIL`) into deduplicated candidates.
pub fn parse_toolchain_probe_output(raw: &str, env: ExecutionEnv) -> WorkspaceToolchainProbe {
    let mut probe = WorkspaceToolchainProbe {
        env,
        ..Default::default()
    };
    let mut seen: HashMap<&'static str, HashSet<String>> = HashMap::new();

    for line in raw.lines() {
        let mut parts = line.splitn(4, '|');
        let Some(kind) = parts.next() else {
            continue;
        };
        let Some(label) = parts.next() else {
            continue;
        };
        let Some(value) = parts.next() else {
            continue;
        };
        let detail = parts
            .next()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);
        let value = value.trim().to_owned();
        let label = label.trim().to_owned();
        if value.is_empty() || label.is_empty() {
            continue;
        }
        let bucket_key = match kind {
            "MVN" => "MVN",
            "SETTINGS" => "SETTINGS",
            "REPO" => "REPO",
            "JDK" => "JDK",
            "GO" => "GO",
            "GOROOT" => "GOROOT",
            "GOPATH" => "GOPATH",
            "GOPROXY" => "GOPROXY",
            "PY" => "PY",
            "CARGO" => "CARGO",
            "NODERUN" => "NODERUN",
            "NODE" => "NODE",
            _ => continue,
        };
        if !seen
            .entry(bucket_key)
            .or_default()
            .insert(value.clone())
        {
            continue;
        }
        let cand = ToolchainCandidate {
            label,
            value,
            detail,
        };
        match bucket_key {
            "MVN" => probe.maven_executables.push(cand),
            "SETTINGS" => probe.maven_settings_files.push(cand),
            "REPO" => probe.maven_local_repos.push(cand),
            "JDK" => probe.java_homes.push(cand),
            "GO" => probe.go_executables.push(cand),
            "GOROOT" => probe.go_roots.push(cand),
            "GOPATH" => probe.go_paths.push(cand),
            "GOPROXY" => probe.go_proxies.push(cand),
            "PY" => probe.python_executables.push(cand),
            "CARGO" => probe.cargo_executables.push(cand),
            "NODERUN" => probe.node_executables.push(cand),
            "NODE" => probe.node_managers.push(cand),
            _ => {}
        }
    }

    probe
}

async fn probe_windows_local_toolchains(workspace_root: PathBuf) -> WorkspaceToolchainProbe {
    tokio::task::spawn_blocking(move || probe_windows_local_blocking(&workspace_root))
        .await
        .unwrap_or_default()
}

fn probe_windows_local_blocking(workspace_root: &Path) -> WorkspaceToolchainProbe {
    let mut probe = WorkspaceToolchainProbe {
        env: ExecutionEnv::Local,
        ..Default::default()
    };
    let push_unique = |list: &mut Vec<ToolchainCandidate>, cand: ToolchainCandidate| {
        if !list
            .iter()
            .any(|existing| existing.value.eq_ignore_ascii_case(&cand.value))
        {
            list.push(cand);
        }
    };

    // 1. Maven wrapper & PATH mvn
    for candidate in [
        workspace_root.join("mvnw.cmd"),
        workspace_root.join("mvnw"),
    ] {
        if candidate.is_file() {
            push_unique(
                &mut probe.maven_executables,
                ToolchainCandidate {
                    label: "Maven Wrapper (mvnw.cmd)".into(),
                    value: candidate.to_string_lossy().into_owned(),
                    detail: Some("工作区自带 Wrapper".into()),
                },
            );
        }
    }
    if let Some(mvn_path) = find_in_path_windows("mvn.cmd").or_else(|| find_in_path_windows("mvn"))
    {
        push_unique(
            &mut probe.maven_executables,
            ToolchainCandidate {
                label: "Maven (PATH)".into(),
                value: mvn_path,
                detail: Some("PATH 默认".into()),
            },
        );
    }
    if let Ok(m2_home) = std::env::var("MAVEN_HOME").or_else(|_| std::env::var("M2_HOME")) {
        let bin = PathBuf::from(&m2_home).join("bin").join("mvn.cmd");
        if bin.is_file() {
            push_unique(
                &mut probe.maven_executables,
                ToolchainCandidate {
                    label: "Maven (MAVEN_HOME)".into(),
                    value: bin.to_string_lossy().into_owned(),
                    detail: Some("环境变量 MAVEN_HOME".into()),
                },
            );
        }
        let conf_settings = PathBuf::from(&m2_home).join("conf").join("settings.xml");
        scan_windows_settings(&conf_settings, "MAVEN_HOME", &mut probe);
    }

    // 2. ~/.m2/settings*.xml and ~/.m2/repository
    if let Some(home) = dirs::home_dir() {
        let m2_dir = home.join(".m2");
        if let Ok(rd) = fs::read_dir(&m2_dir) {
            let mut files: Vec<PathBuf> = rd
                .flatten()
                .map(|e| e.path())
                .filter(|p| {
                    p.is_file()
                        && p.file_name()
                            .and_then(|n| n.to_str())
                            .is_some_and(|n| n.starts_with("settings") && n.ends_with(".xml"))
                })
                .collect();
            files.sort();
            for f in files {
                scan_windows_settings(&f, "~/.m2", &mut probe);
            }
        }
        let default_repo = m2_dir.join("repository");
        if default_repo.is_dir() {
            push_unique(
                &mut probe.maven_local_repos,
                ToolchainCandidate {
                    label: "默认本地仓库 (.m2/repository)".into(),
                    value: default_repo.to_string_lossy().into_owned(),
                    detail: Some("Maven 默认".into()),
                },
            );
        }

        // ~/.jdks/*
        scan_windows_jdk_parent(&home.join(".jdks"), "IDEA ~/.jdks", &mut probe.java_homes);
    }

    // 3. JDKs
    if let Ok(jh) = std::env::var("JAVA_HOME") {
        try_add_windows_jdk(Path::new(&jh), "环境变量 JAVA_HOME", &mut probe.java_homes);
    }
    for base in [
        r"C:\Program Files\Java",
        r"C:\Program Files\Eclipse Adoptium",
        r"C:\Program Files\Microsoft",
        r"C:\Program Files\BellSoft",
        r"C:\Program Files\Zulu",
    ] {
        scan_windows_jdk_parent(Path::new(base), "本机已安装", &mut probe.java_homes);
    }

    // 4. Go / Python / Cargo / Node
    if let Some(go_path) = find_in_path_windows("go.exe") {
        if let Some(root_dir) = Path::new(&go_path).parent().and_then(Path::parent) {
            push_unique(
                &mut probe.go_roots,
                ToolchainCandidate {
                    label: "Go (PATH)".into(),
                    value: root_dir.to_string_lossy().into_owned(),
                    detail: Some("PATH 默认".into()),
                },
            );
        }
        push_unique(
            &mut probe.go_executables,
            ToolchainCandidate {
                label: "Go (PATH)".into(),
                value: go_path,
                detail: Some("PATH 默认".into()),
            },
        );
    }
    if let Ok(gr) = std::env::var("GOROOT")
        && Path::new(&gr).is_dir()
    {
        push_unique(
            &mut probe.go_roots,
            ToolchainCandidate {
                label: "GOROOT".into(),
                value: gr,
                detail: Some("环境变量 GOROOT".into()),
            },
        );
    }
    let default_go_root = PathBuf::from(r"C:\Program Files\Go");
    if default_go_root.is_dir() {
        push_unique(
            &mut probe.go_roots,
            ToolchainCandidate {
                label: "Go (Program Files)".into(),
                value: default_go_root.to_string_lossy().into_owned(),
                detail: Some("本机已安装".into()),
            },
        );
    }
    if let Ok(gp) = std::env::var("GOPATH")
        && !gp.trim().is_empty()
    {
        push_unique(
            &mut probe.go_paths,
            ToolchainCandidate {
                label: "GOPATH".into(),
                value: gp,
                detail: Some("环境变量 GOPATH".into()),
            },
        );
    }
    if let Some(home) = dirs::home_dir() {
        let default_gopath = home.join("go");
        if default_gopath.is_dir() {
            push_unique(
                &mut probe.go_paths,
                ToolchainCandidate {
                    label: "默认 GOPATH (~/go)".into(),
                    value: default_gopath.to_string_lossy().into_owned(),
                    detail: Some("Go 默认".into()),
                },
            );
        }
    }
    if let Ok(gproxy) = std::env::var("GOPROXY")
        && !gproxy.trim().is_empty()
    {
        push_unique(
            &mut probe.go_proxies,
            ToolchainCandidate {
                label: gproxy.clone(),
                value: gproxy,
                detail: Some("环境变量 GOPROXY".into()),
            },
        );
    }
    for venv in [
        workspace_root.join(".venv").join("Scripts").join("python.exe"),
        workspace_root.join("venv").join("Scripts").join("python.exe"),
    ] {
        if venv.is_file() {
            push_unique(
                &mut probe.python_executables,
                ToolchainCandidate {
                    label: "Python (.venv)".into(),
                    value: venv.to_string_lossy().into_owned(),
                    detail: Some("项目虚拟环境".into()),
                },
            );
        }
    }
    if let Some(py_path) = find_in_path_windows("python.exe") {
        push_unique(
            &mut probe.python_executables,
            ToolchainCandidate {
                label: "Python (PATH)".into(),
                value: py_path,
                detail: Some("PATH 默认".into()),
            },
        );
    }
    if let Some(cargo_path) = find_in_path_windows("cargo.exe") {
        push_unique(
            &mut probe.cargo_executables,
            ToolchainCandidate {
                label: "Cargo (PATH)".into(),
                value: cargo_path,
                detail: Some("PATH 默认".into()),
            },
        );
    }
    if let Some(node_path) = find_in_path_windows("node.exe") {
        push_unique(
            &mut probe.node_executables,
            ToolchainCandidate {
                label: "node".into(),
                value: node_path,
                detail: Some("PATH 默认".into()),
            },
        );
    }
    if let Ok(appdata) = std::env::var("APPDATA") {
        let nvm_root = PathBuf::from(appdata).join("nvm");
        if let Ok(rd) = fs::read_dir(&nvm_root) {
            for entry in rd.flatten() {
                let candidate = entry.path().join("node.exe");
                if candidate.is_file() {
                    let ver = entry
                        .file_name()
                        .to_string_lossy()
                        .trim_start_matches('v')
                        .to_owned();
                    push_unique(
                        &mut probe.node_executables,
                        ToolchainCandidate {
                            label: "node".into(),
                            value: candidate.to_string_lossy().into_owned(),
                            detail: Some(ver),
                        },
                    );
                }
            }
        }
    }
    for pm in ["pnpm", "npm", "yarn", "bun"] {
        if let Some(p) = find_in_path_windows(&format!("{pm}.cmd"))
            .or_else(|| find_in_path_windows(&format!("{pm}.exe")))
        {
            push_unique(
                &mut probe.node_managers,
                ToolchainCandidate {
                    label: pm.to_owned(),
                    value: p,
                    detail: Some("PATH 默认".into()),
                },
            );
        }
    }

    probe
}

fn scan_windows_settings(path: &Path, source: &str, probe: &mut WorkspaceToolchainProbe) {
    if !path.is_file() {
        return;
    }
    let path_str = path.to_string_lossy().into_owned();
    if probe
        .maven_settings_files
        .iter()
        .any(|s| s.value.eq_ignore_ascii_case(&path_str))
    {
        return;
    }
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("settings.xml")
        .to_owned();
    let repo = fs::read_to_string(path)
        .ok()
        .and_then(|xml| extract_maven_local_repository(&xml));
    let detail = match &repo {
        Some(r) => format!("{source} :: {r}"),
        None => source.to_owned(),
    };
    probe.maven_settings_files.push(ToolchainCandidate {
        label: name.clone(),
        value: path_str.clone(),
        detail: Some(detail),
    });
    if let Some(repo_path) = repo
        && !probe
            .maven_local_repos
            .iter()
            .any(|r| r.value.eq_ignore_ascii_case(&repo_path))
    {
        probe.maven_local_repos.push(ToolchainCandidate {
            label: format!("配置仓库 ({name})"),
            value: repo_path,
            detail: Some(format!("来自 {path_str}")),
        });
    }
}

fn scan_windows_jdk_parent(parent: &Path, source: &str, out: &mut Vec<ToolchainCandidate>) {
    let Ok(rd) = fs::read_dir(parent) else {
        return;
    };
    let mut dirs: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
    dirs.sort();
    for d in dirs {
        try_add_windows_jdk(&d, source, out);
    }
}

fn try_add_windows_jdk(dir: &Path, source: &str, out: &mut Vec<ToolchainCandidate>) {
    let java_exe = dir.join("bin").join("java.exe");
    if !java_exe.is_file() {
        return;
    }
    let val = dir.to_string_lossy().into_owned();
    if out.iter().any(|c| c.value.eq_ignore_ascii_case(&val)) {
        return;
    }
    let base = dir
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("JDK")
        .to_owned();
    let ver = fs::read_to_string(dir.join("release")).ok().and_then(|raw| {
        raw.lines().find_map(|line| {
            line.strip_prefix("JAVA_VERSION=")
                .map(|v| v.trim().trim_matches('"').to_owned())
        })
    });
    let label = match ver {
        Some(v) if !v.is_empty() => format!("JDK {v} ({base})"),
        _ => base,
    };
    out.push(ToolchainCandidate {
        label,
        value: val,
        detail: Some(source.to_owned()),
    });
}

fn find_in_path_windows(binary: &str) -> Option<String> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(binary);
        if candidate.is_file() {
            return Some(candidate.to_string_lossy().into_owned());
        }
    }
    None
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
            label: "site".into(),
            goals: vec!["site".into()],
            detail: None,
        },
        BuildTaskItem {
            label: "deploy".into(),
            goals: vec!["deploy".into()],
            detail: None,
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
            crate::paths::strip_windows_extended_prefix(&host_root.to_string_lossy())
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
            if let Some(bin_dir) = parent_bin_dir(cfg.node_executable.trim()) {
                env_vars.push(("AIO_NODE_BIN_DIR".to_owned(), bin_dir));
            }
            let pm = if !cfg.node_package_manager_executable.trim().is_empty() {
                cfg.node_package_manager_executable.trim().to_owned()
            } else {
                cfg.node_package_manager
                    .command_name(&project.host_root)
                    .to_owned()
            };
            (pm, task.goals.clone())
        }
        BuildKind::Go => {
            if !cfg.go_root.trim().is_empty() {
                env_vars.push(("GOROOT".to_owned(), cfg.go_root.trim().to_owned()));
            }
            if !cfg.go_path.trim().is_empty() {
                env_vars.push(("GOPATH".to_owned(), cfg.go_path.trim().to_owned()));
            }
            if !cfg.go_proxy.trim().is_empty() {
                env_vars.push(("GOPROXY".to_owned(), cfg.go_proxy.trim().to_owned()));
            }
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

fn parent_bin_dir(exec_path: &str) -> Option<String> {
    let trimmed = exec_path.trim().trim_end_matches(['/', '\\']);
    if trimmed.is_empty() {
        return None;
    }
    let idx = trimmed.rfind(['/', '\\'])?;
    if idx == 0 {
        return Some(trimmed[..1].to_owned());
    }
    Some(trimmed[..idx].to_owned())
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

    #[test]
    fn extracts_maven_local_repo_and_parses_probe_candidates() {
        let xml = r#"<settings>
  <!-- <localRepository>/ignored/commented</localRepository> -->
  <localRepository>/data/maven/repo</localRepository>
</settings>"#;
        assert_eq!(
            extract_maven_local_repository(xml).as_deref(),
            Some("/data/maven/repo")
        );

        let raw = concat!(
            "MVN|Apache Maven 3.9.9|/usr/bin/mvn|PATH 默认\n",
            "MVN|Duplicate|/usr/bin/mvn|ignored\n",
            "SETTINGS|settings.xml|/home/dev/.m2/settings.xml|~/.m2 :: /data/maven/repo\n",
            "REPO|配置仓库 (settings.xml)|/data/maven/repo|来自 /home/dev/.m2/settings.xml\n",
            "JDK|JDK 17.0.12 (java-17-openjdk)|/usr/lib/jvm/java-17-openjdk|环境变量 JAVA_HOME\n",
            "GOROOT|Go 1.23.4 (go)|/usr/local/go|go env GOROOT\n",
            "GOPATH|go|/home/dev/go|go env GOPATH\n",
            "GOPROXY|https://goproxy.cn,direct|https://goproxy.cn,direct|go env GOPROXY\n",
            "NODERUN|node|/home/dev/.nvm/versions/node/v22.12.0/bin/node|22.12.0\n",
            "NODE|pnpm|/usr/local/bin/pnpm|9.15.0\n",
        );
        let probe = parse_toolchain_probe_output(
            raw,
            ExecutionEnv::Wsl {
                distro: "Ubuntu-24.04".into(),
            },
        );
        assert_eq!(probe.maven_executables.len(), 1);
        assert_eq!(probe.maven_settings_files.len(), 1);
        assert_eq!(probe.maven_local_repos[0].value, "/data/maven/repo");
        assert_eq!(probe.java_homes[0].label, "JDK 17.0.12 (java-17-openjdk)");
        assert_eq!(probe.go_roots[0].value, "/usr/local/go");
        assert_eq!(probe.go_paths[0].value, "/home/dev/go");
        assert_eq!(probe.go_proxies[0].value, "https://goproxy.cn,direct");
        assert_eq!(
            probe.node_executables[0].value,
            "/home/dev/.nvm/versions/node/v22.12.0/bin/node"
        );
        assert_eq!(probe.node_managers[0].value, "/usr/local/bin/pnpm");
    }

    #[test]
    fn go_build_spec_injects_goroot_gopath_and_goproxy() {
        let proj = BuildProject {
            id: "go:srv".into(),
            name: "srv".into(),
            kind: BuildKind::Go,
            host_root: PathBuf::from("/tmp/srv"),
            env: ExecutionEnv::Local,
            env_root: "/tmp/srv".into(),
            has_mvnw: false,
            profiles: Vec::new(),
            modules: Vec::new(),
            tasks: Vec::new(),
        };
        let task = BuildTaskItem {
            label: "build".into(),
            goals: vec!["build".into(), "./...".into()],
            detail: None,
        };
        let cfg = WorkspaceBuildConfig {
            go_executable: "/usr/local/go/bin/go".into(),
            go_root: "/usr/local/go".into(),
            go_path: "/home/dev/go".into(),
            go_proxy: "https://goproxy.cn,direct".into(),
            ..Default::default()
        };
        let spec = build_command_spec(&proj, None, &task, &cfg);
        assert_eq!(spec.program, "/usr/local/go/bin/go");
        assert!(spec
            .env_vars
            .iter()
            .any(|(k, v)| k == "GOROOT" && v == "/usr/local/go"));
        assert!(spec
            .env_vars
            .iter()
            .any(|(k, v)| k == "GOPATH" && v == "/home/dev/go"));
        assert!(spec
            .env_vars
            .iter()
            .any(|(k, v)| k == "GOPROXY" && v == "https://goproxy.cn,direct"));
    }

    #[test]
    fn node_build_spec_uses_custom_runtime_bin_dir_and_pm_executable() {
        let proj = BuildProject {
            id: "node:web".into(),
            name: "web".into(),
            kind: BuildKind::Node,
            host_root: PathBuf::from("/tmp/web"),
            env: ExecutionEnv::Local,
            env_root: "/tmp/web".into(),
            has_mvnw: false,
            profiles: Vec::new(),
            modules: Vec::new(),
            tasks: Vec::new(),
        };
        let task = BuildTaskItem {
            label: "build".into(),
            goals: vec!["run".into(), "build".into()],
            detail: None,
        };
        let cfg = WorkspaceBuildConfig {
            node_executable: "/home/dev/.nvm/versions/node/v22.12.0/bin/node".into(),
            node_package_manager_executable: "/home/dev/.local/bin/pnpm".into(),
            ..Default::default()
        };
        let spec = build_command_spec(&proj, None, &task, &cfg);
        assert_eq!(spec.program, "/home/dev/.local/bin/pnpm");
        assert_eq!(spec.args, vec!["run", "build"]);
        assert!(spec.env_vars.iter().any(|(k, v)| {
            k == "AIO_NODE_BIN_DIR" && v == "/home/dev/.nvm/versions/node/v22.12.0/bin"
        }));
    }

    #[test]
    fn posix_login_shell_falls_back_to_zsh_for_non_posix_shells() {
        assert_eq!(resolve_posix_login_shell(Some("/bin/zsh")), "/bin/zsh");
        assert_eq!(
            resolve_posix_login_shell(Some("/opt/homebrew/bin/bash")),
            "/opt/homebrew/bin/bash"
        );
        assert_eq!(
            resolve_posix_login_shell(Some("/opt/homebrew/bin/fish")),
            "/bin/zsh"
        );
        assert_eq!(resolve_posix_login_shell(Some("/usr/local/bin/nu")), "/bin/zsh");
        assert_eq!(resolve_posix_login_shell(Some("")), "/bin/zsh");
        assert_eq!(resolve_posix_login_shell(None), "/bin/zsh");
    }
}
