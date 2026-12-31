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

/// Explicit environment variable overrides (set and/or unset) applied when spawning or
/// executing a child process inside an [`ExecutionEnv`].
///
/// In WSL environments, overridden keys are appended to `WSLENV` (deduplicated) so they cross
/// from the Windows host into the Linux guest; removed keys are propagated as empty strings
/// across `WSLENV` so a guest environment cannot retain a stale inherited value.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EnvOverlay {
    pub set: Vec<(String, String)>,
    pub remove: Vec<String>,
}

impl EnvOverlay {
    pub fn is_empty(&self) -> bool {
        self.set.is_empty() && self.remove.is_empty()
    }

    pub fn with_var(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.set.push((key.into(), value.into()));
        self
    }

    pub fn with_removed(mut self, key: impl Into<String>) -> Self {
        self.remove.push(key.into());
        self
    }

    pub fn extend(&mut self, other: &Self) {
        self.remove.extend(other.remove.iter().cloned());
        self.set.extend(other.set.iter().cloned());
    }
}

impl CommandOutput {
    pub fn success(&self) -> bool {
        self.status_code == Some(0)
    }
}

/// Output captured by [`ExecutionEnv::exec_with_env_bounded`], capping retained bytes in memory
/// while draining any excess pipe output to EOF so children never receive premature `SIGPIPE`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoundedCommandOutput {
    pub status_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub stdout_truncated: bool,
    pub stderr_truncated: bool,
}

impl BoundedCommandOutput {
    pub fn success(&self) -> bool {
        self.status_code == Some(0)
    }
}

/// Reads up to `max_bytes` from `reader` into memory and drains any remaining bytes into a small
/// fixed scratch buffer until EOF, preventing both OOM on runaway output and premature `SIGPIPE`.
pub(crate) async fn read_bounded_drain<R: tokio::io::AsyncRead + Unpin>(
    mut reader: R,
    max_bytes: usize,
) -> (String, bool) {
    use tokio::io::AsyncReadExt as _;

    let mut kept = Vec::new();
    let mut truncated = false;
    let mut buf = [0u8; 8192];
    loop {
        match reader.read(&mut buf).await {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                if kept.len() < max_bytes {
                    let take = (max_bytes - kept.len()).min(n);
                    kept.extend_from_slice(&buf[..take]);
                    if take < n {
                        truncated = true;
                    }
                } else {
                    truncated = true;
                }
            }
        }
    }
    (String::from_utf8_lossy(&kept).into_owned(), truncated)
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
        let script = posix_resolve_binary_script(bin_name);
        let is_windows_local = matches!(self, Self::Local) && cfg!(windows);
        let output = match self {
            Self::Local => {
                if cfg!(windows) {
                    self.exec("where", &[bin_name], None).await?
                } else if cfg!(target_os = "macos") {
                    // macOS GUI `.app` bundles inherit a minimal launchd PATH and default to zsh;
                    // use a POSIX-compatible login shell so ~/.zprofile / Homebrew PATH is loaded
                    // without breaking on non-POSIX shells (fish / nu / tcsh).
                    let shell = macos_posix_login_shell(std::env::var("SHELL").ok().as_deref());
                    self.exec(&shell, &["-lc", &script], None).await?
                } else {
                    self.exec("bash", &["-lc", &script], None).await?
                }
            }
            Self::Wsl { .. } => self.exec("bash", &["-lc", &script], None).await?,
        };

        let resolved = if is_windows_local {
            output
                .success()
                .then(|| {
                    output
                        .stdout
                        .lines()
                        .map(str::trim)
                        .find(|line| !line.is_empty() && Path::new(line).is_file())
                        .map(ToOwned::to_owned)
                })
                .flatten()
        } else {
            parse_posix_resolved_binary(&output.stdout).filter(|path| {
                !matches!(self, Self::Local) || Path::new(path).is_file()
            })
        };

        if let Some(path) = resolved {
            return Ok(path);
        }

        // On Windows Local, installers often append a new directory to the User PATH in the
        // Registry, which the already-running GUI process has not inherited yet. Probe known
        // default install locations first, then query the refreshed Registry PATH via PowerShell.
        if is_windows_local {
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
                    &[
                        "-NoProfile",
                        "-NonInteractive",
                        "-InputFormat",
                        "None",
                        "-Command",
                        &ps_script,
                    ],
                    None,
                )
                .await
                && ps_out.success()
                && let Some(found) = ps_out
                    .stdout
                    .lines()
                    .map(str::trim)
                    .find(|line| !line.is_empty() && Path::new(line).is_file())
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
        self.spawn_piped_with_env(program, args, cwd, &EnvOverlay::default())
    }

    /// Same as [`Self::spawn_piped`] with an explicit [`EnvOverlay`].
    pub fn spawn_piped_with_env(
        &self,
        program: &str,
        args: &[&str],
        cwd: Option<&str>,
        overlay: &EnvOverlay,
    ) -> Result<ProcessHandle> {
        let mut cmd = self.build_command_with_overlay(program, args, cwd, overlay);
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
        self.exec_with_env(program, args, cwd, &EnvOverlay::default())
            .await
    }

    /// Same as [`Self::exec`] with an explicit [`EnvOverlay`].
    pub async fn exec_with_env(
        &self,
        program: &str,
        args: &[&str],
        cwd: Option<&str>,
        overlay: &EnvOverlay,
    ) -> Result<CommandOutput> {
        let mut cmd = self.build_command_with_overlay(program, args, cwd, overlay);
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

    /// Executes a command with explicit [`EnvOverlay`], strictly bounding retained stdout/stderr
    /// bytes in memory (draining excess output to EOF to avoid `SIGPIPE`) and enforcing `exec_timeout`.
    /// On Unix, places the child in its own process group so timeouts clean up grandchild processes.
    #[allow(clippy::too_many_arguments)]
    pub async fn exec_with_env_bounded(
        &self,
        program: &str,
        args: &[&str],
        cwd: Option<&str>,
        overlay: &EnvOverlay,
        max_stdout_bytes: usize,
        max_stderr_bytes: usize,
        exec_timeout: std::time::Duration,
    ) -> Result<BoundedCommandOutput> {
        let mut cmd = self.build_command_with_overlay(program, args, cwd, overlay);
        #[cfg(unix)]
        cmd.process_group(0);
        cmd.kill_on_drop(true);
        cmd.stdin(Stdio::null());
        cmd.stdout(Stdio::piped());
        cmd.stderr(Stdio::piped());

        let mut child = cmd
            .spawn()
            .with_context(|| format!("failed to execute '{program}' in {}", self.label()))?;
        #[cfg(unix)]
        let child_pgid = child.id();
        let stdout_pipe = child
            .stdout
            .take()
            .context("bounded command missing stdout pipe")?;
        let stderr_pipe = child
            .stderr
            .take()
            .context("bounded command missing stderr pipe")?;

        let run = async move {
            let read_out = read_bounded_drain(stdout_pipe, max_stdout_bytes);
            let read_err = read_bounded_drain(stderr_pipe, max_stderr_bytes);
            let wait_child = async move {
                child
                    .wait()
                    .await
                    .with_context(|| format!("failed waiting for '{program}'"))
            };
            let ((stdout, stdout_truncated), (stderr, stderr_truncated), status_res) =
                tokio::join!(read_out, read_err, wait_child);
            let status = status_res?;
            Ok::<_, anyhow::Error>(BoundedCommandOutput {
                status_code: status.code(),
                stdout,
                stderr,
                stdout_truncated,
                stderr_truncated,
            })
        };

        match tokio::time::timeout(exec_timeout, run).await {
            Ok(res) => res,
            Err(_) => {
                #[cfg(unix)]
                if let Some(pgid) = child_pgid {
                    let _ = std::process::Command::new("kill")
                        .args(["-9", &format!("-{pgid}")])
                        .stdin(Stdio::null())
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .status();
                }
                bail!("命令执行超时（{}s）", exec_timeout.as_secs())
            }
        }
    }

    /// Spawns a long-lived child process with piped stdio (used for ACP JSON-RPC).
    pub fn spawn_stdio(&self, program: &str, args: &[&str], cwd: &str) -> Result<ProcessHandle> {
        self.spawn_stdio_with_overlay(program, args, cwd, &EnvOverlay::default())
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
        let mut overlay = EnvOverlay::default();
        for &(k, v) in extra_env {
            overlay.set.push((k.to_owned(), v.to_owned()));
        }
        self.spawn_stdio_with_overlay(program, args, cwd, &overlay)
    }

    /// Spawns a long-lived child process with piped stdio and an explicit [`EnvOverlay`].
    pub fn spawn_stdio_with_overlay(
        &self,
        program: &str,
        args: &[&str],
        cwd: &str,
        overlay: &EnvOverlay,
    ) -> Result<ProcessHandle> {
        let mut cmd = self.build_command_with_overlay(program, args, Some(cwd), overlay);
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

    fn build_command_with_overlay(
        &self,
        program: &str,
        args: &[&str],
        cwd: Option<&str>,
        overlay: &EnvOverlay,
    ) -> Command {
        if overlay.is_empty() {
            return self.build_command(program, args, cwd);
        }
        if !self.is_wsl() {
            let mut cmd = self.build_command(program, args, cwd);
            for key in &overlay.remove {
                cmd.env_remove(key);
            }
            for (key, value) in &overlay.set {
                cmd.env(key, value);
            }
            return cmd;
        }
        if needs_wsl_posix_env_trampoline(overlay)
            && let Some((script, carriers)) = build_wsl_posix_env_trampoline(overlay)
        {
            let mut sh_args: Vec<&str> = Vec::with_capacity(args.len() + 4);
            sh_args.push("-c");
            sh_args.push(&script);
            sh_args.push("_");
            sh_args.push(program);
            sh_args.extend_from_slice(args);
            let mut cmd = self.build_command("/bin/sh", &sh_args, cwd);
            let mut wslenv_keys: Vec<&str> = Vec::with_capacity(carriers.len());
            for (carrier, value) in &carriers {
                cmd.env(carrier, value);
                wslenv_keys.push(carrier.as_str());
            }
            let existing = std::env::var("WSLENV").unwrap_or_default();
            let strip_keys: Vec<&str> = overlay
                .remove
                .iter()
                .map(String::as_str)
                .chain(overlay.set.iter().map(|(k, _)| k.as_str()))
                .collect();
            let cleaned = strip_wslenv_keys(&existing, &strip_keys, cfg!(windows));
            let merged = merge_wslenv(&cleaned, &wslenv_keys, cfg!(windows));
            if !merged.is_empty() || !existing.is_empty() {
                cmd.env("WSLENV", merged);
            }
            return cmd;
        }

        let mut cmd = self.build_command(program, args, cwd);
        let mut keys: Vec<&str> = Vec::with_capacity(overlay.set.len());
        for (key, value) in &overlay.set {
            cmd.env(key, value);
            keys.push(key.as_str());
        }
        let existing = std::env::var("WSLENV").unwrap_or_default();
        cmd.env("WSLENV", merge_wslenv(&existing, &keys, cfg!(windows)));
        cmd
    }

    /// Best-effort single-pass detection of `(proxy_url, no_proxy_rules)` for the target
    /// environment: checks environment variables, Windows Internet Settings Registry (`ProxyEnable`
    /// gated), macOS `scutil --proxy`, or a single WSL login shell probe (with POSIX-safe variable
    /// indirection that never globs or word-splits `*` entries).
    pub async fn detect_system_proxy_config(&self) -> (Option<String>, Option<String>) {
        const PROXY_VARS: [&str; 6] = [
            "HTTPS_PROXY",
            "https_proxy",
            "HTTP_PROXY",
            "http_proxy",
            "ALL_PROXY",
            "all_proxy",
        ];
        const NO_PROXY_VARS: [&str; 2] = ["NO_PROXY", "no_proxy"];

        let env_proxy = || {
            PROXY_VARS.iter().find_map(|key| {
                std::env::var(key)
                    .ok()
                    .and_then(|val| normalize_detected_proxy_url(&val))
            })
        };
        let env_no_proxy = || {
            NO_PROXY_VARS.iter().find_map(|key| {
                std::env::var(key)
                    .ok()
                    .map(|val| val.trim().to_owned())
                    .filter(|s| !s.is_empty())
            })
        };

        let host_os_fallback = async {
            if cfg!(windows) {
                if let Ok(out) = Self::Local
                    .exec(
                        "reg.exe",
                        &[
                            "query",
                            r"HKCU\Software\Microsoft\Windows\CurrentVersion\Internet Settings",
                        ],
                        None,
                    )
                    .await
                    && out.success()
                {
                    return parse_windows_reg_proxy_settings(&out.stdout);
                }
                return (None, None);
            }
            #[cfg(target_os = "macos")]
            {
                if let Ok(out) = Self::Local.exec("scutil", &["--proxy"], None).await
                    && out.success()
                {
                    return parse_macos_scutil_proxy(&out.stdout);
                }
            }
            (None, None)
        };

        match self {
            Self::Local => {
                let mut proxy = env_proxy();
                let mut no_proxy = env_no_proxy();
                if proxy.is_none() || no_proxy.is_none() {
                    let (os_proxy, os_no_proxy) = host_os_fallback.await;
                    if proxy.is_none() {
                        proxy = os_proxy;
                    }
                    if no_proxy.is_none() {
                        no_proxy = os_no_proxy;
                    }
                }
                (proxy, no_proxy)
            }
            Self::Wsl { .. } => {
                // Use POSIX-safe indirect assignment (`eval "val=\${$v-}"`) instead of unquoted
                // `eval printf '%s' "\$$v"` so `*` wildcards in NO_PROXY never trigger globbing.
                let script = "for v in HTTPS_PROXY https_proxy HTTP_PROXY http_proxy ALL_PROXY all_proxy; do eval \"val=\\${$v-}\"; if [ -n \"$val\" ]; then printf '\\n__AIO_PROXY__=%s\\n' \"$val\"; break; fi; done; for v in NO_PROXY no_proxy; do eval \"val=\\${$v-}\"; if [ -n \"$val\" ]; then printf '\\n__AIO_NO_PROXY__=%s\\n' \"$val\"; break; fi; done";
                let mut proxy = None;
                let mut no_proxy = None;
                let shell_out = match self.exec("bash", &["-lc", script], None).await {
                    Ok(out) if out.success() => Some(out),
                    _ => self.exec("sh", &["-lc", script], None).await.ok().filter(|o| o.success()),
                };
                if let Some(out) = shell_out {
                    proxy = out
                        .stdout
                        .lines()
                        .rev()
                        .find_map(|line| line.trim().strip_prefix("__AIO_PROXY__="))
                        .and_then(normalize_detected_proxy_url);
                    no_proxy = out
                        .stdout
                        .lines()
                        .rev()
                        .find_map(|line| line.trim().strip_prefix("__AIO_NO_PROXY__="))
                        .map(|s| s.trim().to_owned())
                        .filter(|s| !s.is_empty());
                }
                if proxy.is_none() {
                    proxy = env_proxy();
                }
                if no_proxy.is_none() {
                    no_proxy = env_no_proxy();
                }
                if proxy.is_none() || no_proxy.is_none() {
                    let (os_proxy, os_no_proxy) = host_os_fallback.await;
                    if proxy.is_none() {
                        proxy = os_proxy;
                    }
                    if no_proxy.is_none() {
                        no_proxy = os_no_proxy;
                    }
                }
                (proxy, no_proxy)
            }
        }
    }

    /// Best-effort detection of an active system proxy URL (from standard environment variables,
    /// plus Windows Internet Settings Registry on Windows, `scutil --proxy` on macOS, or guest
    /// login shell in WSL).
    pub async fn detect_system_proxy(&self) -> Option<String> {
        self.detect_system_proxy_config().await.0
    }

    /// Best-effort detection of active `NO_PROXY` / `no_proxy` bypass rules for the target
    /// environment.
    pub async fn detect_system_no_proxy(&self) -> Option<String> {
        self.detect_system_proxy_config().await.1
    }

    /// Checks whether a regular file exists inside the target environment (following symlinks).
    pub async fn file_exists(&self, env_path: &str) -> bool {
        if self.is_wsl() && !cfg!(windows) {
            return self
                .exec("test", &["-f", env_path], None)
                .await
                .is_ok_and(|out| out.success());
        }
        let mut host_path = self.to_host_path(env_path);
        match tokio::fs::metadata(&host_path).await {
            Ok(meta) => meta.is_file(),
            Err(_) if self.is_wsl() => {
                if let Ok(out) = self.exec("readlink", &["-f", "--", env_path], None).await
                    && out.success()
                {
                    let resolved = out.stdout.trim();
                    if !resolved.is_empty() {
                        host_path = self.to_host_path(resolved);
                        return tokio::fs::metadata(&host_path)
                            .await
                            .is_ok_and(|meta| meta.is_file());
                    }
                }
                false
            }
            Err(_) => false,
        }
    }

    /// Reads at most `max_bytes` from the start of a regular file inside the target environment,
    /// truncating cleanly when the file is larger than `max_bytes` without returning an error.
    pub async fn read_file_prefix(&self, env_path: &str, max_bytes: usize) -> Result<Vec<u8>> {
        use tokio::io::AsyncReadExt as _;

        if max_bytes == 0 {
            if !self.file_exists(env_path).await {
                return Err(std::io::Error::from(std::io::ErrorKind::NotFound).into());
            }
            return Ok(Vec::new());
        }

        if self.is_wsl() && !cfg!(windows) {
            if !self.file_exists(env_path).await {
                return Err(std::io::Error::from(std::io::ErrorKind::NotFound).into());
            }
            let limit = max_bytes.to_string();
            let output = self
                .build_command("head", &["-c", &limit, "--", env_path], None)
                .kill_on_drop(true)
                .stdin(Stdio::null())
                .output()
                .await?;
            if !output.status.success() {
                bail!("无法从 {} 读取文件", self.label());
            }
            return Ok(output.stdout);
        }

        let mut host_path = self.to_host_path(env_path);
        let meta = match tokio::fs::metadata(&host_path).await {
            Ok(m) => m,
            Err(first_err) if self.is_wsl() => {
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
        anyhow::ensure!(
            meta.is_file(),
            "path '{}' is not a regular file",
            env_path
        );
        let file = tokio::fs::File::open(&host_path)
            .await
            .with_context(|| format!("cannot open '{}'", host_path.display()))?;
        let mut buf = Vec::with_capacity((meta.len() as usize).min(max_bytes).min(64 * 1024));
        file.take(max_bytes as u64)
            .read_to_end(&mut buf)
            .await
            .with_context(|| format!("cannot read '{}'", host_path.display()))?;
        Ok(buf)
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

fn is_posix_env_var_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == b'_')
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// Returns `true` when forwarding `overlay` from Windows into WSL2 requires an in-guest POSIX
/// `sh -c` trampoline so Win32's case-insensitive environment block and WSL2's mirrored
/// auto-proxy cannot drop or clobber lowercase/uppercase pairs (e.g. `NO_PROXY` + `no_proxy`,
/// `HTTP_PROXY` + `http_proxy`, or `unset` in `ProxyMode::Direct`).
fn needs_wsl_posix_env_trampoline(overlay: &EnvOverlay) -> bool {
    if !overlay.remove.is_empty() {
        return true;
    }
    let mut seen_upper = std::collections::HashSet::with_capacity(overlay.set.len());
    for (key, _) in &overlay.set {
        let upper = key.to_ascii_uppercase();
        if matches!(
            upper.as_str(),
            "NO_PROXY" | "HTTP_PROXY" | "HTTPS_PROXY" | "ALL_PROXY"
        ) || key.bytes().any(|b| b.is_ascii_lowercase())
            || !seen_upper.insert(upper)
        {
            return true;
        }
    }
    false
}

/// Builds a secret-safe POSIX `sh -c` trampoline script + unique uppercase `AIO_WSL_ENV_<n>`
/// carrier variables. Secret values travel exclusively through Win32 -> WSL `WSLENV` (never
/// in command-line arguments) and carrier variables are immediately `unset` before `exec "$@"`.
fn build_wsl_posix_env_trampoline(overlay: &EnvOverlay) -> Option<(String, Vec<(String, String)>)> {
    let mut script = String::new();
    let mut carriers = Vec::with_capacity(overlay.set.len());

    for key in &overlay.remove {
        if !is_posix_env_var_name(key) {
            continue;
        }
        script.push_str("unset ");
        script.push_str(key);
        script.push_str("; ");
    }

    for (idx, (key, value)) in overlay.set.iter().enumerate() {
        if !is_posix_env_var_name(key) {
            continue;
        }
        let carrier = format!("AIO_WSL_ENV_{idx}");
        script.push_str("export ");
        script.push_str(key);
        script.push_str("=\"$");
        script.push_str(&carrier);
        script.push_str("\"; unset ");
        script.push_str(&carrier);
        script.push_str("; ");
        carriers.push((carrier, value.clone()));
    }

    if script.is_empty() {
        return None;
    }
    script.push_str("exec \"$@\"");
    Some((script, carriers))
}

fn strip_wslenv_keys(existing: &str, keys: &[&str], win_host: bool) -> String {
    let mut parts: Vec<String> = existing
        .split(':')
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned)
        .collect();
    for &key in keys {
        if key.is_empty() {
            continue;
        }
        parts.retain(|p| {
            let name = p.split('/').next().unwrap_or("");
            if win_host {
                !name.eq_ignore_ascii_case(key)
            } else {
                name != key
            }
        });
    }
    parts.join(":")
}

fn merge_wslenv(existing: &str, keys: &[&str], win_host: bool) -> String {
    let mut parts: Vec<String> = existing
        .split(':')
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned)
        .collect();
    for &key in keys {
        if key.is_empty() {
            continue;
        }
        // Unconditionally strip any prior entry for `key` (including combined flags like `/wp`
        // or path/list translation flags `/p`, `/l` that would corrupt injected secrets/URLs).
        parts.retain(|p| {
            let name = p.split('/').next().unwrap_or("");
            if win_host {
                !name.eq_ignore_ascii_case(key)
            } else {
                name != key
            }
        });
        // On Windows hosts, append `/u` (strictly Win32 -> WSL unidirectional) so injected secrets
        // cannot propagate back into Win32 `.exe` interop children spawned from inside WSL.
        if win_host {
            parts.push(format!("{key}/u"));
        } else {
            parts.push(key.to_owned());
        }
    }
    parts.join(":")
}

fn normalize_detected_proxy_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.contains(char::is_whitespace) {
        return None;
    }
    if trimmed.contains("://") {
        Some(trimmed.to_owned())
    } else {
        Some(format!("http://{trimmed}"))
    }
}

fn parse_reg_value<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let rest = line.trim().strip_prefix(key)?;
    if !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let rest = rest.trim_start();
    let mut parts = rest.splitn(2, char::is_whitespace);
    let _reg_type = parts.next()?;
    let value = parts.next()?.trim();
    (!value.is_empty()).then_some(value)
}

fn parse_windows_reg_proxy_settings(output: &str) -> (Option<String>, Option<String>) {
    let mut enabled = false;
    let mut server: Option<&str> = None;
    let mut override_val: Option<&str> = None;
    for line in output.lines() {
        if let Some(val) = parse_reg_value(line, "ProxyEnable") {
            enabled = val.eq_ignore_ascii_case("0x1") || val == "1";
        } else if let Some(val) = parse_reg_value(line, "ProxyServer") {
            server = Some(val);
        } else if let Some(val) = parse_reg_value(line, "ProxyOverride") {
            override_val = Some(val);
        }
    }
    if !enabled {
        return (None, None);
    }
    let proxy = server.and_then(parse_windows_proxy_server_value);
    let no_proxy = override_val.map(str::to_owned);
    (proxy, no_proxy)
}

#[cfg(any(target_os = "macos", test))]
fn parse_macos_scutil_proxy(output: &str) -> (Option<String>, Option<String>) {
    let mut https_en = false;
    let mut https_host = None::<String>;
    let mut https_port = None::<String>;
    let mut http_en = false;
    let mut http_host = None::<String>;
    let mut http_port = None::<String>;
    let mut socks_en = false;
    let mut socks_host = None::<String>;
    let mut socks_port = None::<String>;
    let mut in_exceptions = false;
    let mut exceptions = Vec::<String>::new();

    for line in output.lines() {
        let trimmed = line.trim();
        if in_exceptions {
            if trimmed == "}" {
                in_exceptions = false;
                continue;
            }
            if let Some((_, val)) = trimmed.split_once(':') {
                let entry = val.trim();
                if !entry.is_empty() {
                    exceptions.push(entry.to_owned());
                }
            }
            continue;
        }
        if trimmed.starts_with("ExceptionsList") && trimmed.contains('{') {
            in_exceptions = true;
            continue;
        }
        let Some((k, v)) = trimmed.split_once(':') else {
            continue;
        };
        let key = k.trim();
        let val = v.trim();
        match key {
            "HTTPSEnable" => https_en = val == "1",
            "HTTPSProxy" => https_host = (!val.is_empty()).then(|| val.to_owned()),
            "HTTPSPort" => https_port = (!val.is_empty()).then(|| val.to_owned()),
            "HTTPEnable" => http_en = val == "1",
            "HTTPProxy" => http_host = (!val.is_empty()).then(|| val.to_owned()),
            "HTTPPort" => http_port = (!val.is_empty()).then(|| val.to_owned()),
            "SOCKSEnable" => socks_en = val == "1",
            "SOCKSProxy" => socks_host = (!val.is_empty()).then(|| val.to_owned()),
            "SOCKSPort" => socks_port = (!val.is_empty()).then(|| val.to_owned()),
            _ => {}
        }
    }

    let fmt_url = |scheme: &str, host: Option<String>, port: Option<String>| -> Option<String> {
        let h = host?;
        let raw = match port {
            Some(p) => format!("{scheme}://{h}:{p}"),
            None => format!("{scheme}://{h}"),
        };
        normalize_detected_proxy_url(&raw)
    };
    let proxy = if https_en {
        fmt_url("http", https_host, https_port)
    } else if http_en {
        fmt_url("http", http_host, http_port)
    } else if socks_en {
        fmt_url("socks5", socks_host, socks_port)
    } else {
        None
    };
    let no_proxy = (proxy.is_some() && !exceptions.is_empty()).then(|| exceptions.join(","));
    (proxy, no_proxy)
}

/// Normalizes a `NO_PROXY` / Windows `ProxyOverride` list so both Windows/Go/Node tools
/// (`*.example.com`) and POSIX/curl/Rust `reqwest` clients (`.example.com`) recognize every
/// wildcard suffix rule, while always keeping loopback addresses (`localhost,127.0.0.1,::1`).
pub fn normalize_no_proxy_list(raw: &str) -> String {
    const MANDATORY: [&str; 3] = ["localhost", "127.0.0.1", "::1"];
    let mut items: Vec<String> = MANDATORY.iter().map(|s| (*s).to_owned()).collect();
    let mut push_unique = |entry: &str| {
        let token = entry.trim();
        if token.is_empty() || token.contains(char::is_control) {
            return;
        }
        if !items.iter().any(|existing| existing.eq_ignore_ascii_case(token)) {
            items.push(token.to_owned());
        }
    };

    for raw_token in raw.split([',', ';', '\n', ' ']) {
        let token = raw_token.trim();
        if token.is_empty() {
            continue;
        }
        push_unique(token);
        // Windows / Clash often emits `*.corp.example.com`, which curl and Rust reqwest do NOT
        // treat as a domain suffix match; emit `.corp.example.com` alongside it.
        if let Some(dot_suffix) = token.strip_prefix('*')
            && dot_suffix.starts_with('.')
            && dot_suffix.len() > 1
        {
            push_unique(dot_suffix);
        }
    }
    items.join(",")
}

fn ip_is_loopback_or_mapped(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v4) => v4.is_loopback(),
        std::net::IpAddr::V6(v6) => {
            v6.is_loopback() || v6.to_ipv4_mapped().is_some_and(|v4| v4.is_loopback())
        }
    }
}

fn ip_matches_cidr(ip: std::net::IpAddr, cidr: &str) -> bool {
    let Some((net_str, bits_str)) = cidr.split_once('/') else {
        return false;
    };
    let Ok(net_ip) = net_str.parse::<std::net::IpAddr>() else {
        return false;
    };
    let Ok(prefix_len) = bits_str.parse::<u32>() else {
        return false;
    };
    match (ip, net_ip) {
        (std::net::IpAddr::V4(a), std::net::IpAddr::V4(b)) if prefix_len <= 32 => {
            let mask = if prefix_len == 0 {
                0u32
            } else {
                u32::MAX << (32 - prefix_len)
            };
            (u32::from(a) & mask) == (u32::from(b) & mask)
        }
        (std::net::IpAddr::V6(a), std::net::IpAddr::V6(b)) if prefix_len <= 128 => {
            let mask = if prefix_len == 0 {
                0u128
            } else {
                u128::MAX << (128 - prefix_len)
            };
            (u128::from(a) & mask) == (u128::from(b) & mask)
        }
        _ => false,
    }
}

fn strip_rule_host_port(rule: &str) -> &str {
    if let Some(after_open) = rule.strip_prefix('[')
        && let Some((ipv6, _)) = after_open.split_once(']')
    {
        return ipv6;
    }
    if rule.matches(':').count() == 1 {
        rule.split_once(':').map(|(h, _)| h).unwrap_or(rule)
    } else {
        rule
    }
}

/// Returns `true` when `host` should bypass any HTTP/HTTPS proxy according to `no_proxy`.
/// Accepts POSIX (`.example.com`, `example.com`), CIDR (`10.0.0.0/8`, `192.168.0.0/16`,
/// `fc00::/7`), and Windows/Clash (`*.example.com`, `192.168.*`, `<local>`) syntax.
pub fn no_proxy_matches_host(no_proxy: &str, host: &str) -> bool {
    let clean_host = host
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .trim_end_matches('.')
        .to_ascii_lowercase();
    if clean_host.is_empty() {
        return true;
    }
    let parsed_ip = clean_host.parse::<std::net::IpAddr>().ok();
    if clean_host == "localhost"
        || clean_host.ends_with(".localhost")
        || parsed_ip.is_some_and(ip_is_loopback_or_mapped)
    {
        return true;
    }

    for raw_rule in no_proxy.split([',', ';', '\n', ' ']) {
        let rule = raw_rule.trim();
        if rule.is_empty() {
            continue;
        }
        if rule == "*" {
            return true;
        }
        if rule.eq_ignore_ascii_case("<local>") {
            // Single-label intranet hostnames only; never match IPv6 literals lacking dots.
            if parsed_ip.is_none() && !clean_host.contains('.') {
                return true;
            }
            continue;
        }
        if let Some(ip) = parsed_ip
            && rule.contains('/')
            && ip_matches_cidr(ip, rule)
        {
            return true;
        }
        let rule_host = strip_rule_host_port(rule)
            .trim_end_matches('.')
            .to_ascii_lowercase();
        if rule_host.is_empty() {
            continue;
        }
        if let (Some(host_ip), Ok(rule_ip)) = (parsed_ip, rule_host.parse::<std::net::IpAddr>()) {
            if host_ip == rule_ip {
                return true;
            }
            continue;
        }
        // Restrict trailing `*` wildcards (e.g. `192.168.*`, `10.*`) to parsed IPv4 addresses on
        // dot boundaries so `10.*` never matches `10.attacker.com` and `192.168.1*` never matches
        // `192.168.10.1`.
        if let Some(prefix) = rule_host.strip_suffix('*') {
            if let Some(std::net::IpAddr::V4(v4)) = parsed_ip
                && prefix.ends_with('.')
                && v4.to_string().starts_with(prefix)
            {
                return true;
            }
            continue;
        }
        let suffix = rule_host
            .strip_prefix("*.")
            .or_else(|| rule_host.strip_prefix('.'));
        if let Some(domain) = suffix {
            if parsed_ip.is_none()
                && !domain.is_empty()
                && (clean_host == domain
                    || (clean_host.len() > domain.len()
                        && clean_host.ends_with(domain)
                        && clean_host.as_bytes()[clean_host.len() - domain.len() - 1] == b'.'))
            {
                return true;
            }
        } else if parsed_ip.is_none()
            && (clean_host == rule_host
                || (clean_host.len() > rule_host.len()
                    && clean_host.ends_with(&rule_host)
                    && clean_host.as_bytes()[clean_host.len() - rule_host.len() - 1] == b'.'))
        {
            return true;
        }
    }
    false
}

fn parse_windows_proxy_server_value(raw: &str) -> Option<String> {
    // Windows ProxyServer may be `127.0.0.1:7897` or `http=127.0.0.1:7897;https=127.0.0.1:7897`.
    if raw.contains('=') {
        let mut fallback = None;
        for entry in raw.split(';') {
            if let Some((proto, addr)) = entry.split_once('=') {
                let addr = addr.trim();
                if addr.is_empty() {
                    continue;
                }
                if proto.trim().eq_ignore_ascii_case("https") {
                    return normalize_detected_proxy_url(addr);
                }
                if proto.trim().eq_ignore_ascii_case("http") {
                    fallback = normalize_detected_proxy_url(addr);
                } else if fallback.is_none() && proto.trim().eq_ignore_ascii_case("socks") {
                    fallback = Some(if addr.contains("://") {
                        addr.to_owned()
                    } else {
                        format!("socks5://{addr}")
                    });
                }
            }
        }
        fallback
    } else {
        normalize_detected_proxy_url(raw)
    }
}

#[cfg(test)]
fn parse_windows_reg_proxy(output: &str) -> Option<String> {
    parse_windows_reg_proxy_settings(output).0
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
        out.push(home.join(".kimi-code").join("bin").join(&exe));
        out.push(home.join(".kimi-code").join("bin").join(&cmd));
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

/// Extracts the uppercase ASCII drive letter (e.g. `'C'`) from a Windows drive path such as
/// `C:\Users`, `d:/work`, or `E:`.
pub fn windows_drive_letter(path: &str) -> Option<char> {
    let bytes = path.trim().as_bytes();
    if bytes.len() >= 2
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes.len() == 2 || matches!(bytes[2], b'\\' | b'/'))
    {
        Some((bytes[0] as char).to_ascii_uppercase())
    } else {
        None
    }
}

/// Normalizes a bare Windows drive specifier like `D:` or `d:` into its root directory `D:\`
/// so `PathBuf::from` resolves to the volume root rather than a per-drive current directory.
pub fn normalize_windows_drive_root(path: &str) -> Option<String> {
    let trimmed = path.trim();
    let bytes = trimmed.as_bytes();
    if bytes.len() == 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        Some(format!("{}:\\", (bytes[0] as char).to_ascii_uppercase()))
    } else {
        None
    }
}

/// Lists mounted local Windows drive roots (e.g. `["C:\\", "D:\\", "E:\\"]`).
/// Returns an empty list on non-Windows hosts. Run off the UI thread because probing
/// drives touches the filesystem.
pub fn list_windows_drives() -> Vec<String> {
    #[cfg(windows)]
    {
        let mut drives = Vec::new();
        for letter in b'A'..=b'Z' {
            let root = format!("{}:\\", letter as char);
            // `read_dir` confirms the volume is mounted and readable (skipping empty optical/card slots).
            if std::fs::read_dir(&root).is_ok() {
                drives.push(root);
            }
        }
        drives
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

/// Configures a synchronous `std::process::Command` so it never flashes a Windows console window.
pub fn configure_hidden_command(cmd: &mut std::process::Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    #[cfg(not(windows))]
    {
        let _ = cmd;
    }
}

/// Strips Windows verbatim extended-length prefixes (`\\?\`, `\\?\UNC\`, case-insensitive)
/// so Shell, Clipboard, and path comparison APIs receive standard paths (`C:\...` or `\\server\...`).
pub fn strip_windows_verbatim_str(raw: &str) -> std::borrow::Cow<'_, str> {
    if raw
        .get(..8)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(r"\\?\UNC\"))
    {
        return std::borrow::Cow::Owned(format!(r"\\{}", &raw[8..]));
    }
    if let Some(rest) = raw.strip_prefix(r"\\?\") {
        return std::borrow::Cow::Borrowed(rest);
    }
    std::borrow::Cow::Borrowed(raw)
}

/// Strips Windows verbatim extended-length prefixes (`\\?\`, `\\?\UNC\`, case-insensitive) from a `Path`.
pub fn strip_windows_verbatim(path: &Path) -> PathBuf {
    let Some(raw) = path.to_str() else {
        return path.to_path_buf();
    };
    match strip_windows_verbatim_str(raw) {
        std::borrow::Cow::Borrowed(s) => PathBuf::from(s),
        std::borrow::Cow::Owned(s) => PathBuf::from(s),
    }
}

/// Parses a Windows WSL UNC path (`\\wsl.localhost\<distro>\...`, `\\wsl$\<distro>\...`, or
/// canonicalized `\\?\UNC\wsl.localhost\<distro>\...`, case-insensitive) into `(distro, posix_path)`.
pub fn parse_wsl_unc_path(path: &Path) -> Option<(String, String)> {
    let raw = path.to_string_lossy();
    let normalized = strip_windows_verbatim_str(&raw);
    let after_host = if normalized
        .get(..16)
        .is_some_and(|p| p.eq_ignore_ascii_case(r"\\wsl.localhost\"))
    {
        &normalized[16..]
    } else if normalized
        .get(..7)
        .is_some_and(|p| p.eq_ignore_ascii_case(r"\\wsl$\"))
    {
        &normalized[7..]
    } else {
        return None;
    };
    let (distro, tail) = match after_host.find(['\\', '/']) {
        Some(idx) => (&after_host[..idx], &after_host[idx + 1..]),
        None => (after_host, ""),
    };
    if distro.is_empty() {
        return None;
    }
    let posix = if tail.is_empty() {
        "/".to_owned()
    } else {
        format!("/{}", tail.replace('\\', "/"))
    };
    Some((distro.to_owned(), posix))
}

/// Joins a relative subpath onto an environment-native base path using the appropriate separator.
pub fn join_env_path(base: &str, relative: &str) -> String {
    let rel = relative.trim_start_matches(['/', '\\']);
    if rel.is_empty() {
        return base.to_owned();
    }
    let use_backslash = is_windows_host_path(base);
    let sep = if use_backslash { '\\' } else { '/' };
    let clean_base = base.trim_end_matches(['/', '\\']);
    let clean_rel = if use_backslash {
        rel.replace('/', "\\")
    } else {
        rel.replace('\\', "/")
    };
    format!("{clean_base}{sep}{clean_rel}")
}

/// Infers whether a host-side path points into a WSL UNC share (`\\wsl.localhost\<distro>\...`,
/// `\\wsl$\<distro>\...`, or canonicalized `\\?\UNC\wsl.localhost\<distro>\...`).
pub fn detect_wsl_env_from_host_path(path: &Path) -> ExecutionEnv {
    if let Some((distro, _)) = parse_wsl_unc_path(path) {
        return ExecutionEnv::Wsl { distro };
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
    if let Some((parsed_distro, posix)) = parse_wsl_unc_path(Path::new(host_path))
        && parsed_distro.eq_ignore_ascii_case(distro)
    {
        return posix;
    }
    let normalized = strip_windows_verbatim_str(host_path);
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

#[derive(Debug, Clone)]
struct CachedWslSymlink {
    target: PathBuf,
    /// `Some(true)` = directory, `Some(false)` = non-directory file, `None` = broken/unresolvable.
    is_dir: Option<bool>,
    expires_at: std::time::Instant,
}

const WSL_SYMLINK_POSITIVE_TTL: std::time::Duration = std::time::Duration::from_secs(10);
const WSL_SYMLINK_NEGATIVE_TTL: std::time::Duration = std::time::Duration::from_secs(3);
const WSL_SYMLINK_BATCH_MAX_PATHS: usize = 64;
const WSL_SYMLINK_BATCH_MAX_BYTES: usize = 8 * 1024;

static WSL_SYMLINK_CACHE: OnceLock<
    std::sync::Mutex<std::collections::HashMap<PathBuf, CachedWslSymlink>>,
> = OnceLock::new();

fn wsl_symlink_cache()
-> &'static std::sync::Mutex<std::collections::HashMap<PathBuf, CachedWslSymlink>> {
    WSL_SYMLINK_CACHE.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

/// Resolves a host-OS path that points to a Linux symlink over Windows' WSL 9P share
/// (`\\wsl.localhost\<distro>\...` or `\\?\UNC\wsl.localhost\<distro>\...`).
///
/// Fast-paths immediately via TTL cache or when `std::fs::metadata(path)` succeeds,
/// so normal files and previously resolved symlinks pay zero subprocess overhead.
pub fn resolve_wsl_symlink_host_path(path: &Path) -> PathBuf {
    let now = std::time::Instant::now();
    if let Ok(cache) = wsl_symlink_cache().lock()
        && let Some(hit) = cache.get(path)
        && hit.expires_at > now
    {
        return hit.target.clone();
    }
    if std::fs::metadata(path).is_ok() {
        return path.to_path_buf();
    }
    if parse_wsl_unc_path(path).is_none() {
        return path.to_path_buf();
    }
    let batch = resolve_wsl_symlinks_batch_meta(&[path.to_path_buf()]);
    batch
        .get(path)
        .map(|(resolved, _)| resolved.clone())
        .unwrap_or_else(|| path.to_path_buf())
}

/// Resolves multiple WSL symlink host paths in chunked, NUL-delimited `wsl.exe` invocations per
/// distro and caches results with short TTLs. Returns `(resolved_host_path, Option<is_dir>)` so
/// directory tree callers do not need a redundant `fs::metadata` call per symlink.
pub fn resolve_wsl_symlinks_batch_meta(
    paths: &[PathBuf],
) -> std::collections::HashMap<PathBuf, (PathBuf, Option<bool>)> {
    let now = std::time::Instant::now();
    let mut out = std::collections::HashMap::with_capacity(paths.len());
    let mut by_distro: std::collections::HashMap<String, Vec<(PathBuf, String)>> =
        std::collections::HashMap::new();

    let mut uncached = Vec::new();
    {
        let cache = wsl_symlink_cache().lock().ok();
        for p in paths {
            if let Some(hit) = cache.as_ref().and_then(|c| c.get(p))
                && hit.expires_at > now
            {
                out.insert(p.clone(), (hit.target.clone(), hit.is_dir));
            } else {
                uncached.push(p);
            }
        }
    }

    // Perform blocking filesystem metadata probes outside the global cache mutex.
    for p in uncached {
        if let Ok(meta) = std::fs::metadata(p) {
            out.insert(p.clone(), (p.clone(), Some(meta.is_dir())));
            continue;
        }
        if let Some((distro, posix)) = parse_wsl_unc_path(p) {
            by_distro.entry(distro).or_default().push((p.clone(), posix));
        } else {
            out.insert(p.clone(), (p.clone(), None));
        }
    }

    for (distro, items) in by_distro {
        let mut cacheable: Vec<(PathBuf, CachedWslSymlink)> = Vec::new();
        let mut cursor = 0usize;
        while cursor < items.len() {
            let start = cursor;
            let mut arg_bytes = 0usize;
            while cursor < items.len() && (cursor - start) < WSL_SYMLINK_BATCH_MAX_PATHS {
                let next_len = items[cursor].1.len() + 1;
                if cursor > start && arg_bytes + next_len > WSL_SYMLINK_BATCH_MAX_BYTES {
                    break;
                }
                arg_bytes += next_len;
                cursor += 1;
            }
            let chunk = &items[start..cursor];

            // NUL-delimited output handles arbitrary POSIX filenames including embedded newlines.
            let mut cmd = std::process::Command::new("wsl.exe");
            cmd.arg("-d")
                .arg(&distro)
                .arg("--exec")
                .arg("sh")
                .arg("-c")
                .arg(r#"for p in "$@"; do t=$(readlink -f -- "$p" 2>/dev/null || true); printf '%s\0' "$t"; done"#)
                .arg("_");
            for (_, posix) in chunk {
                cmd.arg(posix);
            }
            cmd.stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null());
            configure_hidden_command(&mut cmd);

            let resolved_entries: Vec<String> = match cmd.output() {
                Ok(res) if res.status.success() => res
                    .stdout
                    .split(|&b| b == 0)
                    .take(chunk.len())
                    .map(|slice| String::from_utf8_lossy(slice).into_owned())
                    .collect(),
                _ => Vec::new(),
            };

            let batch_now = std::time::Instant::now();
            for (idx, (orig, _)) in chunk.iter().enumerate() {
                let resolved = resolved_entries
                    .get(idx)
                    .filter(|s| !s.is_empty())
                    .map(|s| map_wsl_to_host_path(&distro, s, cfg!(windows)));
                let (mapped, is_dir) = match resolved {
                    Some(target) => match std::fs::metadata(&target) {
                        Ok(meta) => {
                            let dir_flag = Some(meta.is_dir());
                            cacheable.push((
                                orig.clone(),
                                CachedWslSymlink {
                                    target: target.clone(),
                                    is_dir: dir_flag,
                                    expires_at: batch_now + WSL_SYMLINK_POSITIVE_TTL,
                                },
                            ));
                            (target, dir_flag)
                        }
                        Err(_) => {
                            cacheable.push((
                                orig.clone(),
                                CachedWslSymlink {
                                    target: target.clone(),
                                    is_dir: None,
                                    expires_at: batch_now + WSL_SYMLINK_NEGATIVE_TTL,
                                },
                            ));
                            (target, None)
                        }
                    },
                    None => {
                        cacheable.push((
                            orig.clone(),
                            CachedWslSymlink {
                                target: orig.clone(),
                                is_dir: None,
                                expires_at: batch_now + WSL_SYMLINK_NEGATIVE_TTL,
                            },
                        ));
                        (orig.clone(), None)
                    }
                };
                out.insert(orig.clone(), (mapped, is_dir));
            }
        }

        if !cacheable.is_empty()
            && let Ok(mut cache) = wsl_symlink_cache().lock()
        {
            if cache.len() > 4_096 {
                let prune_now = std::time::Instant::now();
                cache.retain(|_, v| v.expires_at > prune_now);
                if cache.len() > 4_096 {
                    cache.clear();
                }
            }
            for (orig, entry) in cacheable {
                cache.insert(orig, entry);
            }
        }
    }

    out
}

/// Resolves multiple WSL symlink host paths in a single batched `wsl.exe` invocation per distro
/// and caches every result in memory, avoiding N × subprocess latency when expanding symlinked
/// directories over Windows 9P.
pub fn resolve_wsl_symlinks_batch(
    paths: &[PathBuf],
) -> std::collections::HashMap<PathBuf, PathBuf> {
    resolve_wsl_symlinks_batch_meta(paths)
        .into_iter()
        .map(|(k, (v, _))| (k, v))
        .collect()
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

const RESOLVED_BIN_MARKER: &str = "__AIO_BIN__=";

fn shell_single_quote(input: &str) -> String {
    format!("'{}'", input.replace('\'', "'\\''"))
}

/// Builds a POSIX lookup script that emits a sentinel-prefixed executable path so
/// unrelated login-shell stdout (conda init, nvm, MOTD, zprofile notices) can never
/// be mistaken for a resolved binary path.
fn posix_resolve_binary_script(bin_name: &str) -> String {
    let quoted = shell_single_quote(bin_name);
    format!(
        concat!(
            "__aio_found=$(command -v {bin} 2>/dev/null || true); ",
            "case \"$__aio_found\" in ",
            "/*) [ -x \"$__aio_found\" ] && [ -f \"$__aio_found\" ] || __aio_found=\"\" ;; ",
            "*) __aio_found=\"\" ;; ",
            "esac; ",
            "if [ -z \"$__aio_found\" ]; then ",
            "for p in ",
            "\"$HOME/.local/bin/\"{bin} ",
            "\"$HOME/.kimi-code/bin/\"{bin} ",
            "\"$HOME/.codex/packages/standalone/current/bin/\"{bin} ",
            "\"$HOME/.npm-global/bin/\"{bin} ",
            "\"/opt/homebrew/bin/\"{bin} ",
            "\"/opt/homebrew/sbin/\"{bin} ",
            "\"/usr/local/bin/\"{bin}; ",
            "do if [ -x \"$p\" ] && [ -f \"$p\" ]; then __aio_found=\"$p\"; break; fi; done; ",
            "fi; ",
            "[ -n \"$__aio_found\" ] && printf '{marker}%s\\n' \"$__aio_found\""
        ),
        bin = quoted,
        marker = RESOLVED_BIN_MARKER,
    )
}

/// Extracts the sentinel-marked absolute binary path emitted by [`posix_resolve_binary_script`],
/// ignoring any login-shell banner lines printed before or after it.
fn parse_posix_resolved_binary(stdout: &str) -> Option<String> {
    stdout.lines().rev().find_map(|line| {
        let path = line.trim().strip_prefix(RESOLVED_BIN_MARKER)?.trim();
        (path.starts_with('/') && path.len() > 1).then(|| path.to_owned())
    })
}

/// Selects a POSIX-compatible login shell on macOS so `resolve_binary` never fails on
/// non-POSIX user shells (`fish`, `nu`, `tcsh`) while preserving `~/.zprofile` / `~/.bash_profile`.
fn macos_posix_login_shell(shell_env: Option<&str>) -> String {
    if let Some(raw) = shell_env.map(str::trim).filter(|s| !s.is_empty())
        && let Some(name) = Path::new(raw).file_name().and_then(|n| n.to_str())
        && matches!(name, "zsh" | "bash" | "sh")
    {
        return raw.to_owned();
    }
    "/bin/zsh".to_owned()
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

        let kimi =
            windows_known_binary_candidates("kimi", Some(local), Some(roaming), Some(home));
        assert!(
            kimi.iter()
                .any(|p| p.ends_with(Path::new(".kimi-code").join("bin").join("kimi.exe")))
        );
        assert!(posix_resolve_binary_script("kimi").contains("$HOME/.kimi-code/bin/"));
    }

    #[test]
    fn parse_posix_resolved_binary_ignores_login_shell_noise() {
        let noisy_missing = "(base) conda initialized\nWelcome to zsh\n";
        assert_eq!(parse_posix_resolved_binary(noisy_missing), None);

        let noisy_found = "Restored session: Mon Jan 1\n__AIO_BIN__=/Users/u/.local/bin/agy\n";
        assert_eq!(
            parse_posix_resolved_binary(noisy_found).as_deref(),
            Some("/Users/u/.local/bin/agy")
        );

        let alias_or_relative = "__AIO_BIN__=alias agy='echo hi'\n__AIO_BIN__=agy\n";
        assert_eq!(parse_posix_resolved_binary(alias_or_relative), None);
    }

    #[test]
    fn macos_posix_login_shell_falls_back_for_non_posix_shells() {
        assert_eq!(macos_posix_login_shell(Some("/bin/zsh")), "/bin/zsh");
        assert_eq!(
            macos_posix_login_shell(Some("/opt/homebrew/bin/bash")),
            "/opt/homebrew/bin/bash"
        );
        assert_eq!(
            macos_posix_login_shell(Some("/opt/homebrew/bin/fish")),
            "/bin/zsh"
        );
        assert_eq!(macos_posix_login_shell(Some("/usr/local/bin/nu")), "/bin/zsh");
        assert_eq!(macos_posix_login_shell(None), "/bin/zsh");
    }

    #[test]
    fn merge_wslenv_strips_combined_and_translation_flags_and_enforces_unidirectional_on_windows() {
        assert_eq!(
            merge_wslenv(
                "WT_SESSION:foo/wp:DB_PASS/p:API_KEY/l:HTTP_PROXY/u",
                &["FOO", "DB_PASS", "API_KEY", "HTTP_PROXY"],
                true
            ),
            "WT_SESSION:FOO/u:DB_PASS/u:API_KEY/u:HTTP_PROXY/u"
        );
        assert_eq!(
            merge_wslenv(
                "WT_SESSION:HTTP_PROXY/wp",
                &["HTTP_PROXY", "HTTPS_PROXY", "HTTPS_PROXY"],
                false
            ),
            "WT_SESSION:HTTP_PROXY:HTTPS_PROXY"
        );
    }

    #[tokio::test]
    async fn exec_with_env_bounded_caps_memory_without_sigpipe_and_propagates_env() {
        if cfg!(windows) {
            return;
        }
        let mut overlay = EnvOverlay::default();
        overlay.set.push(("AIO_TEST_TOKEN".into(), "tok-xyz".into()));
        let out = ExecutionEnv::Local
            .exec_with_env_bounded(
                "sh",
                &[
                    "-c",
                    "printf '%s:' \"$AIO_TEST_TOKEN\"; head -c 32768 /dev/zero | tr '\\0' 'A'",
                ],
                None,
                &overlay,
                128,
                64,
                std::time::Duration::from_secs(5),
            )
            .await
            .unwrap();
        assert!(out.success(), "stderr={}", out.stderr);
        assert!(out.stdout_truncated);
        assert_eq!(out.stdout.len(), 128);
        assert!(out.stdout.starts_with("tok-xyz:AAAA"));
    }

    #[test]
    fn parse_windows_reg_proxy_handles_enabled_disabled_and_protocol_map() {
        let disabled = "\
    ProxyEnable    REG_DWORD    0x0
    ProxyServer    REG_SZ       127.0.0.1:7897
";
        assert_eq!(parse_windows_reg_proxy(disabled), None);

        let unified = "\
    ProxyEnable    REG_DWORD    0x1
    ProxyServer    REG_SZ       127.0.0.1:7897
";
        assert_eq!(
            parse_windows_reg_proxy(unified).as_deref(),
            Some("http://127.0.0.1:7897")
        );

        let per_proto = "\
    ProxyEnable    REG_DWORD    0x1
    ProxyServer    REG_SZ       http=127.0.0.1:8080;https=127.0.0.1:7897
";
        assert_eq!(
            parse_windows_reg_proxy(per_proto).as_deref(),
            Some("http://127.0.0.1:7897")
        );
    }

    #[test]
    fn windows_drive_helpers_parse_and_normalize_drive_paths() {
        assert_eq!(windows_drive_letter(r"C:\Users\demo"), Some('C'));
        assert_eq!(windows_drive_letter("d:/work"), Some('D'));
        assert_eq!(windows_drive_letter("e:"), Some('E'));
        assert_eq!(windows_drive_letter("/home/user"), None);
        assert_eq!(windows_drive_letter(r"\\wsl.localhost\Ubuntu"), None);

        assert_eq!(
            normalize_windows_drive_root("d:").as_deref(),
            Some(r"D:\")
        );
        assert_eq!(normalize_windows_drive_root(r"D:\"), None);
        assert_eq!(normalize_windows_drive_root("/home"), None);
    }

    #[test]
    fn no_proxy_normalization_and_matching_handles_wildcards_cidr_ipv6_and_os_parsers() {
        let disabled = "\
    ProxyEnable    REG_DWORD    0x0
    ProxyServer    REG_SZ       127.0.0.1:7897
    ProxyOverride  REG_SZ       *.corp.example.com;192.168.*;<local>
";
        assert_eq!(parse_windows_reg_proxy_settings(disabled), (None, None));

        let enabled = "\
    ProxyEnable    REG_DWORD    0x1
    ProxyServer    REG_SZ       http=127.0.0.1:8080; https=127.0.0.1:7897
    ProxyOverride  REG_SZ       *.corp.example.com;192.168.*;10.0.0.0/8;[fd00::1]:8080;<local>
";
        let (proxy, raw_opt) = parse_windows_reg_proxy_settings(enabled);
        assert_eq!(proxy.as_deref(), Some("http://127.0.0.1:7897"));
        let raw = raw_opt.expect("override");
        let norm = normalize_no_proxy_list(&raw);
        assert!(norm.contains("localhost,127.0.0.1,::1"));
        assert!(norm.contains("*.corp.example.com"));
        assert!(norm.contains(",.corp.example.com"));

        assert!(no_proxy_matches_host(
            &raw,
            "mcp-http.prod.corp.example.com"
        ));
        assert!(no_proxy_matches_host(&raw, "corp.example.com"));
        assert!(!no_proxy_matches_host(&raw, "evil-corp.example.com"));
        assert!(no_proxy_matches_host(&raw, "192.168.1.248"));
        assert!(!no_proxy_matches_host(&raw, "192.168.evil.com"));
        assert!(no_proxy_matches_host(&raw, "10.42.1.130"));
        assert!(no_proxy_matches_host(&raw, "fd00::1"));
        assert!(no_proxy_matches_host(&raw, "intranet"));
        // Public IPv6 and lookalike 127.* domains must NOT bypass proxy!
        assert!(!no_proxy_matches_host(&raw, "2606:4700:4700::1111"));
        assert!(!no_proxy_matches_host(&raw, "127.attacker.example"));
        assert!(no_proxy_matches_host(&raw, "::ffff:127.0.0.1"));
        assert!(!no_proxy_matches_host(&raw, "api.openai.com"));

        let scutil = "\
<dictionary> {
  ExceptionsList : <array> {
    0 : *.local
    1 : 169.254/16
    2 : *.corp.example.com
  }
  HTTPEnable : 1
  HTTPPort : 7897
  HTTPProxy : 127.0.0.1
  HTTPSEnable : 1
  HTTPSPort : 7897
  HTTPSProxy : 127.0.0.1
}
";
        let (mac_proxy, mac_no_proxy) = parse_macos_scutil_proxy(scutil);
        assert_eq!(mac_proxy.as_deref(), Some("http://127.0.0.1:7897"));
        assert_eq!(
            mac_no_proxy.as_deref(),
            Some("*.local,169.254/16,*.corp.example.com")
        );
    }

    #[test]
    fn wsl_posix_env_trampoline_preserves_case_pairs_and_keeps_secrets_out_of_script() {
        let mut overlay = EnvOverlay::default();
        overlay.remove.push("HTTP_PROXY".into());
        overlay.remove.push("http_proxy".into());
        overlay
            .set
            .push(("NO_PROXY".into(), "localhost,.corp.example.com".into()));
        overlay
            .set
            .push(("no_proxy".into(), "localhost,.corp.example.com".into()));
        overlay
            .set
            .push(("AIO_MCP_TOKEN_1_0".into(), "super-secret-oauth-jwt".into()));

        assert!(needs_wsl_posix_env_trampoline(&overlay));
        let (script, carriers) = build_wsl_posix_env_trampoline(&overlay).expect("trampoline");
        assert!(script.contains("unset HTTP_PROXY; unset http_proxy;"));
        assert!(script.contains("export NO_PROXY=\"$AIO_WSL_ENV_0\"; unset AIO_WSL_ENV_0;"));
        assert!(script.contains("export no_proxy=\"$AIO_WSL_ENV_1\"; unset AIO_WSL_ENV_1;"));
        assert!(script.contains("export AIO_MCP_TOKEN_1_0=\"$AIO_WSL_ENV_2\"; unset AIO_WSL_ENV_2;"));
        assert!(script.ends_with("exec \"$@\""));
        assert!(!script.contains("super-secret-oauth-jwt"));
        assert_eq!(carriers.len(), 3);
        assert_eq!(carriers[2], ("AIO_WSL_ENV_2".into(), "super-secret-oauth-jwt".into()));

        assert_eq!(
            strip_wslenv_keys("WT_SESSION:NO_PROXY/w:AIO_MCP_TOKEN_1_0", &["no_proxy", "AIO_MCP_TOKEN_1_0"], true),
            "WT_SESSION"
        );

        let mut simple = EnvOverlay::default();
        simple.set.push(("AIO_MCP_TOKEN_0_0".into(), "tok".into()));
        assert!(!needs_wsl_posix_env_trampoline(&simple));
    }

    #[tokio::test]
    async fn file_exists_and_read_file_prefix_handle_large_files_without_error() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("transcript.jsonl");
        let payload = "a".repeat(4096);
        std::fs::write(&file, &payload).unwrap();
        let path_str = file.to_string_lossy().into_owned();

        let env = ExecutionEnv::Local;
        assert!(env.file_exists(&path_str).await);
        assert!(!env.file_exists(&dir.path().to_string_lossy()).await);
        assert!(!env.file_exists(&dir.path().join("missing").to_string_lossy()).await);

        // Unlike `read_file_bytes`, `read_file_prefix` cleanly truncates files larger than max_bytes.
        let prefix = env.read_file_prefix(&path_str, 128).await.unwrap();
        assert_eq!(prefix.len(), 128);
        assert!(env.read_file_bytes(&path_str, 128).await.is_err());

        // Case-insensitive WSL UNC parsing (`\\?\unc\` and `\\WSL$\`).
        assert_eq!(
            parse_wsl_unc_path(Path::new(r"\\?\unc\WSL.LOCALHOST\Ubuntu-24.04\home\dev\a.rs")),
            Some(("Ubuntu-24.04".to_owned(), "/home/dev/a.rs".to_owned()))
        );
        assert_eq!(
            parse_wsl_unc_path(Path::new(r"\\WSL$\Ubuntu\tmp\x")),
            Some(("Ubuntu".to_owned(), "/tmp/x".to_owned()))
        );
    }
}
