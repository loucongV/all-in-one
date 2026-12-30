//! Non-interactive remote command execution over SSH reusing AIO's host profiles and
//! OS-keyring-backed `SSH_ASKPASS` boundary (passwords never appear in argv or prompts).

use std::process::Stdio;
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use tokio::io::AsyncWriteExt;
use tokio::process::Command;
use tokio::time::timeout;

use super::{ASKPASS_ID, Auth, Host};
use crate::ExecutionEnv;
use crate::env::read_bounded_drain;

pub const DEFAULT_REMOTE_STDOUT_BYTES: usize = 256 * 1024;
pub const DEFAULT_REMOTE_STDERR_BYTES: usize = 64 * 1024;

/// Structured classification of common non-interactive OpenSSH connection/auth failures.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SshConnectionErrorKind {
    HostKeyUntrusted,
    AuthFailed,
    ConnectionRefused,
    Timeout,
    Other,
}

/// Classifies OpenSSH stderr output into a user-actionable category and Chinese summary.
pub fn classify_ssh_stderr(stderr: &str, fallback_msg: &str) -> (SshConnectionErrorKind, String) {
    let lower = stderr.to_ascii_lowercase();
    if lower.contains("host key verification failed") {
        return (
            SshConnectionErrorKind::HostKeyUntrusted,
            "主机指纹未信任，请先通过 AIO SSH 终端连接一次并确认指纹".into(),
        );
    }
    if lower.contains("permission denied") || lower.contains("authentication failed") {
        return (
            SshConnectionErrorKind::AuthFailed,
            "SSH 认证失败，请检查保存的密码、私钥或 SSH Agent 状态".into(),
        );
    }
    if lower.contains("connection refused") {
        return (
            SshConnectionErrorKind::ConnectionRefused,
            "目标主机拒绝连接，请检查 SSH 端口与防火墙状态".into(),
        );
    }
    if lower.contains("timed out") || lower.contains("no route to host") {
        return (
            SshConnectionErrorKind::Timeout,
            "连接主机超时或网络不可达".into(),
        );
    }
    let trimmed = stderr.trim();
    if trimmed.is_empty() {
        (SshConnectionErrorKind::Other, fallback_msg.to_owned())
    } else {
        let first_line = trimmed.lines().next().unwrap_or(trimmed);
        (SshConnectionErrorKind::Other, format!("{fallback_msg} · {first_line}"))
    }
}

/// Bounded output returned by [`Host::exec_remote`] and [`Host::exec_remote_with_limits`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteExecOutput {
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub stdout_truncated: bool,
    pub stderr_truncated: bool,
}

impl RemoteExecOutput {
    pub fn success(&self) -> bool {
        self.exit_code == Some(0)
    }
}

impl Host {
    /// Returns whether this host profile has enough non-interactive credentials
    /// (saved password/passphrase, passwordless key, or SSH Agent) to run background SSH commands.
    pub fn supports_noninteractive_auth(&self) -> bool {
        !(self.auth == Auth::Password && self.credential.is_none())
    }

    /// Assembles a non-interactive OpenSSH `Command` (local or via `wsl.exe`) with explicit
    /// `SSH_ASKPASS` / `BatchMode=yes` authentication and `StrictHostKeyChecking=yes`.
    pub(crate) fn build_noninteractive_ssh_command(
        &self,
        connect_timeout_secs: u64,
        remote_command: &str,
    ) -> Result<Command> {
        let invocation = self.connection_options(None)?;
        let mut cmd = match &self.env {
            ExecutionEnv::Local => Command::new("ssh"),
            ExecutionEnv::Wsl { distro } => {
                let mut cmd = Command::new("wsl.exe");
                cmd.args(["-d", distro, "--exec", "ssh"]);
                cmd
            }
        };
        #[cfg(windows)]
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW

        cmd.env_remove(ASKPASS_ID)
            .env_remove("SSH_ASKPASS")
            .env("SSH_ASKPASS_REQUIRE", "never");
        cmd.args(invocation.args);
        if let Some(reference) = invocation.askpass_id {
            let exe = std::env::current_exe().context("无法获取当前程序路径")?;
            cmd.env(ASKPASS_ID, reference)
                .env("SSH_ASKPASS", exe)
                .env("SSH_ASKPASS_REQUIRE", "force");
            // Older OpenSSH (< 8.4, e.g. Win10 built-in OpenSSH) requires DISPLAY to be set
            // alongside SSH_ASKPASS in non-TTY mode.
            if std::env::var_os("DISPLAY").is_none() {
                cmd.env("DISPLAY", "aio:0");
            }
        } else {
            cmd.arg("-oBatchMode=yes");
        }
        cmd.args([
            &format!("-oConnectTimeout={connect_timeout_secs}"),
            "-oStrictHostKeyChecking=yes",
            "-T",
            "--",
            &self.address,
            remote_command,
        ]);
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        Ok(cmd)
    }

    /// Executes a shell command or multi-line script on this SSH host via `sh -s` over stdin
    /// using default output caps (256 KiB stdout / 64 KiB stderr).
    pub async fn exec_remote(
        &self,
        command: &str,
        exec_timeout: Duration,
    ) -> Result<RemoteExecOutput> {
        self.exec_remote_with_limits(
            command,
            exec_timeout,
            10,
            DEFAULT_REMOTE_STDOUT_BYTES,
            DEFAULT_REMOTE_STDERR_BYTES,
            true,
        )
        .await
    }

    /// Low-level remote script execution with explicit output caps and optional OpenSSH exit `255`
    /// classification (shared by MCP `aio_ssh_exec` and `Host::collect_metrics`).
    pub async fn exec_remote_with_limits(
        &self,
        command: &str,
        exec_timeout: Duration,
        connect_timeout_secs: u64,
        max_stdout_bytes: usize,
        max_stderr_bytes: usize,
        classify_transport_errors: bool,
    ) -> Result<RemoteExecOutput> {
        self.validate()?;
        ensure!(!command.trim().is_empty(), "远程执行命令不能为空");
        if !self.supports_noninteractive_auth() {
            bail!("未保存 SSH 登录密码，请先在主机配置中保存密码或改用私钥/SSH Agent");
        }

        let mut cmd = self.build_noninteractive_ssh_command(connect_timeout_secs, "sh -s")?;
        let mut child = cmd.spawn().context("无法启动 SSH 远程执行进程")?;
        let stdin_pipe = child.stdin.take();
        let stdout_pipe = child.stdout.take().context("缺少 SSH 标准输出通道")?;
        let stderr_pipe = child.stderr.take().context("缺少 SSH 错误输出通道")?;

        let mut script = command.to_owned();
        if !script.ends_with('\n') {
            script.push('\n');
        }

        // Drive stdin write + bounded-drain stdout/stderr + child wait together inside `timeout`
        // so cancellation drops all four futures and kills the child cleanly via `kill_on_drop`,
        // while large outputs are drained to EOF without dropping pipes early (no SIGPIPE abort).
        let run = async move {
            let write_stdin = async move {
                if let Some(mut stdin) = stdin_pipe {
                    let _ = stdin.write_all(script.as_bytes()).await;
                    let _ = stdin.shutdown().await;
                    drop(stdin);
                }
            };
            let read_stdout = read_bounded_drain(stdout_pipe, max_stdout_bytes);
            let read_stderr = read_bounded_drain(stderr_pipe, max_stderr_bytes);
            let wait_child = async move { child.wait().await.context("等待 SSH 远程执行进程失败") };
            let ((), (stdout, stdout_truncated), (stderr, stderr_truncated), status_res) =
                tokio::join!(write_stdin, read_stdout, read_stderr, wait_child);
            let status = status_res?;
            Ok::<_, anyhow::Error>(RemoteExecOutput {
                exit_code: status.code(),
                stdout,
                stderr,
                stdout_truncated,
                stderr_truncated,
            })
        };

        let output = timeout(exec_timeout, run)
            .await
            .with_context(|| format!("SSH 远程命令执行超时（{}s）", exec_timeout.as_secs()))??;

        if classify_transport_errors && output.exit_code == Some(255) {
            let (_, msg) = classify_ssh_stderr(&output.stderr, "SSH 连接或传输失败");
            bail!("{msg}");
        }

        Ok(output)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_common_openssh_stderr_failures() {
        let (kind, msg) = classify_ssh_stderr(
            "Host key verification failed.\r\n",
            "SSH 执行失败",
        );
        assert_eq!(kind, SshConnectionErrorKind::HostKeyUntrusted);
        assert!(msg.contains("指纹"));

        let (kind, _) = classify_ssh_stderr(
            "Permission denied (publickey,password).",
            "SSH 执行失败",
        );
        assert_eq!(kind, SshConnectionErrorKind::AuthFailed);

        let (kind, _) = classify_ssh_stderr(
            "ssh: connect to host 10.0.0.1 port 22: Connection refused",
            "SSH 执行失败",
        );
        assert_eq!(kind, SshConnectionErrorKind::ConnectionRefused);

        let (kind, _) = classify_ssh_stderr(
            "ssh: connect to host 10.0.0.1 port 22: Connection timed out",
            "SSH 执行失败",
        );
        assert_eq!(kind, SshConnectionErrorKind::Timeout);
    }

    #[tokio::test]
    async fn exec_remote_rejects_empty_command_and_missing_password_before_spawn() {
        let mut host = Host {
            name: "test-box".into(),
            address: "127.0.0.1".into(),
            port: 22,
            user: "ops".into(),
            auth: Auth::Password,
            credential: None,
            ..Host::default()
        };

        let err_empty = host
            .exec_remote("   \n ", Duration::from_secs(5))
            .await
            .unwrap_err();
        assert!(err_empty.to_string().contains("不能为空"));

        let err_cred = host
            .exec_remote("uname -a", Duration::from_secs(5))
            .await
            .unwrap_err();
        assert!(err_cred.to_string().contains("未保存 SSH 登录密码"));

        // Invalid host profile is rejected cleanly before spawning.
        host.name.clear();
        assert!(host.exec_remote("uname -a", Duration::from_secs(5)).await.is_err());
    }
}
