//! Cross-platform OS-protected secret storage (Windows Credential Manager / macOS Keychain /
//! Linux secret service, with automatic Windows DPAPI protection when running under WSL2).
//!
//! Secrets are never written in plaintext to SQLite or disk, and in-memory cached values are
//! wrapped in `Zeroizing<String>`.

use std::collections::HashMap;
#[cfg(target_os = "linux")]
use std::fs::{self, DirBuilder, OpenOptions};
#[cfg(target_os = "linux")]
use std::io::Write;
#[cfg(target_os = "linux")]
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::Path;
#[cfg(target_os = "linux")]
use std::path::PathBuf;
use std::sync::Mutex;

use anyhow::{Context, Result, anyhow, ensure};
pub use zeroize::Zeroizing;

#[cfg(target_os = "linux")]
const POWERSHELL: &str = "/mnt/c/Windows/System32/WindowsPowerShell/v1.0/powershell.exe";

/// Profile-isolated OS secret store scoped by domain (e.g. `"vault"`, `"db"`).
pub struct OsSecretStore {
    service: String,
    #[cfg(target_os = "linux")]
    cred_dir: PathBuf,
    in_memory_only: bool,
    cache: Mutex<HashMap<String, Zeroizing<String>>>,
}

impl OsSecretStore {
    pub fn new(domain: &str, data_dir: &Path) -> Self {
        let _ = data_dir;
        Self {
            service: crate::profile::keyring_service(domain),
            #[cfg(target_os = "linux")]
            cred_dir: data_dir.join(format!("{domain}_credentials")),
            in_memory_only: false,
            cache: Mutex::new(HashMap::new()),
        }
    }

    /// Ephemeral in-memory store for deterministic tests without touching host keyrings.
    pub fn in_memory() -> Self {
        Self {
            service: "aio-test-memory".to_owned(),
            #[cfg(target_os = "linux")]
            cred_dir: PathBuf::new(),
            in_memory_only: true,
            cache: Mutex::new(HashMap::new()),
        }
    }

    pub fn save(&self, key: &str, secret: &str) -> Result<()> {
        let sanitized = sanitize_key(key)?;
        if self.in_memory_only {
            self.lock_cache()?
                .insert(sanitized, Zeroizing::new(secret.to_owned()));
            return Ok(());
        }

        #[cfg(target_os = "linux")]
        if running_in_wsl() {
            self.save_wsl(&sanitized, secret)?;
            self.lock_cache()?
                .insert(sanitized, Zeroizing::new(secret.to_owned()));
            return Ok(());
        }

        let entry = keyring::Entry::new(&self.service, &sanitized)
            .context("无法打开系统凭据管理器")?;
        entry
            .set_password(secret)
            .context("保存凭据到系统凭据管理器失败")?;
        self.lock_cache()?
            .insert(sanitized, Zeroizing::new(secret.to_owned()));
        Ok(())
    }

    pub fn load(&self, key: &str) -> Result<Option<Zeroizing<String>>> {
        let sanitized = sanitize_key(key)?;
        if let Some(cached) = self.lock_cache()?.get(&sanitized) {
            return Ok(Some(Zeroizing::new(cached.as_str().to_owned())));
        }
        if self.in_memory_only {
            return Ok(None);
        }

        #[cfg(target_os = "linux")]
        if running_in_wsl() {
            let loaded = self.load_wsl(&sanitized)?;
            if let Some(ref sec) = loaded {
                self.lock_cache()?
                    .insert(sanitized, Zeroizing::new(sec.as_str().to_owned()));
            }
            return Ok(loaded);
        }

        let entry = keyring::Entry::new(&self.service, &sanitized)
            .context("无法打开系统凭据管理器")?;
        match entry.get_password() {
            Ok(pw) => {
                let z = Zeroizing::new(pw);
                self.lock_cache()?
                    .insert(sanitized, Zeroizing::new(z.as_str().to_owned()));
                Ok(Some(z))
            }
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(err) => Err(err).context("读取系统凭据失败"),
        }
    }

    pub fn forget(&self, key: &str) -> Result<()> {
        let sanitized = sanitize_key(key)?;
        self.lock_cache()?.remove(&sanitized);
        if self.in_memory_only {
            return Ok(());
        }

        #[cfg(target_os = "linux")]
        if running_in_wsl() {
            let path = self.dpapi_path(&sanitized);
            return match fs::remove_file(path) {
                Ok(()) => Ok(()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(e) => Err(e.into()),
            };
        }

        let entry = keyring::Entry::new(&self.service, &sanitized)
            .context("无法打开系统凭据管理器")?;
        match entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(err) => Err(err).context("清除系统凭据失败"),
        }
    }

    fn lock_cache(&self) -> Result<std::sync::MutexGuard<'_, HashMap<String, Zeroizing<String>>>> {
        self.cache
            .lock()
            .map_err(|_| anyhow!("secret store cache lock poisoned"))
    }

    #[cfg(target_os = "linux")]
    fn dpapi_path(&self, sanitized_id: &str) -> PathBuf {
        self.cred_dir.join(format!("{sanitized_id}.dpapi"))
    }

    #[cfg(target_os = "linux")]
    fn save_wsl(&self, sanitized_id: &str, value: &str) -> Result<()> {
        let protected = wsl_dpapi(&self.service, true, sanitized_id, value.as_bytes())?;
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
        let plain = wsl_dpapi(&self.service, false, sanitized_id, &protected)?;
        let text = std::str::from_utf8(&plain).context("解密的凭据不是有效 UTF-8")?;
        Ok(Some(Zeroizing::new(text.to_owned())))
    }
}

fn sanitize_key(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    ensure!(!trimmed.is_empty(), "凭据键不能为空");
    ensure!(
        trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')),
        "凭据键含非法字符"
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
fn wsl_dpapi(
    service: &str,
    protect: bool,
    sanitized_id: &str,
    input: &[u8],
) -> Result<Zeroizing<Vec<u8>>> {
    use std::process::{Command, Stdio};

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
    fn in_memory_store_roundtrips_and_rejects_traversal_keys() -> Result<()> {
        let store = OsSecretStore::in_memory();
        store.save("vault-entry_1", "s3cr3t!")?;
        assert_eq!(
            store.load("vault-entry_1")?.as_deref().map(String::as_str),
            Some("s3cr3t!")
        );
        store.forget("vault-entry_1")?;
        assert!(store.load("vault-entry_1")?.is_none());
        assert!(store.save("../escape", "bad").is_err());
        assert!(store.save("", "bad").is_err());
        Ok(())
    }
}
