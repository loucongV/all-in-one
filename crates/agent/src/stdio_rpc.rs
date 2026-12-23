//! Shared stdio child-process transport for line-delimited JSON-RPC Agent adapters
//! (Agy ACP, Codex app-server, and future stdio-based Agents).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use aio_platform::ExecutionEnv;
use anyhow::{Context, Result, anyhow};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::process::{Child, ChildStdout};
use tokio::sync::{Mutex, Notify, mpsc};

const STDERR_TAIL_MAX_BYTES: usize = 4096;
const SHUTDOWN_GRACE_PERIOD: Duration = Duration::from_secs(2);

/// Owns a stdio-connected Agent child process along with its background stdin writer
/// and bounded 4KB stderr diagnostic tail.
pub struct StdioProcess {
    stdin_tx: mpsc::UnboundedSender<String>,
    close_stdin: Arc<Notify>,
    shutdown_requested: Arc<AtomicBool>,
    stderr_tail: Arc<Mutex<String>>,
    child: Mutex<Option<Child>>,
}

impl StdioProcess {
    /// Spawns the child process inside `env` and starts background stdin writer and
    /// rolling stderr collector tasks. Returns the transport handle plus the stdout line stream.
    pub fn spawn(
        env: &ExecutionEnv,
        binary: &str,
        args: &[&str],
        cwd: &str,
    ) -> Result<(Arc<Self>, Lines<BufReader<ChildStdout>>)> {
        Self::spawn_with_env(env, binary, args, cwd, &[])
    }

    /// Same as [`Self::spawn`] with optional per-process environment variables.
    pub fn spawn_with_env(
        env: &ExecutionEnv,
        binary: &str,
        args: &[&str],
        cwd: &str,
        extra_env: &[(&str, &str)],
    ) -> Result<(Arc<Self>, Lines<BufReader<ChildStdout>>)> {
        let mut child = env.spawn_stdio_with_env(binary, args, cwd, extra_env)?.child;
        let stdin = child.stdin.take().context("agent child missing stdin")?;
        let stdout = child.stdout.take().context("agent child missing stdout")?;
        let stderr = child.stderr.take().context("agent child missing stderr")?;

        let (stdin_tx, mut stdin_rx) = mpsc::unbounded_channel::<String>();
        let close_stdin = Arc::new(Notify::new());
        let close_writer = Arc::clone(&close_stdin);
        tokio::spawn(async move {
            let mut stdin = stdin;
            loop {
                let line = tokio::select! {
                    line = stdin_rx.recv() => match line { Some(line) => line, None => break },
                    _ = close_writer.notified() => break,
                };
                if stdin.write_all(line.as_bytes()).await.is_err() {
                    break;
                }
                if !line.ends_with('\n') && stdin.write_all(b"\n").await.is_err() {
                    break;
                }
                if stdin.flush().await.is_err() {
                    break;
                }
            }
            let _ = stdin.shutdown().await;
        });

        let stderr_tail = Arc::new(Mutex::new(String::new()));
        let stderr_writer = Arc::clone(&stderr_tail);
        tokio::spawn(async move {
            let mut stderr = stderr;
            let mut chunk = [0u8; 2048];
            while let Ok(n) = stderr.read(&mut chunk).await {
                if n == 0 {
                    break;
                }
                let text = String::from_utf8_lossy(&chunk[..n]);
                let mut guard = stderr_writer.lock().await;
                append_bounded_tail(&mut guard, &text, STDERR_TAIL_MAX_BYTES);
            }
        });

        let transport = Arc::new(Self {
            stdin_tx,
            close_stdin,
            shutdown_requested: Arc::new(AtomicBool::new(false)),
            stderr_tail,
            child: Mutex::new(Some(child)),
        });

        Ok((transport, BufReader::new(stdout).lines()))
    }

    pub fn send_line(&self, line: String) -> Result<()> {
        self.stdin_tx
            .send(line)
            .map_err(|_| anyhow!("agent process stdin is closed"))
    }

    pub fn stdin_sender(&self) -> mpsc::UnboundedSender<String> {
        self.stdin_tx.clone()
    }

    pub fn was_shutdown_requested(&self) -> bool {
        self.shutdown_requested.load(Ordering::SeqCst)
    }

    pub async fn stderr_tail(&self) -> String {
        self.stderr_tail.lock().await.clone()
    }

    pub async fn shutdown(&self) {
        self.shutdown_requested.store(true, Ordering::SeqCst);
        if let Some(mut child) = self.child.lock().await.take() {
            self.close_stdin.notify_one();
            if tokio::time::timeout(SHUTDOWN_GRACE_PERIOD, child.wait())
                .await
                .is_err()
            {
                let _ = child.kill().await;
                let _ = child.wait().await;
            }
        }
    }
}

fn append_bounded_tail(buf: &mut String, chunk: &str, max_bytes: usize) {
    buf.push_str(chunk);
    if buf.len() > max_bytes {
        let keep_from = buf.len() - max_bytes;
        let safe_from = buf.ceil_char_boundary(keep_from);
        buf.drain(..safe_from);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_stderr_tail_preserves_utf8_char_boundaries() {
        let mut buf = String::new();
        // Repeat 3-byte Chinese characters so truncation falls inside a multi-byte char.
        for _ in 0..20 {
            append_bounded_tail(&mut buf, "中文错误日志", 25);
        }
        assert!(buf.len() <= 25);
        assert!(buf.ends_with("错误日志"));
    }
}
