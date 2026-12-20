//! SFTP uses its own binary subsystem channel. File names never pass through a shell.
use super::{ASKPASS_ID, Host, Invocation};
use crate::ExecutionEnv;
use anyhow::{Context, Result, ensure};
use russh_sftp::{
    client::SftpSession,
    protocol::{FileAttributes, OpenFlags},
};
use std::{path::Path, process::Stdio, sync::Arc, time::Duration};
use tokio::{
    fs::File,
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    process::{Child, Command},
    time::timeout,
};

#[derive(Clone)]
pub struct Endpoint {
    host: Host,
    control: Option<Arc<tempfile::TempDir>>,
}

impl Endpoint {
    /// One private socket per PTY. A second pane must never inherit this pane's login.
    pub fn prepare(host: &Host, invocation: &mut Invocation) -> Result<Self> {
        #[cfg(unix)]
        if !host.env.is_wsl() {
            use std::os::unix::fs::PermissionsExt;
            let dir = tempfile::Builder::new()
                .prefix("aio-ssh-")
                .permissions(std::fs::Permissions::from_mode(0o700))
                .tempdir_in("/tmp")
                .context("无法创建 SSH 连接目录")?;
            invocation.args.splice(
                0..0,
                [
                    "-M".into(),
                    "-S".into(),
                    dir.path().join("mux").display().to_string(),
                ],
            );
            return Ok(Self {
                host: host.clone(),
                control: Some(Arc::new(dir)),
            });
        }
        #[cfg(not(unix))]
        let _ = invocation;
        Ok(Self {
            host: host.clone(),
            control: None,
        })
    }

    pub async fn connect(&self) -> Result<Session> {
        let mut cmd = match &self.host.env {
            ExecutionEnv::Local => Command::new("ssh"),
            ExecutionEnv::Wsl { distro } => {
                let mut cmd = Command::new("wsl.exe");
                cmd.args(["-d", distro, "--exec", "ssh"]);
                cmd
            }
        };
        #[cfg(windows)]
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        cmd.env_remove(ASKPASS_ID)
            .env_remove("SSH_ASKPASS")
            .env("SSH_ASKPASS_REQUIRE", "never");
        if let Some(dir) = &self.control {
            let socket = dir.path().join("mux");
            ensure!(socket.try_exists()?, "SSH 连接已失效，请重新连接终端");
            // A missing master must not silently initiate a new login. This fixed
            // local command fails immediately if OpenSSH falls back to a new transport.
            cmd.arg("-S").arg(socket).args([
                "-F",
                "none",
                "-oProxyCommand=false",
                "-oBatchMode=yes",
            ]);
        } else {
            let invocation = self.host.connection_options(None)?;
            cmd.args(invocation.args);
            if let Some(reference) = invocation.askpass_id {
                cmd.env(ASKPASS_ID, reference)
                    .env("SSH_ASKPASS", std::env::current_exe()?)
                    .env("SSH_ASKPASS_REQUIRE", "force");
            } else {
                cmd.arg("-oBatchMode=yes");
            }
        }
        cmd.args([
            "-oStrictHostKeyChecking=yes",
            "-T",
            "-s",
            "--",
            &self.host.address,
            "sftp",
        ]);
        #[cfg(windows)]
        cmd.creation_flags(0x08000000);
        Session::start(cmd).await
    }
}

impl Session {
    async fn start(mut cmd: Command) -> Result<Self> {
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .context("无法启动 SSH 文件通道")?;
        let input = child.stdout.take().context("无法读取 SFTP 通道")?;
        let output = child.stdin.take().context("无法写入 SFTP 通道")?;
        let stderr = child.stderr.take().context("缺少 SSH 错误通道")?;
        let diagnostics = tokio::spawn(async move {
            let mut message = String::new();
            let _ = stderr.take(4096).read_to_string(&mut message).await;
            message
        });
        let client = match timeout(
            Duration::from_secs(15),
            SftpSession::new(tokio::io::join(input, output)),
        )
        .await
        {
            Ok(Ok(client)) => client,
            result => {
                let _ = child.kill().await;
                let reason = timeout(Duration::from_secs(1), diagnostics)
                    .await
                    .ok()
                    .and_then(Result::ok)
                    .unwrap_or_default();
                let hint = if !reason.trim().is_empty() {
                    reason.trim().to_owned()
                } else if result.is_err() {
                    "建立连接超时".into()
                } else {
                    "请确认主机支持 SFTP，且当前环境可复用 SSH 登录或已保存凭据".into()
                };
                anyhow::bail!("无法打开 SFTP · {hint}");
            }
        };
        Ok(Session {
            client,
            _child: child,
        })
    }
}

pub struct Session {
    client: SftpSession,
    // Release the subsystem at the end of each operation. Keeping an idle
    // channel open would hold the interactive SSH master after shell exit.
    _child: Child,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Directory,
    File,
    Link,
    Other,
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub name: String,
    pub kind: Kind,
    pub size: Option<u64>,
    pub permissions: Option<u32>,
    pub modified: Option<u32>,
}

pub struct Directory {
    pub path: String,
    pub entries: Vec<Entry>,
    pub skipped: usize,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Document {
    pub path: String,
    pub text: String,
    mode: u32,
    owner: Option<u32>,
    group: Option<u32>,
}

pub const TEXT_LIMIT: usize = 1024 * 1024;

pub fn child_path(parent: &str, name: &str) -> Result<String> {
    ensure!(
        parent.starts_with('/') && !parent.contains(char::is_control),
        "无效的远端目录"
    );
    ensure!(
        !matches!(name, "" | "." | "..") && !name.contains('/') && !name.contains(char::is_control),
        "名称不能为空或包含路径分隔符、控制字符"
    );
    Ok(format!("{}/{name}", parent.trim_end_matches('/')))
}

impl Session {
    pub async fn list(&self, path: &str) -> Result<Directory> {
        let path = self
            .client
            .canonicalize(path)
            .await
            .context("无法定位远端目录")?
            .into_string()
            .map_err(|_| anyhow::anyhow!("目录路径不是有效的 UTF-8"))?;
        ensure!(
            path.starts_with('/') && !path.contains(char::is_control),
            "远端返回了无效的目录"
        );
        let mut entries = Vec::new();
        let mut skipped = 0;
        for file in self
            .client
            .read_dir(path.as_str())
            .await
            .context("无法读取目录")?
        {
            // Lossy decoding can point at a different, valid file on the same server.
            let Ok(name) = file.file_name().into_string() else {
                skipped += 1;
                continue;
            };
            if child_path(&path, &name).is_err() {
                skipped += 1;
                continue;
            }
            let attrs = file.metadata();
            let kind = if attrs.is_dir() {
                Kind::Directory
            } else if attrs.is_symlink() {
                Kind::Link
            } else if attrs.is_regular() {
                Kind::File
            } else {
                Kind::Other
            };
            entries.push(Entry {
                name,
                kind,
                size: attrs.size,
                permissions: attrs.permissions,
                modified: attrs.mtime,
            });
        }
        entries.sort_by(|a, b| {
            (a.kind != Kind::Directory, &a.name).cmp(&(b.kind != Kind::Directory, &b.name))
        });
        Ok(Directory {
            path,
            entries,
            skipped,
        })
    }

    pub async fn create_dir(&self, parent: &str, name: &str) -> Result<()> {
        self.client
            .create_dir(child_path(parent, name)?)
            .await
            .context("新建文件夹失败")
    }

    pub async fn rename(&self, parent: &str, name: &str, new_name: &str) -> Result<()> {
        let from = child_path(parent, name)?;
        let to = child_path(parent, new_name)?;
        ensure!(!self.client.try_exists(to.as_str()).await?, "目标已存在");
        self.client.rename(from, to).await.context("重命名失败")
    }

    pub async fn read_text(&self, path: &str) -> Result<Document> {
        let meta = self.client.symlink_metadata(path).await?;
        ensure!(meta.is_regular(), "仅支持预览普通文件");
        ensure!(
            meta.len() <= TEXT_LIMIT as u64,
            "文件超过 1 MiB，请下载后查看"
        );
        let mut bytes = Vec::new();
        let mut file = self.client.open(path).await?;
        (&mut file)
            .take(TEXT_LIMIT as u64 + 1)
            .read_to_end(&mut bytes)
            .await?;
        file.close().await?;
        ensure!(bytes.len() <= TEXT_LIMIT, "文件超过 1 MiB，请下载后查看");
        ensure!(!bytes.contains(&0), "二进制文件请下载后查看");
        Ok(Document {
            path: path.to_owned(),
            text: String::from_utf8(bytes).context("仅支持 UTF-8 文本，请下载后查看")?,
            mode: meta.permissions.context("无法获取文件权限")? & 0o7777,
            owner: meta.uid,
            group: meta.gid,
        })
    }

    async fn temporary_file(&self, parent: &str) -> Result<(String, russh_sftp::client::fs::File)> {
        let path = child_path(parent, &format!(".aio-{}.tmp", uuid::Uuid::new_v4()))?;
        let file = self
            .client
            .open_with_flags_and_attributes(
                path.as_str(),
                OpenFlags::WRITE | OpenFlags::CREATE | OpenFlags::EXCLUDE,
                FileAttributes {
                    permissions: Some(0o600),
                    ..Default::default()
                },
            )
            .await
            .context("远端目录无法创建临时文件")?;
        Ok((path, file))
    }

    pub async fn save(&self, previous: &Document, text: &str) -> Result<()> {
        ensure!(
            text.len() <= TEXT_LIMIT && !text.contains('\0'),
            "仅支持保存 1 MiB 以内的文本"
        );
        ensure!(previous.mode & 0o7000 == 0, "特殊权限文件请在终端中编辑");
        let (parent, _) = previous.path.rsplit_once('/').context("无效的文件路径")?;
        let (temp, mut file) = self
            .temporary_file(if parent.is_empty() { "/" } else { parent })
            .await?;
        let result = async {
            let created = file.metadata().await?;
            ensure!(
                created.uid == previous.owner && created.gid == previous.group,
                "替换会更改文件归属，请在终端中编辑"
            );
            file.write_all(text.as_bytes()).await?;
            file.flush().await?;
            file.set_metadata(FileAttributes {
                permissions: Some(previous.mode),
                ..Default::default()
            })
            .await?;
            file.close().await?;
            ensure!(
                self.read_text(&previous.path).await? == *previous,
                "远端内容或权限已变化，请保留草稿并重新打开文件"
            );
            ensure!(
                self.client
                    .posix_rename(temp.as_str(), previous.path.as_str())
                    .await?,
                "服务器不支持原子替换，原文件未更改"
            );
            Ok(())
        }
        .await;
        if result.is_err() {
            let _ = self.client.remove_file(temp).await;
        }
        result
    }

    pub async fn upload(
        &self,
        parent: &str,
        source: &Path,
        progress: impl FnMut(u64, u64),
    ) -> Result<()> {
        let name = source
            .file_name()
            .and_then(|v| v.to_str())
            .context("本地文件名无效")?;
        let target = child_path(parent, name)?;
        let meta = tokio::fs::symlink_metadata(source).await?;
        ensure!(meta.is_file(), "仅支持上传普通文件");
        ensure!(
            !self.client.try_exists(target.as_str()).await?,
            "远端已有同名文件，请先重命名"
        );
        let mut source = File::open(source).await?;
        let (temp, mut file) = self.temporary_file(parent).await?;
        let result = async {
            copy_file(&mut source, &mut file, meta.len(), progress).await?;
            file.close().await?;
            self.client
                .rename(temp.as_str(), target)
                .await
                .context("上传后重命名失败")?;
            Ok(())
        }
        .await;
        if result.is_err() {
            let _ = self.client.remove_file(temp).await;
        }
        result
    }

    pub async fn download(
        &self,
        path: &str,
        target: &Path,
        progress: impl FnMut(u64, u64),
    ) -> Result<()> {
        let parent = target.parent().context("请选择本地保存目录")?;
        ensure!(
            !tokio::fs::try_exists(target).await?,
            "本地已有同名文件，请选择新名称"
        );
        let meta = self.client.symlink_metadata(path).await?;
        ensure!(meta.is_regular(), "仅支持下载普通文件");
        let mut source = self.client.open(path).await?;
        let (handle, temp) = tempfile::NamedTempFile::new_in(parent)?.into_parts();
        let mut destination = File::from_std(handle);
        copy_file(
            &mut source,
            &mut destination,
            meta.size.context("远端未返回文件大小")?,
            progress,
        )
        .await?;
        source.close().await?;
        destination.sync_all().await?;
        drop(destination);
        temp.persist_noclobber(target)
            .context("无法保存到目标位置")?;
        Ok(())
    }
}

async fn copy_file(
    mut from: impl AsyncRead + Unpin,
    mut to: impl AsyncWrite + Unpin,
    expected: u64,
    mut progress: impl FnMut(u64, u64),
) -> Result<()> {
    let mut buf = vec![0; 64 * 1024];
    let mut copied = 0;
    progress(0, expected);
    loop {
        let n = from.read(&mut buf).await?;
        if n == 0 {
            break;
        }
        copied += n as u64;
        ensure!(copied <= expected, "源文件已变化，传输已停止");
        to.write_all(&buf[..n]).await?;
        progress(copied, expected);
    }
    to.flush().await?;
    ensure!(copied == expected, "传输未完成，文件大小已变化");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_names_are_single_components_and_shell_characters_are_literal() {
        for name in ["", ".", "..", "a/b", "../x", "a\nb", "a\0b"] {
            assert!(child_path("/tmp", name).is_err());
        }
        assert_eq!(child_path("/", "a '$*中").unwrap(), "/a '$*中");
    }

    #[tokio::test]
    async fn a_changed_source_is_never_reported_as_complete() {
        for size in [0, 7] {
            assert!(
                copy_file(&b"test"[..], Vec::new(), size, |_, _| {})
                    .await
                    .is_err()
            );
        }
        let mut written = Vec::new();
        let mut offset = 0;
        copy_file(&b"test"[..], &mut written, 4, |n, _| offset = n)
            .await
            .unwrap();
        assert_eq!((written, offset), (b"test".to_vec(), 4));
    }

    #[cfg(unix)]
    #[test]
    fn each_terminal_has_its_own_private_master() {
        use std::os::unix::fs::PermissionsExt;
        let host = Host {
            address: "localhost".into(),
            name: "test".into(),
            ..Host::default()
        };
        let mut launch = host.invocation(None).unwrap();
        let first = Endpoint::prepare(&host, &mut launch).unwrap();
        let second = Endpoint::prepare(&host, &mut host.invocation(None).unwrap()).unwrap();
        let dir = first.control.as_ref().unwrap().path();
        assert_eq!(dir.metadata().unwrap().permissions().mode() & 0o777, 0o700);
        assert_ne!(dir, second.control.as_ref().unwrap().path());
        assert_eq!(launch.args[2], dir.join("mux").to_str().unwrap());
        assert!(launch.args.ends_with(&["--".into(), host.address]));
    }

    #[cfg(unix)]
    #[tokio::test]
    #[ignore = "requires AIO_SFTP_SERVER pointing to the local OpenSSH sftp-server executable"]
    async fn openssh_roundtrip_preserves_files_on_conflict_and_cleans_up() -> Result<()> {
        use std::os::unix::fs::PermissionsExt;
        let home = tempfile::tempdir()?;
        let local = tempfile::tempdir()?;
        let root = home.path().canonicalize()?.to_str().unwrap().to_owned();
        let mut cmd = Command::new(std::env::var_os("AIO_SFTP_SERVER").unwrap());
        cmd.current_dir(home.path());
        let sftp = Session::start(cmd).await?;
        sftp.create_dir(&root, "test folder").await?;
        let name = "中 文 '$*.txt";
        let path = child_path(&root, name)?;
        let source = local.path().join(name);
        let payload = "hello\r\n".repeat(35000);
        std::fs::write(&source, &payload)?;
        sftp.upload(&root, &source, |_, _| {}).await?;
        let listing = sftp.list(".").await?;
        assert_eq!(listing.path, root);
        assert_eq!(listing.entries[0].kind, Kind::Directory);
        assert_eq!(listing.entries[1].name, name);
        use std::os::unix::ffi::OsStrExt;
        let invalid = home
            .path()
            .join(std::ffi::OsStr::from_bytes(b"invalid-\xff"));
        std::fs::write(&invalid, [])?;
        let listing = sftp.list(".").await?;
        assert_eq!(listing.entries.len(), 2);
        assert_eq!(listing.skipped, 1);
        std::fs::remove_file(invalid)?;
        assert!(sftp.upload(&root, &source, |_, _| {}).await.is_err());
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o640))?;
        let doc = sftp.read_text(&path).await?;
        assert_eq!(doc.text, payload);
        let dest = local.path().join("download");
        sftp.download(&path, &dest, |_, _| {}).await?;
        assert_eq!(std::fs::read_to_string(&dest)?, payload);
        sftp.save(&doc, "new text").await?;
        assert_eq!(
            std::fs::metadata(&path)?.permissions().mode() & 0o777,
            0o640
        );
        assert!(sftp.save(&doc, "stale").await.is_err());
        assert_eq!(std::fs::read_to_string(&path)?, "new text");
        assert!(sftp.download(&path, &dest, |_, _| {}).await.is_err());
        assert_eq!(std::fs::read_to_string(&dest)?, payload);
        assert_eq!(sftp.list(&root).await?.entries.len(), 2);
        sftp.rename(&root, name, "renamed").await?;
        assert!(sftp.rename(&root, "renamed", "test folder").await.is_err());
        std::fs::write(home.path().join("renamed"), [0, 1, 2])?;
        assert!(
            sftp.read_text(&child_path(&root, "renamed")?)
                .await
                .is_err()
        );
        Ok(())
    }
}
