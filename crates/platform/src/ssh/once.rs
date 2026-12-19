//! A short-lived channel between one local OpenSSH invocation and its askpass helper.
//! Neither the terminal launch profile nor the child environment contains the password.
use super::{Host, credentials::credential_prompt};
use anyhow::{Context, Result, ensure};
use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::runtime::Handle;
use tokio::task::JoinHandle;
use uuid::Uuid;
use zeroize::Zeroizing;

const LIFETIME: Duration = Duration::from_secs(120);
const IO_TIMEOUT: Duration = Duration::from_secs(2);

/// Held only by the originating terminal, never by a saved host or a restartable launch.
pub struct OneTimeCredential {
    host: Host,
    reference: String,
    task: JoinHandle<()>,
}

impl OneTimeCredential {
    pub fn start(host: &Host, value: &str, runtime: &Handle) -> Result<Self> {
        host.validate()?;
        ensure!(host.credential.is_none(), "不能同时使用已保存和临时凭据");
        ensure!(!host.env.is_wsl(), "请在目标环境的终端中输入凭据");
        let prompt = credential_prompt(host, value)?;
        let listener =
            TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).context("无法创建临时凭据通道")?;
        let port = listener.local_addr()?.port();
        listener.set_nonblocking(true)?;
        let _runtime = runtime.enter();
        let listener = tokio::net::TcpListener::from_std(listener)?;
        let ticket = Uuid::new_v4();
        let reference = format!("once:{port}:{ticket}");
        let secret = Zeroizing::new(value.to_owned());
        let task = runtime.spawn(async move {
            let _ = tokio::time::timeout(LIFETIME, async move {
                while let Ok((mut stream, _)) = listener.accept().await {
                    // Only the expected local askpass prompt may claim this ticket.
                    let authorized = tokio::time::timeout(IO_TIMEOUT, async {
                        let mut nonce = [0; 16];
                        stream.read_exact(&mut nonce).await?;
                        if nonce != *ticket.as_bytes() {
                            return Ok::<_, std::io::Error>(false);
                        }
                        let mut received = Vec::new();
                        (&mut stream)
                            .take(prompt.len() as u64 + 1)
                            .read_to_end(&mut received)
                            .await?;
                        Ok(received == prompt.as_bytes())
                    })
                    .await;
                    if matches!(authorized, Ok(Ok(true))) {
                        let _ = stream.write_all(secret.as_bytes()).await;
                        break;
                    }
                }
            })
            .await;
        });
        Ok(Self {
            host: host.clone(),
            reference,
            task,
        })
    }

    pub(super) fn reference(&self, host: &Host) -> Result<&str> {
        ensure!(
            host.id == self.host.id && self.host.same_login(host) && host.credential.is_none(),
            "临时凭据与当前主机不匹配"
        );
        Ok(&self.reference)
    }
}

impl Drop for OneTimeCredential {
    fn drop(&mut self) {
        self.task.abort();
    }
}

pub(super) fn request(reference: &str, prompt: &str) -> Result<Zeroizing<String>> {
    let (port, ticket) = reference.split_once(':').context("临时凭据引用无效")?;
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port.parse::<u16>()?));
    let ticket = Uuid::parse_str(ticket)?;
    let mut stream = TcpStream::connect_timeout(&addr, IO_TIMEOUT).context("临时凭据已失效")?;
    stream.set_read_timeout(Some(IO_TIMEOUT))?;
    stream.set_write_timeout(Some(IO_TIMEOUT))?;
    stream.write_all(ticket.as_bytes())?;
    stream.write_all(prompt.trim().as_bytes())?;
    stream.shutdown(std::net::Shutdown::Write)?;
    let mut value = Zeroizing::new(String::new());
    stream.read_to_string(&mut value)?;
    ensure!(!value.is_empty(), "SSH 认证提示不匹配或临时凭据已失效");
    Ok(value)
}
