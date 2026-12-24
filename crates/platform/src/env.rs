use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::OnceLock;

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use tokio::process::{Child, Command};

/// Execution environment where tools, Git, and Agent processes run.
/// Keeping this boundary in `platform` lets Windows native builds seamlessly
/// drive WSL2 toolchains while Linux/macOS native builds use `Local`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ExecutionEnv {
    #[default]
    Local,
    Wsl {
        distro: String,
    },
}

#[derive(Debug, Clone)]
pub struct CommandOutput {
    pub status_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

impl CommandOutput {
    pub fn success(&self) -> bool {
        self.status_code == Some(0)
    }
}

pub struct ProcessHandle {
    pub child: Child,
    pub env: ExecutionEnv,
}

impl ProcessHandle {
    /// Gracefully closes stdin first, then terminates if the child does not exit in time.
    pub async fn shutdown(mut self) {
        drop(self.child.stdin.take());
        let wait_res =
            tokio::time::timeout(std::time::Duration::from_secs(3), self.child.wait()).await;
        if wait_res.is_err() {
            let _ = self.child.kill().await;
            let _ = self.child.wait().await;
        }
    }
}

impl ExecutionEnv {
    pub fn label(&self) -> String {
        match self {
            Self::Local => "Local".to_string(),
            Self::Wsl { distro } => format!("WSL ({distro})"),
        }
    }

    pub fn is_wsl(&self) -> bool {
        matches!(self, Self::Wsl { .. })
    }

    /// Maps an environment-native path (e.g. POSIX path in WSL) into a host-readable `PathBuf`.
    pub fn to_host_path(&self, env_path: &str) -> PathBuf {
        match self {
            Self::Local => PathBuf::from(env_path),
            Self::Wsl { distro } => map_wsl_to_host_path(distro, env_path, cfg!(windows)),
        }
    }

    /// Maps a host path back into an environment-native path string.
    pub fn to_env_path(&self, host_path: &Path) -> String {
        let raw = host_path.to_string_lossy();
        match self {
            Self::Local => raw.into_owned(),
            Self::Wsl { distro } => map_host_to_wsl_path(distro, &raw),
        }
    }

    /// Resolves the user's home directory inside the target execution environment.
    /// For WSL environments this always returns the POSIX home inside the distro (e.g. `/home/user`),
    /// never the Windows host profile directory.
    pub async fn home_dir(&self) -> Result<String> {
        match self {
            Self::Local => dirs::home_dir()
                .map(|p| p.to_string_lossy().into_owned())
                .ok_or_else(|| anyhow::anyhow!("无法确定当前用户主目录")),
            Self::Wsl { .. } => {
                let out = self
                    .exec("sh", &["-lc", "printf '%s' \"$HOME\""], None)
                    .await?;
                let home = out.stdout.trim();
                if out.success() && home.starts_with('/') {
                    Ok(home.to_owned())
                } else {
                    bail!(
                        "无法获取 {} 内的用户主目录: {}",
                        self.label(),
                        out.stderr.trim()
                    )
                }
            }
        }
    }

    /// Resolves a binary's absolute path inside the target environment.
    /// Uses login shell lookup + common user bin fallbacks so fresh installs (e.g. `~/.local/bin/agy`,
    /// `~/.codex/packages/standalone/current/bin/codex`, or Windows `%LOCALAPPDATA%\agy\bin\agy.exe`)
    /// are discovered immediately without restarting the app.
    pub async fn resolve_binary(&self, bin_name: &str) -> Result<String> {
        let quoted = shell_single_quote(bin_name);
        let script = format!(
            concat!(
                "command -v {bin} 2>/dev/null || ",
                "for p in ",
                "\"$HOME/.local/bin/\"{bin} ",
                "\"$HOME/.codex/packages/standalone/current/bin/\"{bin} ",
                "\"$HOME/.npm-global/bin/\"{bin} ",
                "\"/opt/homebrew/bin/\"{bin} ",
                "\"/opt/homebrew/sbin/\"{bin} ",
                "\"/usr/local/bin/\"{bin}; ",
                "do [ -x \"$p\" ] && printf '%s\\n' \"$p\" && break; done"
            ),
            bin = quoted
        );
        let output = match self {
            Self::Local => {
                if cfg!(windows) {
                    self.exec("where", &[bin_name], None).await?
                } else if cfg!(target_os = "macos") {
                    // macOS GUI `.app` bundles inherit a minimal launchd PATH and default to zsh;
                    // use the user's login shell so ~/.zprofile / Homebrew PATH is loaded.
                    let shell = std::env::var("SHELL")
                        .ok()
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or_else(|| "/bin/zsh".to_owned());
                    self.exec(&shell, &["-lc", &script], None).await?
                } else {
                    self.exec("bash", &["-lc", &script], None).await?
                }
            }
            Self::Wsl { .. } => self.exec("bash", &["-lc", &script], None).await?,
        };

        let resolved = output
            .stdout
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .map(ToOwned::to_owned);

        if let Some(path) = resolved {
            return Ok(path);
        }

        // On Windows Local, installers often append a new directory to the User PATH in the
        // Registry, which the already-running GUI process has not inherited yet. Probe known
        // default install locations first, then query the refreshed Registry PATH via PowerShell.
        if matches!(self, Self::Local) && cfg!(windows) {
            let local_app_data = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
            let roaming_app_data = std::env::var_os("APPDATA").map(PathBuf::from);
            let user_profile = std::env::var_os("USERPROFILE")
                .map(PathBuf::from)
                .or_else(dirs::home_dir);
            for candidate in windows_known_binary_candidates(
                bin_name,
                local_app_data.as_deref(),
                roaming_app_data.as_deref(),
                user_profile.as_deref(),
            ) {
                if candidate.is_file() {
                    return Ok(candidate.to_string_lossy().into_owned());
                }
            }

            let ps_script = format!(
                "$env:Path = [Environment]::GetEnvironmentVariable('Path','User') + ';' + [Environment]::GetEnvironmentVariable('Path','Machine'); \
                 $cmd = Get-Command '{}' -ErrorAction SilentlyContinue | Select-Object -First 1; \
                 if ($cmd) {{ $cmd.Source }}",
                bin_name.replace('\'', "''")
            );
            if let Ok(ps_out) = self
                .exec(
                    "powershell.exe",
                    &["-NoProfile", "-NonInteractive", "-Command", &ps_script],
                    None,
                )
                .await
                && let Some(found) = ps_out
                    .stdout
                    .lines()
                    .map(str::trim)
                    .find(|line| !line.is_empty())
            {
                return Ok(found.to_owned());
            }
        }

        // `where.exe` on localized Windows emits OEM/GBK stderr (e.g. CP936), which
        // becomes replacement-character garble under UTF-8 decoding. Return a clean
        // message instead of leaking raw `where` stderr.
        let extra = if matches!(self, Self::Local) && cfg!(windows) {
            String::new()
        } else {
            let trimmed = output.stderr.trim();
            if trimmed.is_empty() || trimmed.contains('\u{FFFD}') {
                String::new()
            } else {
                format!(" ({trimmed})")
            }
        };
        bail!(
            "未在 {} 中找到 '{bin_name}'，请先安装或手动指定可执行文件路径{extra}",
            self.label()
        )
    }

    /// Spawns a non-interactive child process with piped stdout/stderr so callers can stream
    /// progress output live and cancel cleanly by dropping the returned [`ProcessHandle`].
    pub fn spawn_piped(
        &self,
        program: &str,
        args: &[&str],
        cwd: Option<&str>,
    ) -> Result<ProcessHandle> {
        let mut cmd = self.build_command(program, args, cwd);
        cmd.stdin(Stdio::null());
        cmd.stdout(Stdio::piped());
        cmd.stderr(Stdio::piped());
        cmd.kill_on_drop(true);

        let child = cmd
            .spawn()
            .with_context(|| format!("failed to spawn '{program}' in {}", self.label()))?;

        Ok(ProcessHandle {
            child,
            env: self.clone(),
        })
    }

    /// Runs a command to completion inside the target environment and captures output.
    pub async fn exec(
        &self,
        program: &str,
        args: &[&str],
        cwd: Option<&str>,
    ) -> Result<CommandOutput> {
        let mut cmd = self.build_command(program, args, cwd);
        cmd.kill_on_drop(true);
        cmd.stdin(Stdio::null());
        cmd.stdout(Stdio::piped());
        cmd.stderr(Stdio::piped());

        let out = cmd
            .output()
            .await
            .with_context(|| format!("failed to execute '{program}' in {}", self.label()))?;

        Ok(CommandOutput {
            status_code: out.status.code(),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        })
    }

    /// Spawns a long-lived child process with piped stdio (used for ACP JSON-RPC).
    pub fn spawn_stdio(&self, program: &str, args: &[&str], cwd: &str) -> Result<ProcessHandle> {
        self.spawn_stdio_with_env(program, args, cwd, &[])
    }

    /// Spawns a long-lived child process with piped stdio and extra environment variables.
    /// In WSL environments, appends variable names to `WSLENV` so they cross into the Linux guest.
    pub fn spawn_stdio_with_env(
        &self,
        program: &str,
        args: &[&str],
        cwd: &str,
        extra_env: &[(&str, &str)],
    ) -> Result<ProcessHandle> {
        let mut cmd = self.build_command(program, args, Some(cwd));
        if !extra_env.is_empty() {
            for &(k, v) in extra_env {
                cmd.env(k, v);
            }
            if self.is_wsl() {
                let mut wslenv = std::env::var("WSLENV").unwrap_or_default();
                for &(k, _) in extra_env {
                    if !wslenv.is_empty() && !wslenv.ends_with(':') {
                        wslenv.push(':');
                    }
                    wslenv.push_str(k);
                }
                cmd.env("WSLENV", wslenv);
            }
        }
        cmd.stdin(Stdio::piped());
        cmd.stdout(Stdio::piped());
        cmd.stderr(Stdio::piped());
        cmd.kill_on_drop(true);

        let child = cmd
            .spawn()
            .with_context(|| format!("failed to spawn '{program}' in {}", self.label()))?;

        Ok(ProcessHandle {
            child,
            env: self.clone(),
        })
    }

    /// Reads up to `max_bytes` from a file inside the target environment for preview/image display.
    pub async fn read_file_bytes(&self, env_path: &str, max_bytes: usize) -> Result<Vec<u8>> {
        // A Linux host can drive another WSL distribution. Its /home is not ours.
        if self.is_wsl() && !cfg!(windows) {
            let limit = max_bytes.saturating_add(1).to_string();
            let output = self
                .build_command("head", &["-c", &limit, "--", env_path], None)
                .kill_on_drop(true)
                .stdin(Stdio::null())
                .output()
                .await?;
            if !output.status.success() {
                let exists = self.exec("test", &["-e", env_path], None).await?;
                if exists.status_code == Some(1) {
                    return Err(std::io::Error::from(std::io::ErrorKind::NotFound).into());
                }
                bail!("无法从 {} 读取文件", self.label());
            }
            anyhow::ensure!(output.stdout.len() <= max_bytes, "文件超过读取上限");
            return Ok(output.stdout);
        }
        let mut host_path = self.to_host_path(env_path);
        let meta = match tokio::fs::metadata(&host_path).await {
            Ok(m) => m,
            Err(first_err) if self.is_wsl() => {
                // Windows' WSL 9P share fails to follow Linux absolute symlinks directly;
                // resolve via `readlink -f` inside the distro before retrying.
                if let Ok(out) = self.exec("readlink", &["-f", "--", env_path], None).await
                    && out.success()
                {
                    let resolved = out.stdout.trim();
                    if !resolved.is_empty() {
                        host_path = self.to_host_path(resolved);
                    }
                }
                tokio::fs::metadata(&host_path)
                    .await
                    .with_context(|| format!("cannot stat '{}': {first_err}", host_path.display()))?
            }
            Err(err) => {
                return Err(err)
                    .with_context(|| format!("cannot stat '{}'", host_path.display()));
            }
        };
        if meta.len() as usize > max_bytes {
            bail!(
                "file '{}' ({} bytes) exceeds preview limit ({} bytes)",
                env_path,
                meta.len(),
                max_bytes
            );
        }
        tokio::fs::read(&host_path)
            .await
            .with_context(|| format!("cannot read '{}'", host_path.display()))
    }

    pub fn current_local_label() -> String {
        if let Ok(distro) = std::env::var("WSL_DISTRO_NAME")
            && !distro.trim().is_empty()
        {
            return format!("当前 WSL · {distro}");
        }
        "本机（Local）".to_string()
    }

    /// Discovers other installed WSL distributions via `wsl.exe -l -q`, excluding the
    /// distro the current process is already running inside (if any).
    pub async fn discover_wsl_distros() -> Vec<String> {
        let mut cmd = Command::new("wsl.exe");
        cmd.args(["-l", "-q"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        #[cfg(windows)]
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW

        let Ok(out) = cmd.output().await else {
            return Vec::new();
        };
        if !out.status.success() {
            return Vec::new();
        }
        let current = std::env::var("WSL_DISTRO_NAME").ok();
        filter_other_wsl_distros(parse_wsl_list_output(&out.stdout), current.as_deref())
    }

    pub(crate) fn build_command(&self, program: &str, args: &[&str], cwd: Option<&str>) -> Command {
        #[cfg_attr(not(windows), allow(unused_mut))]
        let mut cmd = match self {
            Self::Local => {
                let mut cmd = Command::new(program);
                cmd.args(args);
                if let Some(dir) = cwd {
                    cmd.current_dir(dir);
                }
                cmd
            }
            Self::Wsl { distro } => {
                // Pass native paths and arguments verbatim. A bare -- invokes the
                // distro shell, which reinterprets spaces, parentheses and escapes.
                let mut cmd = Command::new("wsl.exe");
                cmd.arg("-d").arg(distro);
                if let Some(dir) = cwd {
                    cmd.arg("--cd").arg(dir);
                }
                cmd.arg("--exec").arg(program).args(args);
                cmd
            }
        };
        #[cfg(windows)]
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        cmd
    }
}

/// Shared host-OS temporary directory where pasted clipboard images are written.
pub fn clipboard_temp_dir() -> PathBuf {
    std::env::temp_dir()
        .join(crate::profile::app_namespace())
        .join("clipboard")
}

/// Returns well-known Windows CLI installation paths for `bin_name` so freshly installed
/// binaries (`agy`, `codex`, npm globals) can be discovered without restarting the GUI process.
pub fn windows_known_binary_candidates(
    bin_name: &str,
    local_app_data: Option<&Path>,
    roaming_app_data: Option<&Path>,
    user_profile: Option<&Path>,
) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let exe = format!("{bin_name}.exe");
    let cmd = format!("{bin_name}.cmd");
    if let Some(local) = local_app_data {
        out.push(local.join(bin_name).join("bin").join(&exe));
        out.push(local.join("Programs").join(bin_name).join(&exe));
        out.push(local.join("Microsoft").join("WinGet").join("Links").join(&exe));
    }
    if let Some(home) = user_profile {
        out.push(home.join(".local").join("bin").join(&exe));
        out.push(home.join(".local").join("bin").join(&cmd));
        out.push(
            home.join(".codex")
                .join("packages")
                .join("standalone")
                .join("current")
                .join("bin")
                .join(&exe),
        );
    }
    if let Some(roaming) = roaming_app_data {
        out.push(roaming.join("npm").join(&cmd));
        out.push(roaming.join("npm").join(&exe));
    }
    out
}

/// Returns `true` when `path` is already a Windows host path (drive-letter path
/// like `C:\...` / `C:/...` or UNC / extended path like `\\wsl.localhost\...` / `\\?\...`).
pub fn is_windows_host_path(path: &str) -> bool {
    let bytes = path.as_bytes();
    if bytes.starts_with(br"\\") {
        return true;
    }
    bytes.len() >= 2
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes.len() == 2 || matches!(bytes[2], b'\\' | b'/'))
}

/// Infers whether a host-side path points into a WSL UNC share (`\\wsl.localhost\<distro>\...`,
/// `\\wsl$\<distro>\...`, or canonicalized `\\?\UNC\wsl.localhost\<distro>\...`).
pub fn detect_wsl_env_from_host_path(path: &Path) -> ExecutionEnv {
    let raw = path.to_string_lossy();
    let normalized = raw
        .strip_prefix(r"\\?\UNC\")
        .map(|rest| format!(r"\\{rest}"))
        .unwrap_or_else(|| raw.into_owned());
    let rest = normalized
        .strip_prefix(r"\\wsl.localhost\")
        .or_else(|| normalized.strip_prefix(r"\\wsl$\"));
    if let Some(after) = rest
        && let Some(distro) = after.split('\\').next().filter(|s| !s.is_empty())
    {
        return ExecutionEnv::Wsl {
            distro: distro.to_owned(),
        };
    }
    ExecutionEnv::Local
}

pub fn map_wsl_to_host_path(distro: &str, env_path: &str, is_windows_host: bool) -> PathBuf {
    if !is_windows_host || is_windows_host_path(env_path) {
        return PathBuf::from(env_path);
    }
    let trimmed = env_path.trim_start_matches('/');
    let win_rel = trimmed.replace('/', "\\");
    if win_rel.is_empty() {
        // Win32 UNC share roots require a trailing backslash for `read_dir` / `FindFirstFileW`.
        PathBuf::from(format!(r"\\wsl.localhost\{distro}\"))
    } else {
        PathBuf::from(format!(r"\\wsl.localhost\{distro}\{win_rel}"))
    }
}

pub fn map_host_to_wsl_path(distro: &str, host_path: &str) -> String {
    let normalized = host_path
        .strip_prefix(r"\\?\UNC\")
        .map(|rest| format!(r"\\{rest}"))
        .unwrap_or_else(|| host_path.to_owned());
    let bare_roots = [
        format!(r"\\wsl.localhost\{distro}"),
        format!(r"\\wsl$\{distro}"),
    ];
    for root in &bare_roots {
        if normalized.eq_ignore_ascii_case(root) {
            return "/".to_owned();
        }
    }
    let prefixes = [
        format!(r"\\wsl.localhost\{distro}\"),
        format!(r"\\wsl$\{distro}\"),
    ];
    for prefix in &prefixes {
        if let Some(rest) = normalized.strip_prefix(prefix) {
            return format!("/{}", rest.replace('\\', "/"));
        }
    }
    let bytes = normalized.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        let drive = (bytes[0] as char).to_ascii_lowercase();
        let tail = normalized[2..].trim_start_matches(['\\', '/']).replace('\\', "/");
        if tail.is_empty() {
            return format!("/mnt/{drive}");
        }
        return format!("/mnt/{drive}/{tail}");
    }
    normalized.replace('\\', "/")
}

static WSL_SYMLINK_CACHE: OnceLock<std::sync::Mutex<std::collections::HashMap<PathBuf, PathBuf>>> =
    OnceLock::new();

fn wsl_symlink_cache() -> &'static std::sync::Mutex<std::collections::HashMap<PathBuf, PathBuf>> {
    WSL_SYMLINK_CACHE.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

/// Resolves a host-OS path that points to a Linux symlink over Windows' WSL 9P share
/// (`\\wsl.localhost\<distro>\...` or `\\?\UNC\wsl.localhost\<distro>\...`).
///
/// Fast-paths immediately via in-memory cache or when `std::fs::metadata(path)` succeeds,
/// so normal files and previously resolved symlinks pay zero subprocess overhead.
pub fn resolve_wsl_symlink_host_path(path: &Path) -> PathBuf {
    if let Ok(cache) = wsl_symlink_cache().lock()
        && let Some(hit) = cache.get(path)
    {
        return hit.clone();
    }
    if std::fs::metadata(path).is_ok() {
        return path.to_path_buf();
    }
    if !matches!(detect_wsl_env_from_host_path(path), ExecutionEnv::Wsl { .. }) {
        return path.to_path_buf();
    }
    let batch = resolve_wsl_symlinks_batch(&[path.to_path_buf()]);
    batch.get(path).cloned().unwrap_or_else(|| path.to_path_buf())
}

/// Resolves multiple WSL symlink host paths in a single batched `wsl.exe` invocation per distro
/// and caches every result in memory, avoiding N × subprocess latency when expanding symlinked
/// directories over Windows 9P.
pub fn resolve_wsl_symlinks_batch(
    paths: &[PathBuf],
) -> std::collections::HashMap<PathBuf, PathBuf> {
    let mut out = std::collections::HashMap::with_capacity(paths.len());
    let mut by_distro: std::collections::HashMap<String, Vec<(PathBuf, String)>> =
        std::collections::HashMap::new();

    {
        let cache = wsl_symlink_cache().lock().ok();
        for p in paths {
            if let Some(hit) = cache.as_ref().and_then(|c| c.get(p)) {
                out.insert(p.clone(), hit.clone());
                continue;
            }
            if std::fs::metadata(p).is_ok() {
                out.insert(p.clone(), p.clone());
                continue;
            }
            if let ExecutionEnv::Wsl { distro } = detect_wsl_env_from_host_path(p) {
                let posix = map_host_to_wsl_path(&distro, &p.to_string_lossy());
                by_distro.entry(distro).or_default().push((p.clone(), posix));
            } else {
                out.insert(p.clone(), p.clone());
            }
        }
    }

    for (distro, items) in by_distro {
        // Resolve every uncached symlink in this distro in one subprocess call.
        let mut cmd = std::process::Command::new("wsl.exe");
        cmd.arg("-d")
            .arg(&distro)
            .arg("--exec")
            .arg("sh")
            .arg("-c")
            .arg(r#"for p in "$@"; do readlink -f -- "$p" 2>/dev/null || printf '\n'; done"#)
            .arg("_");
        for (_, posix) in &items {
            cmd.arg(posix);
        }
        cmd.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt as _;
            cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }

        let resolved_lines: Vec<String> = match cmd.output() {
            Ok(res) if res.status.success() => String::from_utf8_lossy(&res.stdout)
                .lines()
                .map(|l| l.trim().to_owned())
                .collect(),
            _ => Vec::new(),
        };

        let mut cache_guard = wsl_symlink_cache().lock().ok();
        if let Some(ref mut cache) = cache_guard
            && cache.len() > 4_096
        {
            cache.clear();
        }
        for (idx, (orig, _)) in items.into_iter().enumerate() {
            let mapped = resolved_lines
                .get(idx)
                .filter(|s| !s.is_empty())
                .map(|s| map_wsl_to_host_path(&distro, s, cfg!(windows)))
                .unwrap_or_else(|| orig.clone());
            if let Some(ref mut cache) = cache_guard {
                cache.insert(orig.clone(), mapped.clone());
            }
            out.insert(orig, mapped);
        }
    }

    out
}

pub fn parse_wsl_list_output(raw: &[u8]) -> Vec<String> {
    // `wsl.exe` emits UTF-16LE on Windows (with or without a 0xFF 0xFE BOM).
    let is_utf16le = raw.starts_with(&[0xFF, 0xFE])
        || (raw.len() >= 2
            && raw.len().is_multiple_of(2)
            && raw.iter().skip(1).step_by(2).any(|&b| b == 0));
    let decoded = if is_utf16le {
        let u16s: Vec<u16> = raw
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes(*c))
            .collect();
        String::from_utf16_lossy(&u16s)
    } else {
        String::from_utf8_lossy(raw).into_owned()
    };

    decoded
        .lines()
        .map(|l| l.trim().trim_start_matches('\u{feff}'))
        .filter(|l| !l.is_empty())
        .map(ToOwned::to_owned)
        .collect()
}

pub fn filter_other_wsl_distros(distros: Vec<String>, current_distro: Option<&str>) -> Vec<String> {
    distros
        .into_iter()
        .filter(|d| current_distro.is_none_or(|cur| !d.eq_ignore_ascii_case(cur.trim())))
        .collect()
}

fn shell_single_quote(input: &str) -> String {
    format!("'{}'", input.replace('\'', "'\\''"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wsl_preserves_program_paths_and_arguments_without_a_shell() {
        let env = ExecutionEnv::Wsl {
            distro: "Ubuntu".into(),
        };
        let command = env.build_command("/opt/my cli", &["(test)", r"%f\0"], Some("/my project"));
        let args: Vec<_> = command.as_std().get_args().collect();
        assert_eq!(
            args,
            [
                "-d",
                "Ubuntu",
                "--cd",
                "/my project",
                "--exec",
                "/opt/my cli",
                "(test)",
                r"%f\0"
            ]
        );
    }

    #[test]
    fn maps_wsl_paths_round_trip_for_windows_host() {
        let root_unc = map_wsl_to_host_path("Ubuntu-24.04", "/", true);
        assert_eq!(root_unc.to_string_lossy(), r"\\wsl.localhost\Ubuntu-24.04\");
        assert_eq!(map_host_to_wsl_path("Ubuntu-24.04", &root_unc.to_string_lossy()), "/");

        let unc = map_wsl_to_host_path("Ubuntu-24.04", "/home/alice/project/all-in-one", true);
        assert_eq!(
            unc.to_string_lossy(),
            r"\\wsl.localhost\Ubuntu-24.04\home\alice\project\all-in-one"
        );
        let posix = map_host_to_wsl_path("Ubuntu-24.04", &unc.to_string_lossy());
        assert_eq!(posix, "/home/alice/project/all-in-one");
    }

    #[test]
    fn maps_legacy_wsl_dollar_unc_to_posix() {
        let posix = map_host_to_wsl_path("Ubuntu", r"\\wsl$\Ubuntu\tmp\chart.png");
        assert_eq!(posix, "/tmp/chart.png");
    }

    #[test]
    fn maps_windows_drive_paths_to_wsl_mnt_paths() {
        assert_eq!(
            map_host_to_wsl_path("Ubuntu", r"C:\Users\alice\AppData\Local\aio"),
            "/mnt/c/Users/alice/AppData/Local/aio"
        );
        assert_eq!(map_host_to_wsl_path("Ubuntu", "D:/work/repo"), "/mnt/d/work/repo");
        assert_eq!(map_host_to_wsl_path("Ubuntu", "C:\\"), "/mnt/c");
    }

    #[test]
    fn preserves_existing_windows_host_paths_when_mapping_for_wsl() {
        let clipboard =
            r"C:\Users\alice\AppData\Local\Temp\all-in-one\clipboard\paste-1700000000000-0.png";
        assert!(is_windows_host_path(clipboard));
        assert_eq!(
            map_wsl_to_host_path("Ubuntu-24.04", clipboard, true).to_string_lossy(),
            clipboard
        );

        let forward_drive = "D:/screenshots/demo.png";
        assert!(is_windows_host_path(forward_drive));
        assert_eq!(
            map_wsl_to_host_path("Ubuntu-24.04", forward_drive, true).to_string_lossy(),
            forward_drive
        );

        let unc = r"\\wsl.localhost\Ubuntu-24.04\home\alice\shot.png";
        assert!(is_windows_host_path(unc));
        assert_eq!(
            map_wsl_to_host_path("Ubuntu-24.04", unc, true).to_string_lossy(),
            unc
        );

        assert!(!is_windows_host_path("/home/alice/shot.png"));
        assert!(!is_windows_host_path("relative/path.png"));
    }

    #[test]
    fn detects_wsl_env_from_standard_and_canonical_unc_paths() {
        assert_eq!(
            detect_wsl_env_from_host_path(Path::new(r"\\wsl.localhost\Ubuntu-24.04\home\alice")),
            ExecutionEnv::Wsl {
                distro: "Ubuntu-24.04".into()
            }
        );
        assert_eq!(
            detect_wsl_env_from_host_path(Path::new(
                r"\\?\UNC\wsl.localhost\Ubuntu-24.04\home\alice"
            )),
            ExecutionEnv::Wsl {
                distro: "Ubuntu-24.04".into()
            }
        );
        assert_eq!(
            detect_wsl_env_from_host_path(Path::new(r"C:\Users\alice")),
            ExecutionEnv::Local
        );
    }

    #[test]
    fn parses_utf16le_wsl_distro_list() {
        let text = "\u{feff}Ubuntu-24.04\r\nDebian\r\n";
        let bytes: Vec<u8> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let parsed = parse_wsl_list_output(&bytes);
        assert_eq!(parsed, vec!["Ubuntu-24.04", "Debian"]);
        assert_eq!(
            filter_other_wsl_distros(parsed, Some("Ubuntu-24.04")),
            vec!["Debian"]
        );
    }

    #[test]
    fn windows_known_binary_candidates_cover_agy_codex_and_npm() {
        let local = Path::new(r"C:\Users\alice\AppData\Local");
        let roaming = Path::new(r"C:\Users\alice\AppData\Roaming");
        let home = Path::new(r"C:\Users\alice");

        let agy = windows_known_binary_candidates("agy", Some(local), Some(roaming), Some(home));
        assert!(agy.iter().any(|p| p.ends_with(Path::new("agy").join("bin").join("agy.exe"))));

        let codex =
            windows_known_binary_candidates("codex", Some(local), Some(roaming), Some(home));
        assert!(codex.iter().any(|p| p.ends_with(Path::new("npm").join("codex.cmd"))));
        assert!(
            codex
                .iter()
                .any(|p| p.ends_with(Path::new("standalone").join("current").join("bin").join("codex.exe")))
        );
    }
}
