use super::*;
use std::{collections::VecDeque, path::PathBuf};
use tokio::sync::watch;

enum Transfer {
    Upload {
        parent: String,
        source: PathBuf,
    },
    Download {
        remote: String,
        destination: PathBuf,
    },
}

impl Transfer {
    fn label(&self) -> String {
        match self {
            Self::Upload { source, .. } => format!(
                "上传  {}",
                source.file_name().unwrap_or_default().to_string_lossy()
            ),
            Self::Download { remote, .. } => {
                format!("下载  {}", remote.rsplit('/').next().unwrap_or_default())
            }
        }
    }

    async fn run(
        self,
        endpoint: Endpoint,
        updates: watch::Sender<(u64, u64)>,
    ) -> anyhow::Result<()> {
        let session = endpoint.connect().await?;
        let progress = |offset, total| {
            let _ = updates.send((offset, total));
        };
        match self {
            Self::Upload { parent, source } => session.upload(&parent, &source, progress).await,
            Self::Download {
                remote,
                destination,
            } => session.download(&remote, &destination, progress).await,
        }
    }
}

#[derive(Default)]
pub(super) struct Transfers {
    pending: VecDeque<Transfer>,
    active: Option<String>,
    progress: (u64, u64),
    completed: usize,
    failures: Vec<String>,
}

impl Transfers {
    pub(super) fn running(&self) -> bool {
        self.active.is_some()
    }
    pub(super) fn failed(&self) -> bool {
        !self.failures.is_empty()
    }
    pub(super) fn summary(&self) -> Option<String> {
        let (done, total) = self.progress;
        if let Some(label) = &self.active {
            let percent = done
                .saturating_mul(100)
                .checked_div(total)
                .unwrap_or_default();
            let count = self.pending.len();
            return Some(if count == 0 {
                format!("{label}   {percent}%")
            } else {
                format!("{label}   {percent}%   ·   等待 {count}")
            });
        }
        if let Some(message) = self.failures.last() {
            return Some(format!(
                "已完成 {} 项，失败 {} 项   ·   {message}",
                self.completed,
                self.failures.len()
            ));
        }
        (self.completed > 0).then(|| format!("已完成 {} 项传输", self.completed))
    }
}

impl FilePanel {
    pub(super) fn can_upload(&self) -> bool {
        self.directory.is_some()
            && self.endpoint.is_some()
            && self.form.is_none()
            && self.editor.is_none()
            && !self.busy
    }

    pub(super) fn pick_upload(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.can_upload() {
            return;
        }
        let path = self.path().to_owned();
        let connection = self.connected;
        let result = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("上传到当前远端目录".into()),
        });
        cx.spawn_in(w, async move |panel, cx| {
            let selection = result.await;
            let _ = panel.update_in(cx, |this, w, cx| {
                if connection != this.connected || path != this.path() {
                    return;
                }
                match selection {
                    Ok(Ok(Some(paths))) => this.upload(paths, w, cx),
                    Ok(Ok(None)) => {}
                    _ => this.show_form(Form::Upload, w, cx),
                }
            });
        })
        .detach();
    }

    pub(super) fn upload(&mut self, paths: Vec<PathBuf>, w: &mut Window, cx: &mut Context<Self>) {
        if !self.can_upload() {
            return;
        }
        self.error = None;
        let parent = self.path().to_owned();
        self.transfers
            .pending
            .extend(paths.into_iter().map(|source| Transfer::Upload {
                parent: parent.clone(),
                source,
            }));
        self.start_transfer(w, cx);
    }

    pub(super) fn pick_download(&mut self, name: &str, w: &mut Window, cx: &mut Context<Self>) {
        let Ok(remote) = sftp::child_path(self.path(), name) else {
            return;
        };
        let Some(home) = std::env::home_dir() else {
            self.error = Some("无法定位本地用户目录".into());
            cx.notify();
            return;
        };
        let connection = self.connected;
        let suggested = if name.contains(['\\', ':']) {
            "download"
        } else {
            name
        };
        let suggested_name = suggested.to_owned();
        let result = cx.prompt_for_new_path(&home, Some(suggested));
        cx.spawn_in(w, async move |panel, cx| {
            let selection = result.await;
            let _ = panel.update_in(cx, |this, w, cx| {
                if connection != this.connected {
                    return;
                }
                match selection {
                    Ok(Ok(Some(destination))) => this.download(remote, destination, w, cx),
                    Ok(Ok(None)) => {}
                    _ => this.show_form(
                        Form::Download(
                            remote,
                            home.join(suggested_name).to_string_lossy().into_owned(),
                        ),
                        w,
                        cx,
                    ),
                }
            });
        })
        .detach();
    }

    pub(super) fn download(
        &mut self,
        remote: String,
        destination: PathBuf,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !destination.is_absolute() {
            self.error = Some("请输入绝对路径和文件名".into());
            cx.notify();
            return;
        }
        self.form = None;
        self.error = None;
        self.transfers.pending.push_back(Transfer::Download {
            remote,
            destination,
        });
        self.start_transfer(w, cx);
    }

    fn start_transfer(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        if self.transfers.running() {
            return;
        }
        let Some(job) = self.transfers.pending.pop_front() else {
            return;
        };
        let Some(endpoint) = self.endpoint.clone() else {
            self.transfers.pending.clear();
            self.error = Some("连接已断开，等待中的任务已停止".into());
            return;
        };
        let uploaded = matches!(job, Transfer::Upload { .. });
        let connection = self.connected;
        let label = job.label();
        self.transfers.active = Some(label.clone());
        self.transfers.progress = (0, 0);
        let (tx, mut rx) = watch::channel((0, 0));
        let task = self.runtime.spawn(job.run(endpoint, tx));
        cx.spawn_in(w, async move |panel, cx| {
            while rx.changed().await.is_ok() {
                let progress = *rx.borrow_and_update();
                if panel
                    .update(cx, |this, cx| {
                        this.transfers.progress = progress;
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
            }
            let result = task
                .await
                .map_err(|e| e.to_string())
                .and_then(|v| v.map_err(|e| format!("{e:#}")));
            let _ = panel.update_in(cx, |this, w, cx| {
                this.transfers.active = None;
                match result {
                    Ok(()) => {
                        this.transfers.completed += 1;
                        this.reload |= uploaded;
                    }
                    Err(error) => this.transfers.failures.push(format!("{label} · {error}")),
                }
                if connection != this.connected {
                    this.transfers.pending.clear();
                    this.error = Some("连接已变化，等待中的任务已停止".into());
                }
                if this.transfers.pending.is_empty() {
                    this.sync(w, cx);
                }
                this.start_transfer(w, cx);
            });
        })
        .detach();
    }
}
