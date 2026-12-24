//! Linux builds running inside WSL use the signed-in Windows user's DPAPI.
//! Only protected bytes go to disk. PowerShell receives the payload through stdin.
use anyhow::{Context, Result, ensure};
use std::fs::{self, DirBuilder, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use uuid::Uuid;
use zeroize::Zeroizing;

const POWERSHELL: &str = "/mnt/c/Windows/System32/WindowsPowerShell/v1.0/powershell.exe";

pub(super) fn running_in_wsl() -> bool {
    std::env::var_os("WSL_DISTRO_NAME").is_some()
        || fs::read_to_string("/proc/sys/kernel/osrelease")
            .is_ok_and(|release| release.to_ascii_lowercase().contains("microsoft"))
}

fn path(id: Uuid) -> Result<PathBuf> {
    Ok(dirs::data_local_dir()
        .context("无法定位本机凭据目录")?
        .join(crate::profile::app_namespace())
        .join("ssh-credentials")
        .join(format!("{id}.dpapi")))
}

enum Operation {
    Protect,
    Unprotect,
}

fn dpapi(operation: Operation, id: Uuid, input: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
    let method = match operation {
        Operation::Protect => "Protect",
        Operation::Unprotect => "Unprotect",
    };
    let service = crate::profile::keyring_service("ssh");
    // Both interpolated values have closed formats. Never interpolate user input.
    let script = format!(
        r#"
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Security
$buffer = New-Object System.IO.MemoryStream
[Console]::OpenStandardInput().CopyTo($buffer)
$purpose = [Text.Encoding]::UTF8.GetBytes('{service}.{id}')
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
        .context("无法打开凭据通道")?
        .write_all(input);
    let output = child.wait_with_output()?;
    sent.context("未能传递凭据")?;
    ensure!(
        output.status.success() && !output.stdout.is_empty(),
        "Windows 用户凭据保护失败"
    );
    Ok(Zeroizing::new(output.stdout))
}

pub(super) fn save(id: Uuid, value: &str) -> Result<()> {
    let file = path(id)?;
    let protected = dpapi(Operation::Protect, id, value.as_bytes())?;
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(file.parent().context("凭据目录无效")?)?;
    let mut output = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&file)?;
    if let Err(error) = output.write_all(&protected).and_then(|_| output.sync_all()) {
        let _ = fs::remove_file(file);
        return Err(error.into());
    }
    Ok(())
}

pub(super) fn load(id: Uuid) -> Result<Zeroizing<String>> {
    let protected = fs::read(path(id)?)?;
    let plaintext = dpapi(Operation::Unprotect, id, &protected)?;
    Ok(Zeroizing::new(std::str::from_utf8(&plaintext)?.to_owned()))
}

pub(super) fn forget(id: Uuid) -> Result<()> {
    match fs::remove_file(path(id)?) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires WSL with Windows PowerShell interop"]
    fn windows_protection_roundtrip_is_scoped_to_the_credential() {
        let id = Uuid::new_v4();
        let sample = "本机 SSH · local test value".as_bytes();
        let protected = dpapi(Operation::Protect, id, sample).unwrap();
        assert!(
            !protected
                .windows(sample.len())
                .any(|window| window == sample)
        );
        assert!(
            dpapi(Operation::Unprotect, id, &protected)
                .unwrap()
                .as_slice()
                == sample
        );
        assert!(dpapi(Operation::Unprotect, Uuid::new_v4(), &protected).is_err());
    }
}
