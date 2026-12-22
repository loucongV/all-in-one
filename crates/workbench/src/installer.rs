//! One-click installation & post-install readiness helpers for supported AI Agent CLIs
//! (`agy` and `codex`) across Windows Local, Linux/macOS Local, and WSL environments.

use std::time::Duration;

use aio_agent::AgentKind;
use aio_platform::ExecutionEnv;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::sync::mpsc;

/// Maximum number of install log lines retained in memory for UI display.
pub const MAX_INSTALL_LOG_LINES: usize = 80;

/// Maximum wall-clock duration for a single CLI installation attempt before aborting.
const INSTALL_TIMEOUT: Duration = Duration::from_secs(300);

/// Describes the official one-click install command and post-install login command for an Agent CLI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentInstallSpec {
    pub kind: AgentKind,
    /// Concise single-line positioning label shown in onboarding / installer rows.
    pub tagline: &'static str,
    /// Human-readable command shown transparently to the user before/during installation.
    pub display_command: String,
    /// Executable invoked inside the target `ExecutionEnv`.
    pub program: String,
    /// Arguments passed to `program`.
    pub args: Vec<String>,
    /// Interactive CLI command used to sign in after installation.
    pub login_command: String,
    /// Official docs/product page URL for manual fallback reference.
    pub docs_url: &'static str,
}

/// Streamed progress events emitted by [`run_agent_install`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentInstallEvent {
    /// A single ANSI-stripped output line from stdout/stderr.
    Log(String),
    /// Terminal event indicating installation finished (either resolved binary path or error).
    Finished(AgentInstallOutcome),
}

/// Result of a one-click Agent installation attempt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentInstallOutcome {
    Installed {
        binary_path: String,
        version: Option<String>,
    },
    Failed {
        error: String,
    },
}

/// Lightweight readiness summary probed across environments on initial startup or onboarding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentQuickProbe {
    pub kind: AgentKind,
    pub installed: bool,
    pub binary_path: Option<String>,
    pub version: Option<String>,
    pub error: Option<String>,
}

/// Builds the official one-click install specification for `kind` in `env`.
pub fn install_spec_for(kind: AgentKind, env: &ExecutionEnv) -> AgentInstallSpec {
    let is_windows_local = matches!(env, ExecutionEnv::Local) && cfg!(windows);
    install_spec_for_platform(kind, is_windows_local)
}

/// Platform-explicit helper so unit tests can verify both Windows and POSIX/WSL commands on any host.
pub fn install_spec_for_platform(kind: AgentKind, is_windows_local: bool) -> AgentInstallSpec {
    match (kind, is_windows_local) {
        (AgentKind::Agy, true) => {
            let ps_cmd = "irm https://antigravity.google/cli/install.ps1 | iex";
            AgentInstallSpec {
                kind,
                tagline: "Google Antigravity CLI · Gemini 系列模型",
                display_command: ps_cmd.to_owned(),
                program: "powershell.exe".to_owned(),
                args: vec![
                    "-NoProfile".to_owned(),
                    "-ExecutionPolicy".to_owned(),
                    "Bypass".to_owned(),
                    "-Command".to_owned(),
                    ps_cmd.to_owned(),
                ],
                login_command: "agy login".to_owned(),
                docs_url: "https://antigravity.google/docs/getting-started",
            }
        }
        (AgentKind::Agy, false) => {
            let sh_cmd = "curl -fsSL https://antigravity.google/cli/install.sh | bash";
            AgentInstallSpec {
                kind,
                tagline: "Google Antigravity CLI · Gemini 系列模型",
                display_command: sh_cmd.to_owned(),
                program: "bash".to_owned(),
                args: vec!["-lc".to_owned(), sh_cmd.to_owned()],
                login_command: "agy login".to_owned(),
                docs_url: "https://antigravity.google/docs/getting-started",
            }
        }
        (AgentKind::Codex, true) => {
            let ps_cmd = "irm https://chatgpt.com/codex/install.ps1 | iex";
            AgentInstallSpec {
                kind,
                tagline: "OpenAI Codex CLI · GPT / o 系列模型",
                display_command: ps_cmd.to_owned(),
                program: "powershell.exe".to_owned(),
                args: vec![
                    "-NoProfile".to_owned(),
                    "-ExecutionPolicy".to_owned(),
                    "Bypass".to_owned(),
                    "-Command".to_owned(),
                    ps_cmd.to_owned(),
                ],
                login_command: "codex login".to_owned(),
                docs_url: "https://chatgpt.com/codex",
            }
        }
        (AgentKind::Codex, false) => {
            let sh_cmd = "curl -fsSL https://chatgpt.com/codex/install.sh | sh";
            AgentInstallSpec {
                kind,
                tagline: "OpenAI Codex CLI · GPT / o 系列模型",
                display_command: sh_cmd.to_owned(),
                program: "bash".to_owned(),
                args: vec!["-lc".to_owned(), sh_cmd.to_owned()],
                login_command: "codex login".to_owned(),
                docs_url: "https://chatgpt.com/codex",
            }
        }
    }
}

/// Builds a shell-safe interactive login command for `kind`, preferring the resolved absolute
/// binary path so login works immediately even before a fresh shell reloads `PATH`.
pub fn format_login_command(
    kind: AgentKind,
    resolved_binary: Option<&str>,
    is_windows_local: bool,
) -> String {
    let Some(bin) = resolved_binary.map(str::trim).filter(|s| !s.is_empty()) else {
        return format!("{} login", kind.id());
    };
    if is_windows_local {
        if bin.contains(' ') {
            format!("& '{}' login", bin.replace('\'', "''"))
        } else {
            format!("{bin} login")
        }
    } else if bin.chars().all(|c| {
        c.is_ascii_alphanumeric() || matches!(c, '/' | '.' | '-' | '_' | '~' | '+')
    }) {
        format!("{bin} login")
    } else {
        format!("'{}' login", bin.replace('\'', "'\\''"))
    }
}

/// Decides whether the first-run onboarding screen should automatically appear.
/// Only shown on a fresh workspace when the user has not completed/skipped onboarding yet
/// AND no supported Agent CLI is detected in the probed environments.
pub fn should_auto_show_onboarding(
    onboarding_completed: bool,
    has_existing_projects: bool,
    any_agent_installed: bool,
) -> bool {
    !onboarding_completed && !has_existing_projects && !any_agent_installed
}

/// Strips ANSI CSI/OSC escape sequences and trailing carriage returns from installer output
/// so streamed progress renders cleanly in the UI log box.
pub fn sanitize_install_log_line(raw: &str) -> String {
    // Handle carriage-return progress updates (e.g. curl progress bar) by keeping the last segment.
    let segment = raw
        .rsplit('\r')
        .find(|s| !s.trim().is_empty())
        .unwrap_or(raw);
    let mut out = String::with_capacity(segment.len());
    let mut chars = segment.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\x1b' {
            match chars.peek().copied() {
                Some('[') => {
                    chars.next();
                    for c in chars.by_ref() {
                        if ('@'..='~').contains(&c) {
                            break;
                        }
                    }
                }
                Some(']') => {
                    chars.next();
                    while let Some(c) = chars.next() {
                        if c == '\x07' {
                            break;
                        }
                        if c == '\x1b' && chars.peek() == Some(&'\\') {
                            chars.next();
                            break;
                        }
                    }
                }
                _ => {}
            }
            continue;
        }
        if !ch.is_control() || ch == '\t' {
            out.push(ch);
        }
    }
    out.trim_end().to_owned()
}

/// Appends a sanitized line to a bounded ring-like log buffer, collapsing empty lines.
pub fn push_install_log_line(logs: &mut Vec<String>, raw: &str) {
    let cleaned = sanitize_install_log_line(raw);
    if cleaned.is_empty() {
        return;
    }
    if logs.len() >= MAX_INSTALL_LOG_LINES {
        let excess = logs.len() + 1 - MAX_INSTALL_LOG_LINES;
        logs.drain(0..excess);
    }
    logs.push(cleaned);
}

/// Probes whether `kind` is installed inside `env` without launching long-lived agent protocols.
pub async fn quick_probe_agent(kind: AgentKind, env: &ExecutionEnv) -> AgentQuickProbe {
    let bin_res = tokio::time::timeout(Duration::from_secs(8), env.resolve_binary(kind.id())).await;
    let binary = match bin_res {
        Ok(Ok(path)) => path,
        Ok(Err(err)) => {
            return AgentQuickProbe {
                kind,
                installed: false,
                binary_path: None,
                version: None,
                error: Some(err.to_string()),
            };
        }
        Err(_) => {
            return AgentQuickProbe {
                kind,
                installed: false,
                binary_path: None,
                version: None,
                error: Some("环境探测超时".to_owned()),
            };
        }
    };

    let version = tokio::time::timeout(
        Duration::from_secs(6),
        env.exec(&binary, &["--version"], None),
    )
    .await
    .ok()
    .and_then(|res| res.ok())
    .filter(|out| out.success())
    .and_then(|out| out.stdout.split_whitespace().last().map(str::to_owned));

    AgentQuickProbe {
        kind,
        installed: true,
        binary_path: Some(binary),
        version,
        error: None,
    }
}

/// Executes the official installer for `kind` in `env`, streaming stdout/stderr lines over `tx`
/// and verifying the installed binary path upon exit.
pub async fn run_agent_install(
    kind: AgentKind,
    env: ExecutionEnv,
    tx: mpsc::UnboundedSender<AgentInstallEvent>,
) {
    let spec = install_spec_for(kind, &env);
    let _ = tx.send(AgentInstallEvent::Log(format!("$ {}", spec.display_command)));

    let arg_refs: Vec<&str> = spec.args.iter().map(String::as_str).collect();
    let mut handle = match env.spawn_piped(&spec.program, &arg_refs, None) {
        Ok(h) => h,
        Err(err) => {
            let _ = tx.send(AgentInstallEvent::Finished(AgentInstallOutcome::Failed {
                error: format!("无法启动安装脚本：{err}"),
            }));
            return;
        }
    };

    let stdout_task = handle.child.stdout.take().map(|stdout| {
        let tx_out = tx.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(stdout).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let cleaned = sanitize_install_log_line(&line);
                if !cleaned.is_empty() {
                    let _ = tx_out.send(AgentInstallEvent::Log(cleaned));
                }
            }
        })
    });

    let stderr_task = handle.child.stderr.take().map(|stderr| {
        let tx_err = tx.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(stderr).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let cleaned = sanitize_install_log_line(&line);
                if !cleaned.is_empty() {
                    let _ = tx_err.send(AgentInstallEvent::Log(cleaned));
                }
            }
        })
    });

    let wait_res = tokio::time::timeout(INSTALL_TIMEOUT, handle.child.wait()).await;

    if let Some(t) = stdout_task {
        let _ = t.await;
    }
    if let Some(t) = stderr_task {
        let _ = t.await;
    }

    let status = match wait_res {
        Ok(Ok(status)) => status,
        Ok(Err(err)) => {
            let _ = tx.send(AgentInstallEvent::Finished(AgentInstallOutcome::Failed {
                error: format!("安装进程异常中断：{err}"),
            }));
            return;
        }
        Err(_) => {
            let _ = handle.child.kill().await;
            let _ = handle.child.wait().await;
            let _ = tx.send(AgentInstallEvent::Finished(AgentInstallOutcome::Failed {
                error: "安装超时（超过 5 分钟），请检查网络连接或代理配置后重试".to_owned(),
            }));
            return;
        }
    };

    if !status.success() {
        let code = status
            .code()
            .map(|c| format!("退出码 {c}"))
            .unwrap_or_else(|| "进程被中止".to_owned());
        let _ = tx.send(AgentInstallEvent::Finished(AgentInstallOutcome::Failed {
            error: format!("安装脚本执行失败（{code}），请查看上方日志或检查网络/代理"),
        }));
        return;
    }

    let _ = tx.send(AgentInstallEvent::Log(format!(
        "安装脚本已完成，正在验证 {} 可执行文件…",
        kind.id()
    )));

    let probe = quick_probe_agent(kind, &env).await;
    if probe.installed
        && let Some(binary_path) = probe.binary_path
    {
        let _ = tx.send(AgentInstallEvent::Finished(
            AgentInstallOutcome::Installed {
                binary_path,
                version: probe.version,
            },
        ));
    } else {
        let _ = tx.send(AgentInstallEvent::Finished(AgentInstallOutcome::Failed {
            error: format!(
                "安装脚本已返回成功，但暂未在 {} 中自动定位到 '{}'；可点击「重新检测」或在「设置 → 智能体」中手动选择路径",
                env.label(),
                kind.id()
            ),
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn install_specs_match_official_commands_per_platform() {
        let agy_win = install_spec_for_platform(AgentKind::Agy, true);
        assert_eq!(agy_win.program, "powershell.exe");
        assert!(agy_win.display_command.contains("antigravity.google/cli/install.ps1"));
        assert_eq!(agy_win.login_command, "agy login");

        let agy_posix = install_spec_for_platform(AgentKind::Agy, false);
        assert_eq!(agy_posix.program, "bash");
        assert!(agy_posix.display_command.contains("antigravity.google/cli/install.sh"));

        let codex_win = install_spec_for_platform(AgentKind::Codex, true);
        assert_eq!(codex_win.program, "powershell.exe");
        assert!(codex_win.display_command.contains("chatgpt.com/codex/install.ps1"));
        assert_eq!(codex_win.login_command, "codex login");

        let codex_posix = install_spec_for_platform(AgentKind::Codex, false);
        assert_eq!(codex_posix.program, "bash");
        assert!(codex_posix.display_command.contains("chatgpt.com/codex/install.sh"));
    }

    #[test]
    fn sanitize_install_log_strips_ansi_and_progress_overwrites() {
        assert_eq!(
            sanitize_install_log_line("\x1b[32m✓ Installed agy\x1b[0m\n"),
            "✓ Installed agy"
        );
        assert_eq!(
            sanitize_install_log_line("Downloading 10%\rDownloading 100%"),
            "Downloading 100%"
        );
    }

    #[test]
    fn onboarding_trigger_only_fires_for_fresh_uninstalled_users() {
        assert!(should_auto_show_onboarding(false, false, false));
        assert!(!should_auto_show_onboarding(true, false, false));
        assert!(!should_auto_show_onboarding(false, true, false));
        assert!(!should_auto_show_onboarding(false, false, true));
    }

    #[test]
    fn format_login_command_quotes_paths_with_spaces_safely() {
        assert_eq!(
            format_login_command(
                AgentKind::Agy,
                Some(r"C:\Program Files\agy\agy.exe"),
                true
            ),
            r"& 'C:\Program Files\agy\agy.exe' login"
        );
        assert_eq!(
            format_login_command(AgentKind::Codex, Some("/home/u/.local/bin/codex"), false),
            "/home/u/.local/bin/codex login"
        );
        assert_eq!(
            format_login_command(AgentKind::Agy, None, false),
            "agy login"
        );
    }
}
