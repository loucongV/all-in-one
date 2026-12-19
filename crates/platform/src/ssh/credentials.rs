use super::{Auth, Host};
use anyhow::{Context, Result, ensure};
use std::io::{BufRead, Write};
use uuid::Uuid;

pub const ASKPASS_ID: &str = "AIO_SSH_ASKPASS_ID";

fn entry(id: Uuid) -> Result<keyring::Entry> {
    keyring::Entry::new("all-in-one.ssh", &id.to_string()).context("无法打开系统凭据管理器")
}

pub(super) fn credential_prompt(host: &Host, value: &str) -> Result<String> {
    ensure!(
        !value.is_empty() && !value.contains(['\0', '\n', '\r']),
        "凭据格式无效"
    );
    match host.auth {
        Auth::Password => {
            let user = if host.user.is_empty() {
                std::env::var(if cfg!(windows) { "USERNAME" } else { "USER" })
                    .context("请先填写登录用户")?
            } else {
                host.user.clone()
            };
            ensure!(!user.is_empty(), "请先填写登录用户");
            Ok(format!("{}@{}'s password:", user, host.address))
        }
        Auth::Key => {
            ensure!(!host.identity.is_empty(), "请先选择私钥文件，再填写口令");
            let path = if let Some(relative) = host.identity.strip_prefix("~/") {
                dirs::home_dir().context("无法定位私钥文件")?.join(relative)
            } else {
                std::path::PathBuf::from(&host.identity)
            };
            Ok(format!("Enter passphrase for key '{}':", path.display()))
        }
        Auth::Agent => anyhow::bail!("SSH Agent 无需填写凭据"),
    }
}

pub fn remember(host: &Host, value: &str) -> Result<Uuid> {
    host.validate()?;
    ensure!(
        host.can_remember(),
        "仅本地直连支持保存凭据，请填写用户名或私钥绝对路径"
    );
    let prompt = credential_prompt(host, value)?;
    let id = Uuid::new_v4();
    entry(id)?
        .set_password(&serde_json::to_string(&(prompt, value))?)
        .context("系统凭据管理器不可用或未解锁。可取消保存凭据，在连接时输入")?;
    Ok(id)
}

pub fn forget(id: Uuid) -> Result<()> {
    match entry(id)?.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(_) => anyhow::bail!("未能从系统凭据管理器移除旧凭据"),
    }
}

/// OpenSSH invokes the executable without the UI. The environment carries only an opaque reference.
pub fn answer_askpass() -> Result<bool> {
    let Some(id) = std::env::var_os(ASKPASS_ID) else {
        return Ok(false);
    };
    let reference = id.to_string_lossy();
    let prompt = std::env::args().nth(1).context("缺少 SSH 提示")?;
    if prompt.contains("yes/no") {
        // Never auto-accept a host key. The response must come from the controlling PTY.
        let mut tty = std::fs::OpenOptions::new()
            .write(true)
            .open(if cfg!(windows) { "CONOUT$" } else { "/dev/tty" })?;
        tty.write_all(prompt.as_bytes())?;
        tty.flush()?;
        let input = std::fs::File::open(if cfg!(windows) { "CONIN$" } else { "/dev/tty" })?;
        let mut line = String::new();
        std::io::BufReader::new(input).read_line(&mut line)?;
        println!("{}", line.trim());
        return Ok(true);
    }
    ensure!(
        std::env::var_os("SSH_ASKPASS_PROMPT").is_none(),
        "请在终端手动确认"
    );
    if let Some(once) = reference.strip_prefix("once:") {
        let secret = super::once::request(once, &prompt)?;
        writeln!(std::io::stdout().lock(), "{}", secret.as_str())?;
        return Ok(true);
    }
    let id = Uuid::parse_str(&reference)?;
    let value = entry(id)?
        .get_password()
        .context("系统凭据不可用，请重新设置")?;
    let (expected, secret): (String, String) =
        serde_json::from_str(&value).context("系统凭据无效")?;
    ensure!(
        prompt.trim() == expected,
        "SSH 认证提示不匹配，已阻止传递凭据"
    );
    writeln!(std::io::stdout().lock(), "{secret}")?;
    Ok(true)
}
