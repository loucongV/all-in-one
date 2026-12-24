#[cfg(target_os = "linux")]
use super::wsl_credentials;
use super::{Auth, Host};
use anyhow::{Context, Result, ensure};
use std::io::{BufRead, Write};
use uuid::Uuid;
use zeroize::Zeroizing;

pub const ASKPASS_ID: &str = "AIO_SSH_ASKPASS_ID";

fn entry(id: Uuid) -> Result<keyring::Entry> {
    let service = crate::profile::keyring_service("ssh");
    keyring::Entry::new(&service, &id.to_string()).context("无法打开系统凭据管理器")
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
        "仅本地连接支持保存凭据，私钥需使用绝对路径"
    );
    let prompt = credential_prompt(host, value)?;
    let id = Uuid::new_v4();
    let payload = Zeroizing::new(serde_json::to_string(&(prompt, value))?);
    #[cfg(target_os = "linux")]
    if wsl_credentials::running_in_wsl() {
        wsl_credentials::save(id, &payload)
            .context("未能保存凭据，请检查 Windows 互操作和本地凭据目录，或留空后在终端输入")?;
        return Ok(id);
    }
    entry(id)?
        .set_password(&payload)
        .context("系统凭据管理器不可用或未解锁。可留空后在终端输入")?;
    Ok(id)
}

fn load(id: Uuid) -> Result<Zeroizing<String>> {
    #[cfg(target_os = "linux")]
    if wsl_credentials::running_in_wsl() {
        return wsl_credentials::load(id);
    }
    Ok(Zeroizing::new(entry(id)?.get_password()?))
}

/// Reads the saved password or private-key passphrase for an AIO SSH `Host` strictly in-memory
/// so dependent subsystems (e.g. database SSH tunnels) can reuse existing host credentials without
/// asking the user to re-enter or duplicate secrets.
pub fn read_secret(host: &Host) -> Result<Option<Zeroizing<String>>> {
    let Some(id) = host.credential else {
        return Ok(None);
    };
    let raw = load(id).context("无法从系统凭据管理器读取 SSH 凭据")?;
    let (_expected_prompt, secret): (String, String) =
        serde_json::from_str(&raw).context("SSH 凭据格式无效")?;
    Ok(Some(Zeroizing::new(secret)))
}

pub fn forget(id: Uuid) -> Result<()> {
    #[cfg(target_os = "linux")]
    if wsl_credentials::running_in_wsl() {
        return wsl_credentials::forget(id);
    }
    match entry(id)?.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(_) => anyhow::bail!("未能从系统凭据管理器移除旧凭据"),
    }
}

/// Attaches a `windows_subsystem = "windows"` askpass child process back to its parent
/// `ssh.exe` ConPTY console so `CONIN$` / `CONOUT$` can prompt for host-key confirmation.
#[cfg(windows)]
fn attach_parent_console() {
    const ATTACH_PARENT_PROCESS: u32 = u32::MAX;
    unsafe extern "system" {
        fn AttachConsole(dw_process_id: u32) -> i32;
    }
    // SAFETY: `AttachConsole(ATTACH_PARENT_PROCESS)` is a standard Win32 call that safely
    // returns 0 if no parent console exists or if already attached.
    unsafe {
        let _ = AttachConsole(ATTACH_PARENT_PROCESS);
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
        #[cfg(windows)]
        attach_parent_console();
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
    let value = load(id).context("系统凭据不可用，请重新设置")?;
    let (expected, secret): (String, String) =
        serde_json::from_str(&value).context("系统凭据无效")?;
    let secret = Zeroizing::new(secret);
    ensure!(
        prompt.trim() == expected,
        "SSH 认证提示不匹配，已阻止传递凭据"
    );
    writeln!(std::io::stdout().lock(), "{}", secret.as_str())?;
    Ok(true)
}
