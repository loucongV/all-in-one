//! Profiles are safe to persist. A secret only crosses the OS keyring / askpass boundary.
mod config;
mod credentials;
pub mod exec;
pub mod metrics;
mod once;
pub mod sftp;
#[cfg(target_os = "linux")]
mod wsl_credentials;
pub use config::{Import, discover};
pub use credentials::{ASKPASS_ID, answer_askpass, forget, read_secret, remember};
pub use exec::{RemoteExecOutput, SshConnectionErrorKind, classify_ssh_stderr};
pub use once::OneTimeCredential;

use crate::ExecutionEnv;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};
use tokio::io::AsyncReadExt;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Auth {
    Agent,
    Key,
    Password,
}

impl Auth {
    pub fn label(self) -> &'static str {
        match self {
            Self::Agent => "SSH Agent",
            Self::Key => "私钥",
            Self::Password => "密码",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Host {
    pub id: Uuid,
    pub name: String,
    pub address: String,
    pub port: u16,
    pub user: String,
    pub auth: Auth,
    pub identity: String,
    pub credential: Option<Uuid>,
    pub env: ExecutionEnv,
    pub group: String,
    pub tags: Vec<String>,
    pub notes: String,
    pub favorite: bool,
    pub last_connected: Option<i64>,
}

impl Default for Host {
    fn default() -> Self {
        Self {
            id: Uuid::new_v4(),
            name: String::new(),
            address: String::new(),
            port: 22,
            user: String::new(),
            auth: Auth::Key,
            identity: String::new(),
            credential: None,
            env: ExecutionEnv::Local,
            group: String::new(),
            tags: Vec::new(),
            notes: String::new(),
            favorite: false,
            last_connected: None,
        }
    }
}

/// Keep the askpass reference separate from the arguments visible in the process list.
pub struct Invocation {
    pub args: Vec<String>,
    pub askpass_id: Option<String>,
}

impl Host {
    pub fn duplicate(&self) -> Self {
        Self {
            id: Uuid::new_v4(),
            name: format!("{} 副本", self.name),
            credential: None,
            favorite: false,
            last_connected: None,
            ..self.clone()
        }
    }

    pub fn endpoint(&self) -> String {
        let address = if self.address.contains(':') {
            format!("[{}]", self.address)
        } else {
            self.address.clone()
        };
        let prefix = if self.user.is_empty() {
            String::new()
        } else {
            format!("{}@", self.user)
        };
        format!("{prefix}{address}:{}", self.port)
    }

    pub fn same_login(&self, other: &Self) -> bool {
        self.address == other.address
            && self.port == other.port
            && self.user == other.user
            && self.env == other.env
            && self.auth == other.auth
            && self.identity == other.identity
    }

    pub fn can_remember(&self) -> bool {
        !self.env.is_wsl()
            && match self.auth {
                Auth::Password => true,
                Auth::Key => std::path::Path::new(&self.identity).is_absolute(),
                Auth::Agent => false,
            }
    }

    pub fn validate(&self) -> Result<()> {
        ensure!(
            !self.name.trim().is_empty() && !self.name.contains(char::is_control),
            "请填写主机名称"
        );
        ensure!(valid_address(&self.address), "请输入主机名或 IP 地址");
        ensure!(
            self.user.is_empty() || valid_name(&self.user),
            "用户名格式无效"
        );
        ensure!(self.port > 0, "端口应为 1 到 65535");
        if let ExecutionEnv::Wsl { distro } = &self.env {
            ensure!(
                !distro.is_empty()
                    && !distro.starts_with('-')
                    && !distro.contains(char::is_control),
                "WSL 发行版无效"
            );
        }
        if !self.identity.is_empty() {
            ensure!(
                self.auth == Auth::Key
                    && !self.identity.contains(['%', '\n', '\r', '\0'])
                    && (self.identity.starts_with("~/")
                        || self.identity.starts_with('/')
                        || (!self.env.is_wsl()
                            && std::path::Path::new(&self.identity).is_absolute())),
                "私钥需要绝对路径或 ~/ 路径"
            );
            ensure!(
                !self.identity.ends_with(".pub"),
                "请选择私钥文件，不能使用公钥"
            );
        }
        ensure!(
            self.credential.is_none() || self.can_remember(),
            "当前主机无法使用已保存的凭据"
        );
        Ok(())
    }

    pub fn arguments(&self) -> Result<Vec<String>> {
        Ok(self.invocation(None)?.args)
    }

    pub fn invocation(&self, temporary: Option<&OneTimeCredential>) -> Result<Invocation> {
        let mut invocation = self.connection_options(temporary)?;
        let args = &mut invocation.args;
        args.extend([
            "-tt".into(),
            "-e".into(),
            "none".into(),
            "-oStrictHostKeyChecking=ask".into(),
            "-oPermitLocalCommand=yes".into(),
        ]);
        // Static, local marker after authentication. Never alter a remote login shell or startup files.
        args.push(if cfg!(windows) && !self.env.is_wsl() {
            r#"-oLocalCommand=powershell.exe -NoProfile -NonInteractive -InputFormat None -Command "[Console]::Write([string][char]27+']777;AIO-SSH'+[char]7)""#.into()
        } else {
            r"-oLocalCommand=printf '\033]777;AIO-SSH\007'".into()
        });
        args.extend(["--".into(), self.address.clone()]);
        Ok(invocation)
    }

    fn connection_options(&self, temporary: Option<&OneTimeCredential>) -> Result<Invocation> {
        self.validate()?;
        let askpass_id = match temporary {
            Some(credential) => Some(credential.reference(self)?.to_owned()),
            None => self.credential.map(|id| id.to_string()),
        };
        // Profiles are explicit. Never evaluate directives from a user's SSH config.
        let mut args = vec![
            "-F".into(),
            "none".into(),
            "-p".into(),
            self.port.to_string(),
        ];
        if !self.user.is_empty() {
            args.extend(["-l".into(), self.user.clone()]);
        }
        match self.auth {
            Auth::Agent => args.extend([
                "-oPreferredAuthentications=publickey".into(),
                "-oIdentityFile=none".into(),
            ]),
            Auth::Key => {
                args.extend([
                    "-oPreferredAuthentications=publickey".into(),
                    "-oIdentitiesOnly=yes".into(),
                ]);
                if !self.identity.is_empty() {
                    args.extend(["-i".into(), self.identity.clone()]);
                }
            }
            Auth::Password if askpass_id.is_some() => {
                args.push("-oPreferredAuthentications=password".into())
            }
            Auth::Password => {
                args.push("-oPreferredAuthentications=password,keyboard-interactive".into())
            }
        }
        if askpass_id.is_some() {
            args.push("-oNumberOfPasswordPrompts=1".into());
        }
        Ok(Invocation { args, askpass_id })
    }

    /// Test only the selected endpoint. Do not submit credentials or accept new keys.
    pub async fn probe(&self) -> Result<Duration> {
        self.validate()?;
        tokio::time::timeout(Duration::from_secs(10), self.read_banner())
            .await
            .context("SSH 服务响应超时")?
    }

    async fn read_banner(&self) -> Result<Duration> {
        let start = Instant::now();
        let valid = if self.env.is_wsl() {
            let output = self
                .env
                .exec(
                    "bash",
                    &[
                        "-c",
                        r#"head -c 4 < "/dev/tcp/$1/$2""#,
                        "ssh-probe",
                        &self.address,
                        &self.port.to_string(),
                    ],
                    None,
                )
                .await?;
            output.success() && output.stdout == "SSH-"
        } else {
            let stream = tokio::net::TcpStream::connect((self.address.as_str(), self.port))
                .await
                .context("无法连接主机端口")?;
            banner(stream).await?
        };
        ensure!(valid, "未收到 SSH 服务标识");
        Ok(start.elapsed())
    }
}

async fn banner(mut stream: impl tokio::io::AsyncRead + Unpin) -> Result<bool> {
    let mut buf = [0u8; 4];
    stream
        .read_exact(&mut buf)
        .await
        .context("未收到 SSH 服务响应")?;
    Ok(&buf == b"SSH-")
}

fn valid_name(value: &str) -> bool {
    !value.is_empty()
        && !value.starts_with('-')
        && value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
}

fn valid_address(value: &str) -> bool {
    valid_name(value) || value.parse::<std::net::Ipv6Addr>().is_ok()
}

#[cfg(test)]
mod tests;
