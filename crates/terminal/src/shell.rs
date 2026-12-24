use std::path::{Path, PathBuf};

use crate::{PromptStyle, prompt};
use aio_platform::ExecutionEnv;
use anyhow::{Result, ensure};
use portable_pty::CommandBuilder;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Shell {
    Local(PathBuf),
    Wsl(String),
}

impl Shell {
    pub fn label(&self) -> String {
        match self {
            Self::Wsl(distro) => format!("WSL · {distro}"),
            Self::Local(path) => match path.file_stem().and_then(|name| name.to_str()) {
                Some("cmd") => "CMD".into(),
                Some("powershell") => "Windows PowerShell".into(),
                Some("pwsh") => "PowerShell".into(),
                Some(name) => name.into(),
                None => path.display().to_string(),
            },
        }
    }

    pub fn env(&self) -> ExecutionEnv {
        match self {
            Self::Local(_) => ExecutionEnv::Local,
            Self::Wsl(distro) => ExecutionEnv::Wsl {
                distro: distro.clone(),
            },
        }
    }

    pub fn environment_label(&self) -> String {
        match self {
            Self::Wsl(distro) => format!("WSL · {distro}"),
            Self::Local(path) if path.extension().is_some_and(|ext| ext == "exe") => {
                "Windows".into()
            }
            Self::Local(_) => ExecutionEnv::current_local_label(),
        }
    }

    pub fn for_env(
        env: &ExecutionEnv,
        preferred: Option<&Self>,
        profiles: &[Self],
    ) -> Result<Self> {
        if let Some(shell) = preferred
            && &shell.env() == env
        {
            return Ok(shell.clone());
        }
        match env {
            ExecutionEnv::Wsl { distro } => Ok(Self::Wsl(distro.clone())),
            ExecutionEnv::Local => profiles
                .iter()
                .find(|shell| matches!(shell, Self::Local(_)))
                .cloned()
                .ok_or_else(|| anyhow::anyhow!("没有探测到可用的本地 Shell")),
        }
    }

    pub(crate) fn command(&self, cwd: Option<&str>, style: PromptStyle) -> Result<CommandBuilder> {
        let mut command = match self {
            Self::Local(path) => {
                ensure!(
                    path.is_absolute() && executable(path),
                    "Shell 不可用 · {}",
                    path.display()
                );
                let mut command = CommandBuilder::new(path);
                if let Some(dir) = cwd {
                    ensure!(Path::new(dir).is_dir(), "目录不可用 · {dir}");
                    command.cwd(dir);
                }
                command
            }
            Self::Wsl(distro) => {
                ensure!(
                    !distro.is_empty() && !distro.starts_with('-'),
                    "WSL 发行版无效"
                );
                let mut command = CommandBuilder::new("wsl.exe");
                command.args(["-d", distro, "--cd", cwd.unwrap_or("~")]);
                command
            }
        };
        prompt::configure(&mut command, self, style);
        command.env("TERM_PROGRAM", "AIO");
        command.env("TERM", "xterm-256color");
        command.env("COLORTERM", "truecolor");
        // macOS `.app` bundles launched via Finder/Dock inherit no `LANG`/`LC_ALL`, falling back
        // to the C locale which garbles CJK and Nerd Font glyphs.
        if !cfg!(windows)
            && std::env::var_os("LANG").is_none()
            && std::env::var_os("LC_ALL").is_none()
            && std::env::var_os("LC_CTYPE").is_none()
        {
            command.env("LANG", "en_US.UTF-8");
        }
        command.env_remove("COLUMNS");
        command.env_remove("LINES");
        Ok(command)
    }

    pub fn dropped_path(&self, path: &Path) -> String {
        let raw = path.to_string_lossy();
        let target = match (self, std::env::var("WSL_DISTRO_NAME")) {
            (Self::Wsl(_), _)
                if raw.as_bytes().get(1) == Some(&b':')
                    && raw.as_bytes()[0].is_ascii_alphabetic() =>
            {
                let drive = raw[..1].to_ascii_lowercase();
                format!("/mnt/{drive}{}", raw[2..].replace('\\', "/"))
            }
            (Self::Local(exe), Ok(distro)) if exe.extension().is_some_and(|ext| ext == "exe") => {
                aio_platform::env::map_wsl_to_host_path(&distro, &raw, true)
                    .to_string_lossy()
                    .into_owned()
            }
            _ => self.env().to_env_path(path),
        };
        self.quote_path(&target)
    }

    pub(crate) fn quote_path(&self, path: &str) -> String {
        let name = match self {
            Self::Local(exe) => exe.file_stem().and_then(|s| s.to_str()),
            Self::Wsl(_) => None,
        };
        match name {
            Some("cmd") => format!("\"{}\"", path.replace('"', "\"\"")),
            Some("powershell" | "pwsh") => format!("'{}'", path.replace('\'', "''")),
            _ => format!("'{}'", path.replace('\'', "'\\''")),
        }
    }
}

fn executable(path: &Path) -> bool {
    let Ok(meta) = path.metadata() else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o111 == 0 {
            return false;
        }
    }
    meta.is_file()
}

pub fn native_shells() -> Vec<Shell> {
    let mut shells = Vec::new();
    let mut add = |path: PathBuf| {
        // Keep the user's login shell when PATH also lists e.g. /usr/bin/bash.
        if path.is_absolute() && executable(&path)
            && !shells.iter().any(|shell| matches!(shell, Shell::Local(other) if other.file_name() == path.file_name()))
        {
            shells.push(Shell::Local(path));
        }
    };
    if !cfg!(windows)
        && let Some(path) = std::env::var_os("SHELL")
    {
        add(path.into());
    }
    let mut names = if cfg!(windows) {
        vec!["pwsh.exe", "powershell.exe", "cmd.exe"]
    } else {
        vec!["zsh", "bash", "fish", "sh", "pwsh", "nu"]
    };
    if std::env::var_os("WSL_DISTRO_NAME").is_some() {
        names.extend(["pwsh.exe", "powershell.exe", "cmd.exe"]);
    }
    let paths = std::env::var_os("PATH").unwrap_or_default();
    for name in names {
        if let Some(path) = std::env::split_paths(&paths)
            .map(|dir| dir.join(name))
            .find(|path| path.is_absolute() && executable(path))
        {
            add(path);
        }
    }
    shells
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SftpDock {
    #[default]
    Bottom,
    Right,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct TerminalSettings {
    pub sftp_dock: SftpDock,
    pub default_shell: Option<Shell>,
    pub prompt: PromptStyle,
    pub font: String,
    pub font_size: u8,
    pub history: usize,
    pub copy_on_select: bool,
    pub confirm_paste: bool,
    pub confirm_close: bool,
}

impl Default for TerminalSettings {
    fn default() -> Self {
        Self {
            default_shell: None,
            sftp_dock: SftpDock::default(),
            prompt: PromptStyle::default(),
            font: String::new(),
            font_size: 14,
            history: 10_000,
            copy_on_select: false,
            confirm_paste: true,
            confirm_close: true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_environment_takes_priority_over_another_default_shell() {
        let bash = Shell::Local("/bin/bash".into());
        let ubuntu = Shell::Wsl("Ubuntu".into());
        let profiles = [bash.clone(), ubuntu.clone()];
        assert_eq!(
            Shell::for_env(&ubuntu.env(), Some(&bash), &profiles).unwrap(),
            ubuntu
        );
        assert_eq!(
            Shell::for_env(&bash.env(), Some(&ubuntu), &profiles).unwrap(),
            bash
        );
        assert!(Shell::for_env(&ExecutionEnv::Local, None, &[ubuntu]).is_err());
    }

    #[test]
    fn file_drop_uses_target_paths_and_shell_quoting() {
        let ubuntu = Shell::Wsl("Ubuntu".into());
        assert_eq!(
            ubuntu.dropped_path(Path::new(r"C:\a b\file")),
            "'/mnt/c/a b/file'"
        );
        assert_eq!(
            ubuntu.dropped_path(Path::new(r"\\wsl$\Ubuntu\home\folder")),
            "'/home/folder'"
        );
        assert_eq!(Shell::Local("pwsh.exe".into()).quote_path("a'b"), "'a''b'");
        assert_eq!(Shell::Local("cmd.exe".into()).quote_path("a b"), "\"a b\"");
    }
}
