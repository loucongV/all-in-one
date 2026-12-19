//! Directory browsing always uses the project's execution environment.
use std::path::Path;

use anyhow::{Context, Result, ensure};

use crate::ExecutionEnv;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExecutableEntry {
    pub name: String,
    pub path: String,
    pub is_directory: bool,
}

impl ExecutionEnv {
    pub async fn home_directory(&self) -> Result<String> {
        if !self.is_wsl() {
            return Ok(dirs::home_dir()
                .context("用户目录不可用")?
                .to_string_lossy()
                .into_owned());
        }
        let output = self.exec("printenv", &["HOME"], None).await?;
        ensure!(
            output.success() && output.stdout.trim().starts_with('/'),
            "无法读取 WSL 用户目录"
        );
        Ok(output.stdout.trim().to_owned())
    }

    pub fn parent_directory(&self, path: &str) -> Option<String> {
        if self.is_wsl() {
            let (parent, _) = path.trim_end_matches('/').rsplit_once('/')?;
            return Some(if parent.is_empty() {
                "/".into()
            } else {
                parent.into()
            });
        }
        Path::new(path)
            .parent()
            .map(|p| p.to_string_lossy().into_owned())
    }

    pub async fn list_executables(&self, directory: &str) -> Result<Vec<ExecutableEntry>> {
        let mut entries = if self.is_wsl() {
            ensure!(directory.starts_with('/'), "WSL 目录必须使用绝对路径");
            // NUL delimiters preserve spaces and newlines. No shell evaluates the path.
            let output = self
                .exec(
                    "find",
                    &[
                        "-L",
                        directory,
                        "-mindepth",
                        "1",
                        "-maxdepth",
                        "1",
                        "(",
                        "-type",
                        "d",
                        "-o",
                        "-type",
                        "f",
                        "-executable",
                        ")",
                        "-printf",
                        r"%y%f\0",
                    ],
                    None,
                )
                .await?;
            ensure!(
                output.success(),
                "无法访问 {} 中的目录，请检查路径和权限",
                self.label()
            );
            wsl_entries(directory, &output.stdout)
        } else {
            let path = directory.to_owned();
            tokio::task::spawn_blocking(move || local_entries(&path)).await??
        };
        entries.sort_by_cached_key(|entry| (!entry.is_directory, entry.name.to_lowercase()));
        Ok(entries)
    }
}

fn wsl_entries(directory: &str, output: &str) -> Vec<ExecutableEntry> {
    output
        .split_terminator('\0')
        .filter_map(|entry| {
            let (is_directory, name) = match entry.as_bytes().first()? {
                b'd' => (true, &entry[1..]),
                b'f' => (false, &entry[1..]),
                _ => return None,
            };
            (!name.is_empty() && !name.contains(['/', char::REPLACEMENT_CHARACTER])).then(|| {
                ExecutableEntry {
                    name: name.into(),
                    path: format!("{}/{name}", directory.trim_end_matches('/')),
                    is_directory,
                }
            })
        })
        .collect()
}

fn local_entries(directory: &str) -> Result<Vec<ExecutableEntry>> {
    let mut entries = Vec::new();
    for entry in std::fs::read_dir(directory).context("无法读取目录，请检查路径和权限")?
    {
        let entry = entry?;
        let path = entry.path();
        // Follow symlinks such as ~/.local/bin/codex, preserving the stable link path.
        let Ok(metadata) = path.metadata() else {
            continue;
        };
        if !(metadata.is_dir() || metadata.is_file() && is_executable(&path, &metadata)) {
            continue;
        }
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        entries.push(ExecutableEntry {
            name,
            path: path.to_string_lossy().into_owned(),
            is_directory: metadata.is_dir(),
        });
    }
    Ok(entries)
}

#[cfg(unix)]
fn is_executable(_: &Path, metadata: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    metadata.permissions().mode() & 0o111 != 0
}

#[cfg(windows)]
fn is_executable(path: &Path, _: &std::fs::Metadata) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            ["exe", "cmd", "bat", "com"]
                .iter()
                .any(|suffix| ext.eq_ignore_ascii_case(suffix))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wsl_paths_stay_posix_and_keep_hidden_directories_and_spaces() {
        let env = ExecutionEnv::Wsl {
            distro: "Ubuntu".into(),
        };
        assert_eq!(env.parent_directory("/usr").as_deref(), Some("/"));
        assert_eq!(env.parent_directory("/"), None);
        let entries = wsl_entries("/", "d.local\0fmy cli\0");
        assert!(entries[0].is_directory);
        assert_eq!(entries[1].path, "/my cli");
        assert!(!entries[1].is_directory);
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    #[ignore = "requires WSL interop in the current distro"]
    async fn wsl_browses_and_runs_a_selected_path_verbatim() -> Result<()> {
        use std::os::unix::fs::symlink;

        let env = ExecutionEnv::Wsl {
            distro: std::env::var("WSL_DISTRO_NAME")?,
        };
        let root = tempfile::Builder::new()
            .prefix("aio cli (test) ")
            .tempdir()?;
        let directory = root.path().to_str().unwrap();
        let binary = root.path().join("custom cli");
        symlink("/usr/bin/printf", &binary)?;
        std::fs::create_dir(root.path().join(".hidden dir"))?;
        std::fs::write(root.path().join("notes"), "")?;
        let entries = env.list_executables(directory).await?;
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].name, ".hidden dir");
        assert_eq!(entries[1].path, binary.to_str().unwrap());
        let output = env
            .exec(&entries[1].path, &["%s", "(literal)"], Some(directory))
            .await?;
        assert!(output.success());
        assert_eq!(output.stdout, "(literal)");
        assert!(
            env.list_executables(&format!("{directory}/missing"))
                .await
                .is_err()
        );
        Ok(())
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn browser_keeps_executable_symlinks_and_excludes_plain_files() -> Result<()> {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let root = tempfile::tempdir()?;
        let dir = root.path();
        std::fs::create_dir(dir.join(".local"))?;
        std::fs::write(dir.join("plain"), "")?;
        let exe = dir.join("version 2");
        std::fs::write(&exe, "")?;
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o700))?;
        symlink(exe, dir.join("codex"))?;
        let entries = ExecutionEnv::Local
            .list_executables(dir.to_str().unwrap())
            .await?;
        assert_eq!(
            entries.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(),
            [".local", "codex", "version 2"]
        );
        assert!(entries[1].path.ends_with("/codex"));
        assert!(
            ExecutionEnv::Local
                .list_executables(&entries[1].path)
                .await
                .is_err()
        );
        Ok(())
    }
}
