//! Secure database password persistence across native OS keyrings and WSL2 (Windows DPAPI).
//!
//! `ide-db`'s built-in `SecretStore` relies on `org.freedesktop.secrets` on Linux, which is
//! absent in WSL2 and minimal Wayland sessions, causing passwords to vanish across restarts.
//! `DbSecretStore` mirrors AIO's proven `ssh/wsl_credentials.rs` design: on WSL2 it protects
//! bytes via the signed-in Windows user's DPAPI (`ProtectedData`), and on native OSes it uses
//! the platform keyring.

use std::collections::HashMap;
#[cfg(target_os = "linux")]
use std::fs::{self, DirBuilder, OpenOptions};
#[cfg(target_os = "linux")]
use std::io::Write;
#[cfg(target_os = "linux")]
use std::path::PathBuf;
use std::path::Path;
use std::sync::Mutex;

use anyhow::{Context, Result, ensure};
use zeroize::Zeroizing;

#[cfg(target_os = "linux")]
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};

fn keyring_service() -> String {
    aio_platform::profile::keyring_service("db")
}

#[cfg(target_os = "linux")]
const POWERSHELL: &str = "/mnt/c/Windows/System32/WindowsPowerShell/v1.0/powershell.exe";

/// Manages saved passwords for both SQL and Redis data sources, scoped by `source_id`.
pub struct DbSecretStore {
    #[cfg(target_os = "linux")]
    cred_dir: PathBuf,
    /// In-memory session cache avoids repeated OS keyring / PowerShell DPAPI lookups.
    cache: Mutex<HashMap<String, Zeroizing<String>>>,
}

impl DbSecretStore {
    pub fn new(data_dir: &Path) -> Self {
        #[cfg(not(target_os = "linux"))]
        let _ = data_dir;
        Self {
            #[cfg(target_os = "linux")]
            cred_dir: data_dir.join("credentials"),
            cache: Mutex::new(HashMap::new()),
        }
    }

    /// Non-blocking check against the in-memory session cache (and WSL DPAPI files on disk).
    /// Deliberately avoids synchronous OS keyring IPC on the UI thread (which can trigger
    /// blocking Keychain prompts on macOS); callers pair this with persisted metadata
    /// (`saved_password_ids`) across restarts.
    pub fn has_saved(&self, source_id: &str) -> bool {
        let cached = self.cache.lock().expect("cache lock").contains_key(source_id);
        #[cfg(target_os = "linux")]
        {
            cached || (running_in_wsl() && self.dpapi_path(source_id).exists())
        }
        #[cfg(not(target_os = "linux"))]
        {
            cached
        }
    }

    pub fn save(&self, source_id: &str, secret: &str) -> Result<()> {
        let sanitized = sanitize_key(source_id)?;
        #[cfg(target_os = "linux")]
        if running_in_wsl() {
            self.save_wsl(&sanitized, secret)?;
            self.cache
                .lock()
                .expect("cache lock")
                .insert(source_id.to_owned(), Zeroizing::new(secret.to_owned()));
            return Ok(());
        }

        let service = keyring_service();
        let entry = keyring::Entry::new(&service, &sanitized)
            .context("无法打开系统凭据管理器")?;
        entry
            .set_password(secret)
            .context("保存数据库密码到系统凭据管理器失败")?;
        self.cache
            .lock()
            .expect("cache lock")
            .insert(source_id.to_owned(), Zeroizing::new(secret.to_owned()));
        Ok(())
    }

    pub fn load(&self, source_id: &str) -> Result<Option<Zeroizing<String>>> {
        if let Some(cached) = self.cache.lock().expect("cache lock").get(source_id) {
            return Ok(Some(Zeroizing::new(cached.as_str().to_owned())));
        }
        let sanitized = sanitize_key(source_id)?;
        #[cfg(target_os = "linux")]
        if running_in_wsl() {
            let loaded = self.load_wsl(&sanitized)?;
            if let Some(ref sec) = loaded {
                self.cache
                    .lock()
                    .expect("cache lock")
                    .insert(source_id.to_owned(), Zeroizing::new(sec.as_str().to_owned()));
            }
            return Ok(loaded);
        }

        let service = keyring_service();
        let entry = keyring::Entry::new(&service, &sanitized)
            .context("无法打开系统凭据管理器")?;
        match entry.get_password() {
            Ok(pw) => {
                let z = Zeroizing::new(pw);
                self.cache
                    .lock()
                    .expect("cache lock")
                    .insert(source_id.to_owned(), Zeroizing::new(z.as_str().to_owned()));
                Ok(Some(z))
            }
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(err) => Err(err).context("读取数据库密码失败"),
        }
    }

    pub fn forget(&self, source_id: &str) -> Result<()> {
        self.cache.lock().expect("cache lock").remove(source_id);
        let sanitized = sanitize_key(source_id)?;
        #[cfg(target_os = "linux")]
        if running_in_wsl() {
            let path = self.dpapi_path(&sanitized);
            return match fs::remove_file(path) {
                Ok(()) => Ok(()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(e) => Err(e.into()),
            };
        }

        let service = keyring_service();
        let entry = keyring::Entry::new(&service, &sanitized)
            .context("无法打开系统凭据管理器")?;
        match entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(err) => Err(err).context("清除数据库密码失败"),
        }
    }

    #[cfg(target_os = "linux")]
    fn dpapi_path(&self, sanitized_id: &str) -> PathBuf {
        self.cred_dir.join(format!("{sanitized_id}.dpapi"))
    }

    #[cfg(target_os = "linux")]
    fn save_wsl(&self, sanitized_id: &str, value: &str) -> Result<()> {
        let protected = wsl_dpapi(true, sanitized_id, value.as_bytes())?;
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&self.cred_dir)?;
        let final_path = self.dpapi_path(sanitized_id);
        let tmp_path = self
            .cred_dir
            .join(format!("{sanitized_id}.{}.tmp", uuid::Uuid::new_v4()));
        let mut f = OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&tmp_path)?;
        if let Err(err) = f.write_all(&protected).and_then(|_| f.sync_all()) {
            let _ = fs::remove_file(&tmp_path);
            return Err(err.into());
        }
        drop(f);
        fs::rename(&tmp_path, &final_path)?;
        Ok(())
    }

    #[cfg(target_os = "linux")]
    fn load_wsl(&self, sanitized_id: &str) -> Result<Option<Zeroizing<String>>> {
        let path = self.dpapi_path(sanitized_id);
        if !path.exists() {
            return Ok(None);
        }
        let protected = fs::read(&path)?;
        let plain = wsl_dpapi(false, sanitized_id, &protected)?;
        let text = std::str::from_utf8(&plain).context("解密的数据库密码不是有效 UTF-8")?;
        Ok(Some(Zeroizing::new(text.to_owned())))
    }
}

fn sanitize_key(source_id: &str) -> Result<String> {
    let trimmed = source_id.trim();
    ensure!(!trimmed.is_empty(), "数据源 ID 不能为空");
    ensure!(
        trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')),
        "数据源 ID 含非法字符"
    );
    Ok(trimmed.to_owned())
}

#[cfg(target_os = "linux")]
fn running_in_wsl() -> bool {
    std::env::var_os("WSL_DISTRO_NAME").is_some()
        || fs::read_to_string("/proc/sys/kernel/osrelease")
            .is_ok_and(|release| release.to_ascii_lowercase().contains("microsoft"))
}

#[cfg(target_os = "linux")]
fn wsl_dpapi(protect: bool, sanitized_id: &str, input: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
    use std::process::{Command, Stdio};

    let service = keyring_service();
    let method = if protect { "Protect" } else { "Unprotect" };
    let script = format!(
        r#"
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Security
$buffer = New-Object System.IO.MemoryStream
[Console]::OpenStandardInput().CopyTo($buffer)
$purpose = [Text.Encoding]::UTF8.GetBytes('{service}.{sanitized_id}')
$bytes = [Security.Cryptography.ProtectedData]::{method}($buffer.ToArray(), $purpose, [Security.Cryptography.DataProtectionScope]::CurrentUser)
[Console]::OpenStandardOutput().Write($bytes, 0, $bytes.Length)
"#
    );
    let mut child = Command::new(POWERSHELL)
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .context("无法访问 Windows 凭据保护服务，请检查 WSL 互操作")?;
    let sent = child
        .stdin
        .take()
        .context("无法打开凭据管道")?
        .write_all(input);
    let output = child.wait_with_output()?;
    sent.context("未能写入凭据载荷")?;
    ensure!(
        output.status.success() && !output.stdout.is_empty(),
        "Windows DPAPI 凭据保护失败"
    );
    Ok(Zeroizing::new(output.stdout))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_key_accepts_uuid_and_rejects_traversal() {
        assert!(sanitize_key("550e8400-e29b-41d4-a716-446655440000").is_ok());
        assert!(sanitize_key("my_source-1").is_ok());
        assert!(sanitize_key("../evil").is_err());
        assert!(sanitize_key("").is_err());
    }
}
