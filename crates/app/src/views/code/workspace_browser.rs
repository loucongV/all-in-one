//! Local & WSL workspace directory browser and Add Workspace workflow for `CodeWorkbenchView`.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use aio_code::CodeWorkspaceState;
use aio_platform::ExecutionEnv;
use gpui::{Context, Window};

use super::{CodeOverlay, CodeWorkbenchView, DirBrowseItem, detect_env_from_host_path};

impl CodeWorkbenchView {
    pub fn open_add_workspace_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let start = self
            .active_workspace()
            .and_then(|w| Path::new(&w.root_path).parent().map(Path::to_path_buf))
            .or_else(|| {
                let candidate = dirs::home_dir().map(|h| h.join("project"));
                candidate.filter(|p| p.is_dir())
            })
            .or_else(dirs::home_dir)
            .unwrap_or_else(|| PathBuf::from("/"));
        self.browse_env = detect_env_from_host_path(&start);
        self.browse_dir = start.clone();
        self.refresh_browse_entries(cx);
        self.overlay_error = None;
        self.overlay = Some(CodeOverlay::AddWorkspace);
        let display = self.browse_env.to_env_path(&start);
        self.workspace_path_input.update(cx, |st, cx| {
            st.set_value(display, window, cx);
            st.focus(window, cx);
        });
        if self.wsl_distros.is_empty() {
            let runtime = self.runtime.clone();
            cx.spawn(async move |this, cx| {
                let distros = runtime
                    .spawn(async { ExecutionEnv::discover_wsl_distros().await })
                    .await
                    .unwrap_or_default();
                if !distros.is_empty() {
                    let _ = this.update(cx, |view, cx| {
                        view.wsl_distros = distros;
                        cx.notify();
                    });
                }
            })
            .detach();
        }
        cx.notify();
    }

    pub(super) fn resolve_workspace_input_path(&self, trimmed: &str) -> PathBuf {
        crate::views::dir_browser::resolve_input_host_path(&self.browse_env, trimmed)
    }

    pub fn browse_local_home(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.browse_env = ExecutionEnv::Local;
        let dir = PathBuf::from(crate::views::dir_browser::initial_env_browse_dir(
            &ExecutionEnv::Local,
        ));
        self.browse_into(dir, window, cx);
    }

    pub fn browse_wsl_distro(
        &mut self,
        distro: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let env = ExecutionEnv::Wsl { distro };
        self.browse_env = env.clone();
        let initial_env_dir = crate::views::dir_browser::initial_env_browse_dir(&env);
        self.browse_into(env.to_host_path(&initial_env_dir), window, cx);

        let runtime = self.runtime.clone();
        let target_env = env.clone();
        cx.spawn_in(window, async move |this, cx| {
            let home_posix = runtime
                .spawn(async move { target_env.home_directory().await })
                .await
                .ok()
                .and_then(|r| r.ok());
            if let Some(posix) = home_posix {
                let host_home = env.to_host_path(&posix);
                if host_home.is_dir() {
                    let _ = this.update_in(cx, |view, window, cx| {
                        if matches!(view.overlay, Some(CodeOverlay::AddWorkspace))
                            && view.browse_env == env
                        {
                            view.browse_into(host_home, window, cx);
                        }
                    });
                }
            }
        })
        .detach();
    }

    pub fn browse_parent(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let cur_display = self.browse_env.to_env_path(&self.browse_dir);
        if let Some(parent_env) = self.browse_env.parent_directory(&cur_display) {
            let parent_host = self.browse_env.to_host_path(&parent_env);
            if parent_host.is_dir() {
                self.browse_into(parent_host, window, cx);
            }
        }
    }

    pub fn browse_current_home(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.browse_env.clone() {
            ExecutionEnv::Local => self.browse_local_home(window, cx),
            ExecutionEnv::Wsl { distro } => self.browse_wsl_distro(distro, window, cx),
        }
    }

    pub fn toggle_browse_hidden(&mut self, cx: &mut Context<Self>) {
        self.browse_show_hidden = !self.browse_show_hidden;
        self.refresh_browse_entries(cx);
        cx.notify();
    }

    pub(super) fn refresh_browse_entries(&mut self, cx: &mut Context<Self>) {
        self.browse_seq = self.browse_seq.wrapping_add(1);
        let seq = self.browse_seq;
        let env = self.browse_env.clone();
        let dir_env_path = env.to_env_path(&self.browse_dir);
        let show_hidden = self.browse_show_hidden;
        self.browse_loading = true;
        let runtime = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let items = runtime
                .spawn_blocking(move || {
                    crate::views::dir_browser::list_subdirectories(&env, &dir_env_path, show_hidden)
                        .into_iter()
                        .map(|d| DirBrowseItem {
                            name: d.name,
                            path: d.host_path,
                            is_git_repo: d.repo_kind != aio_platform::worktree::RepoKind::Plain,
                        })
                        .collect()
                })
                .await
                .unwrap_or_default();
            let _ = this.update(cx, |view, cx| {
                if view.browse_seq == seq {
                    view.browse_entries = items;
                    view.browse_loading = false;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn browse_into(&mut self, dir: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if !dir.is_dir() {
            return;
        }
        self.browse_dir = dir.clone();
        self.refresh_browse_entries(cx);
        self.overlay_error = None;
        let display = self.browse_env.to_env_path(&dir);
        self.workspace_path_input.update(cx, |st, cx| {
            st.set_value(display, window, cx);
        });
        cx.notify();
    }

    /// Opens an existing directory as a Code workspace tab, or focuses it if already open.
    /// Returns the workspace display name on success.
    pub fn open_or_select_workspace_path(
        &mut self,
        host_path: PathBuf,
        preferred_name: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<String, String> {
        let canonical = match fs::canonicalize(&host_path) {
            Ok(p) if p.is_dir() => p,
            Ok(_) => return Err("该路径不是目录".into()),
            Err(_) => return Err("目录不存在或无访问权限".into()),
        };
        let canonical_str = canonical.to_string_lossy().into_owned();
        if let Some((existing_id, existing_name)) = self
            .store
            .workspaces
            .iter()
            .find(|w| same_workspace_root(&w.root_path, &canonical_str))
            .map(|w| (w.id.clone(), w.name.clone()))
        {
            self.overlay = None;
            self.overlay_error = None;
            self.select_workspace(existing_id, window, cx);
            return Ok(existing_name);
        }

        let mut ws = CodeWorkspaceState::new(&canonical).map_err(|err| err.to_string())?;
        if let Some(name) = preferred_name
            .map(|n| n.trim().to_owned())
            .filter(|n| !n.is_empty())
        {
            ws.name = name;
        }
        let id = ws.id.clone();
        let name = ws.name.clone();
        self.persist_state(cx);
        self.store.workspaces.push(ws);
        self.store.active_workspace_id = Some(id.clone());
        self.expanded_dirs.insert(id.clone(), HashSet::new());
        self.overlay = None;
        self.overlay_error = None;
        self.load_workspace_session(&id, window, cx);
        let _ = self.store.save(&self.db);
        cx.notify();
        Ok(name)
    }

    pub fn confirm_add_workspace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let raw = self.workspace_path_input.read(cx).value().to_string();
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            self.overlay_error = Some("请输入工作空间目录路径".into());
            cx.notify();
            return;
        }
        let expanded_path = self.resolve_workspace_input_path(trimmed);
        match self.open_or_select_workspace_path(expanded_path.clone(), None, window, cx) {
            Ok(name) => {
                self.set_transient_notice(format!("已打开工作空间 {name}"), 3, cx);
            }
            Err(err) => {
                self.overlay_error = Some(err);
                cx.notify();
            }
        }
    }
}

pub(crate) fn same_workspace_root(a: &str, b: &str) -> bool {
    normalize_workspace_root_key(a) == normalize_workspace_root_key(b)
}

fn normalize_workspace_root_key(raw: &str) -> String {
    let trimmed = raw.trim();
    let stripped = if let Some(unc) = trimmed
        .strip_prefix(r"\\?\UNC\")
        .or_else(|| trimmed.strip_prefix(r"\\?\unc\"))
    {
        format!(r"\\{unc}")
    } else if let Some(local) = trimmed.strip_prefix(r"\\?\") {
        local.to_owned()
    } else {
        trimmed.to_owned()
    };
    let is_windows_style = stripped.contains('\\')
        || (stripped.len() >= 2 && stripped.as_bytes()[1] == b':');
    let unified = if is_windows_style {
        stripped.replace('/', "\\").to_ascii_lowercase()
    } else {
        stripped
    };
    if unified.len() > 1 {
        unified.trim_end_matches(['/', '\\']).to_owned()
    } else {
        unified
    }
}

#[cfg(test)]
mod tests {
    use super::same_workspace_root;

    #[test]
    fn matches_equivalent_windows_and_wsl_unc_workspace_roots() {
        assert!(same_workspace_root(
            r"\\?\UNC\wsl.localhost\Ubuntu-24.04\home\liqin\.aio\worktrees\demo\feat\",
            r"\\wsl.localhost\Ubuntu-24.04\home\liqin\.aio\worktrees\demo\feat"
        ));
        assert!(same_workspace_root(
            r"\\?\C:\Users\Dev\Repo\",
            r"c:\users\dev\repo"
        ));
        assert!(same_workspace_root("/home/liqin/repo/", "/home/liqin/repo"));
        assert!(!same_workspace_root(
            "/home/liqin/repo",
            "/home/liqin/other"
        ));
    }
}
