//! Async discovery, config persistence, and streaming build execution on `CodeWorkbenchView`.

use std::process::Stdio;
use std::sync::Arc;
use std::time::Instant;

use aio_code::{
    BuildCommandSpec, BuildKind, BuildProject, BuildTaskItem, build_command_spec,
    discover_build_projects, macos_posix_login_shell, parse_build_error_location,
    probe_workspace_toolchains,
};
use aio_platform::ExecutionEnv;
use gpui::{Context, Window};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;

use super::{BuildOutputLine, BuildRunStatus, BuildSettingsField, MAX_BUILD_OUTPUT_LINES};
use crate::views::code::{CodeOverlay, CodeWorkbenchEvent, CodeWorkbenchView};

impl CodeWorkbenchView {
    pub fn close_build_panel(&mut self, cx: &mut Context<Self>) {
        if self.build.panel_open {
            self.build.panel_open = false;
            cx.notify();
        }
    }

    pub fn toggle_build_panel(&mut self, cx: &mut Context<Self>) {
        self.build.panel_open = !self.build.panel_open;
        if self.build.panel_open {
            // Single right auxiliary slot: opening Build closes Agent Split so the code
            // stage is never squeezed between two simultaneous right panels.
            cx.emit(CodeWorkbenchEvent::CloseAgentSplit);
            if self.build.projects.is_empty() && !self.build.loading {
                self.refresh_build_projects(cx);
            }
        }
        cx.notify();
    }

    pub fn toggle_build_output_panel(&mut self, cx: &mut Context<Self>) {
        self.build.output_open = !self.build.output_open;
        if self.build.output_open {
            // Keep bottom dock crisp: show Build Output without stacking two tall bottom panels.
            self.git.log_open = false;
        }
        cx.notify();
    }

    pub fn refresh_build_projects(&mut self, cx: &mut Context<Self>) {
        let Some(ws) = self.active_workspace() else {
            self.build.clear_for_workspace();
            cx.notify();
            return;
        };
        let ws_id = ws.id.clone();
        let ws_root = ws.root();
        self.build.active_config = self.build.config_store.get(&ws_id);
        self.build.discover_seq = self.build.discover_seq.wrapping_add(1);
        let seq = self.build.discover_seq;
        self.build.loading = true;
        let runtime = self.runtime.clone();

        cx.spawn(async move |this, cx| {
            let projects = runtime
                .spawn_blocking(move || discover_build_projects(&ws_root))
                .await
                .unwrap_or_default();

            let _ = this.update(cx, |this, cx| {
                if this.build.discover_seq != seq {
                    return;
                }
                this.build.loading = false;
                this.build.projects = projects;
                cx.notify();
            });
        })
        .detach();
    }

    fn persist_active_build_config(&mut self) {
        let Some(ws_id) = self.store.active_workspace_id.clone() else {
            return;
        };
        self.build
            .config_store
            .set(ws_id, self.build.active_config.clone());
        let _ = self.build.config_store.save(&self.db);
    }

    pub fn toggle_maven_skip_tests(&mut self, cx: &mut Context<Self>) {
        self.build.active_config.maven_skip_tests = !self.build.active_config.maven_skip_tests;
        self.persist_active_build_config();
        cx.notify();
    }

    pub fn toggle_maven_profile(&mut self, profile_id: String, cx: &mut Context<Self>) {
        let active = &mut self.build.active_config.maven_active_profiles;
        if let Some(pos) = active.iter().position(|p| p == &profile_id) {
            active.remove(pos);
        } else {
            active.push(profile_id);
        }
        self.persist_active_build_config();
        cx.notify();
    }

    pub fn open_build_settings_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let cfg = self.build.active_config.clone();
        self.overlay_error = None;
        self.build.draft_skip_tests = cfg.maven_skip_tests;
        self.build.settings_tab = self
            .build
            .projects
            .first()
            .map(|p| super::BuildSettingsTab::from_kind(p.kind))
            .unwrap_or(super::BuildSettingsTab::Maven);
        self.build.open_settings_dropdown = None;
        self.build.path_picker = None;

        self.build
            .maven_exec_input
            .update(cx, |st, cx| st.set_value(cfg.maven_executable, window, cx));
        self.build
            .maven_settings_input
            .update(cx, |st, cx| st.set_value(cfg.maven_settings_xml, window, cx));
        self.build
            .maven_repo_input
            .update(cx, |st, cx| st.set_value(cfg.maven_local_repo, window, cx));
        self.build
            .java_home_input
            .update(cx, |st, cx| st.set_value(cfg.java_home, window, cx));
        self.build
            .maven_extra_input
            .update(cx, |st, cx| st.set_value(cfg.maven_extra_args, window, cx));
        self.build
            .node_exec_input
            .update(cx, |st, cx| st.set_value(cfg.node_executable, window, cx));
        let pm_display = if !cfg.node_package_manager_executable.is_empty() {
            cfg.node_package_manager_executable
        } else if cfg.node_package_manager != aio_code::NodePackageManager::Auto {
            cfg.node_package_manager.label().to_owned()
        } else {
            String::new()
        };
        self.build
            .node_pm_input
            .update(cx, |st, cx| st.set_value(pm_display, window, cx));
        self.build
            .go_exec_input
            .update(cx, |st, cx| st.set_value(cfg.go_executable, window, cx));
        self.build
            .go_root_input
            .update(cx, |st, cx| st.set_value(cfg.go_root, window, cx));
        self.build
            .go_path_input
            .update(cx, |st, cx| st.set_value(cfg.go_path, window, cx));
        self.build
            .go_proxy_input
            .update(cx, |st, cx| st.set_value(cfg.go_proxy, window, cx));
        self.build
            .python_exec_input
            .update(cx, |st, cx| st.set_value(cfg.python_executable, window, cx));
        self.build
            .cargo_exec_input
            .update(cx, |st, cx| st.set_value(cfg.cargo_executable, window, cx));

        self.overlay = Some(CodeOverlay::BuildSettings);
        if self.build.toolchain_probe.is_none() && !self.build.toolchain_probing {
            self.refresh_toolchain_probe(cx);
        }
        cx.notify();
    }

    pub fn refresh_toolchain_probe(&mut self, cx: &mut Context<Self>) {
        let Some(ws) = self.active_workspace() else {
            return;
        };
        let ws_root = ws.root();
        self.build.toolchain_probe_seq = self.build.toolchain_probe_seq.wrapping_add(1);
        let seq = self.build.toolchain_probe_seq;
        self.build.toolchain_probing = true;
        let runtime = self.runtime.clone();
        cx.notify();

        cx.spawn(async move |this, cx| {
            let probe = runtime
                .spawn(async move { probe_workspace_toolchains(&ws_root).await })
                .await
                .unwrap_or_default();

            let _ = this.update(cx, |this, cx| {
                if this.build.toolchain_probe_seq != seq {
                    return;
                }
                this.build.toolchain_probing = false;
                this.build.toolchain_probe = Some(probe);
                cx.notify();
            });
        })
        .detach();
    }

    pub fn select_build_settings_value(
        &mut self,
        field: BuildSettingsField,
        value: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.build.settings_input(field).update(cx, |st, cx| {
            st.set_value(value, window, cx);
        });
        self.build.open_settings_dropdown = None;
        self.build.path_picker = None;
        cx.notify();
    }

    /// Opens the visual Local/WSL path picker inside Build Settings for `field`.
    pub fn open_build_path_picker(
        &mut self,
        field: BuildSettingsField,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let env = self
            .build
            .toolchain_probe
            .as_ref()
            .map(|p| p.env.clone())
            .or_else(|| {
                self.active_workspace()
                    .map(|ws| crate::views::code::detect_env_from_host_path(&ws.root()))
            })
            .unwrap_or(ExecutionEnv::Local);

        let current_val = self
            .build
            .settings_input(field)
            .read(cx)
            .value()
            .trim()
            .to_owned();
        let initial_selected = (!current_val.is_empty()).then_some(current_val.clone());

        // Defer `host.is_dir()` to `browse_build_path_picker`'s `spawn_blocking` so opening the
        // picker never blocks the UI thread on slow WSL UNC paths.
        let start_hint = if !current_val.is_empty() {
            Some(current_val)
        } else {
            self.build
                .probed_candidates(field)
                .first()
                .map(|cand| cand.value.clone())
        };

        self.build.open_settings_dropdown = None;
        self.build
            .path_picker_filter_input
            .update(cx, |st, cx| st.set_value("", window, cx));
        self.build.path_picker = Some(super::BuildPathPicker {
            field,
            env,
            current_dir: start_hint.clone().unwrap_or_default(),
            selected_path: initial_selected,
            entries: Vec::new(),
            show_hidden: true,
            loading: true,
            error: None,
            req_seq: 0,
        });
        self.browse_build_path_picker(start_hint, window, cx);
    }

    pub fn close_build_path_picker(&mut self, cx: &mut Context<Self>) {
        self.build.path_picker = None;
        cx.notify();
    }

    pub fn browse_build_path_picker(
        &mut self,
        dir: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(picker) = self.build.path_picker.as_mut() else {
            return;
        };
        picker.req_seq = picker.req_seq.wrapping_add(1);
        let req_seq = picker.req_seq;
        let env = picker.env.clone();
        let kind = picker.field.picker_kind();
        let show_hidden = picker.show_hidden;
        if let Some(ref d) = dir {
            picker.current_dir = d.clone();
        }
        picker.loading = true;
        picker.error = None;
        picker.entries.clear();
        self.build
            .path_picker_filter_input
            .update(cx, |st, cx| st.set_value("", window, cx));
        let runtime = self.runtime.clone();
        cx.notify();

        cx.spawn(async move |this, cx| {
            let result = runtime
                .spawn(async move {
                    let candidate_dir = match dir.filter(|d| !d.trim().is_empty()) {
                        Some(d) => d,
                        None => env.home_directory().await.unwrap_or_else(|_| {
                            crate::views::dir_browser::initial_env_browse_dir(&env)
                        }),
                    };
                    let env_for_map = env.clone();
                    let (resolved_dir, entries) = tokio::task::spawn_blocking(move || {
                        let initial_host = env_for_map.to_host_path(&candidate_dir);
                        let resolved_dir = if initial_host.is_dir() {
                            candidate_dir
                        } else {
                            env_for_map
                                .parent_directory(&candidate_dir)
                                .unwrap_or(candidate_dir)
                        };
                        let host_dir = env_for_map.to_host_path(&resolved_dir);
                        let read_dir = std::fs::read_dir(&host_dir).map_err(|e| {
                            anyhow::anyhow!("无法读取目录 {}: {e}", host_dir.display())
                        })?;
                        let mut out = Vec::new();
                        for entry in read_dir.flatten() {
                            let path = entry.path();
                            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                                continue;
                            };
                            if name == ".git" || (!show_hidden && name.starts_with('.')) {
                                continue;
                            }
                            let is_dir = path.is_dir();
                            if kind == super::BuildPathPickerKind::Directory && !is_dir {
                                continue;
                            }
                            let env_path = env_for_map.to_env_path(&path);
                            out.push(super::BuildPathEntry {
                                name: name.to_owned(),
                                env_path,
                                is_dir,
                            });
                        }
                        out.sort_by(|a, b| {
                            b.is_dir
                                .cmp(&a.is_dir)
                                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
                        });
                        out.truncate(300);
                        anyhow::Ok((resolved_dir, out))
                    })
                    .await
                    .map_err(anyhow::Error::from)??;
                    anyhow::Ok((resolved_dir, entries))
                })
                .await
                .map_err(anyhow::Error::from)
                .and_then(|r| r);

            let _ = this.update(cx, |this, cx| {
                let Some(picker) = this.build.path_picker.as_mut() else {
                    return;
                };
                if picker.req_seq != req_seq {
                    return;
                }
                picker.loading = false;
                match result {
                    Ok((resolved_dir, entries)) => {
                        picker.current_dir = resolved_dir;
                        picker.entries = entries;
                        picker.error = None;
                    }
                    Err(err) => {
                        picker.error = Some(err.to_string());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn browse_build_path_picker_parent(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let next = self.build.path_picker.as_ref().and_then(|picker| {
            picker.env.parent_directory(&picker.current_dir)
        });
        if let Some(parent) = next {
            self.browse_build_path_picker(Some(parent), window, cx);
        }
    }

    pub fn browse_build_path_picker_home(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.browse_build_path_picker(None, window, cx);
    }

    pub fn toggle_build_path_picker_hidden(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let cur = if let Some(picker) = self.build.path_picker.as_mut() {
            picker.show_hidden = !picker.show_hidden;
            Some(picker.current_dir.clone())
        } else {
            None
        };
        if let Some(dir) = cur {
            self.browse_build_path_picker(Some(dir), window, cx);
        }
    }

    pub fn select_build_path_entry(
        &mut self,
        env_path: String,
        is_dir: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(kind) = self.build.path_picker.as_ref().map(|p| p.field.picker_kind()) else {
            return;
        };
        match kind {
            super::BuildPathPickerKind::File => {
                if is_dir {
                    self.browse_build_path_picker(Some(env_path), window, cx);
                } else {
                    let already = self
                        .build
                        .path_picker
                        .as_ref()
                        .and_then(|p| p.selected_path.as_deref())
                        == Some(env_path.as_str());
                    if let Some(picker) = self.build.path_picker.as_mut() {
                        picker.selected_path = Some(env_path);
                    }
                    if already {
                        self.confirm_build_path_picker(window, cx);
                    } else {
                        cx.notify();
                    }
                }
            }
            super::BuildPathPickerKind::Directory => {
                let already = self
                    .build
                    .path_picker
                    .as_ref()
                    .and_then(|p| p.selected_path.as_deref())
                    == Some(env_path.as_str());
                if already {
                    self.browse_build_path_picker(Some(env_path), window, cx);
                } else if let Some(picker) = self.build.path_picker.as_mut() {
                    picker.selected_path = Some(env_path);
                    cx.notify();
                }
            }
        }
    }

    pub fn confirm_build_path_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let chosen = self.build.path_picker.as_ref().and_then(|picker| {
            let value = match picker.field.picker_kind() {
                super::BuildPathPickerKind::Directory => picker
                    .selected_path
                    .clone()
                    .filter(|s| !s.trim().is_empty())
                    .or_else(|| {
                        (!picker.current_dir.trim().is_empty()).then(|| picker.current_dir.clone())
                    }),
                super::BuildPathPickerKind::File => picker
                    .selected_path
                    .clone()
                    .filter(|s| !s.trim().is_empty()),
            }?;
            Some((picker.field, value))
        });
        if let Some((field, value)) = chosen {
            self.select_build_settings_value(field, value, window, cx);
        }
    }

    pub fn save_build_settings_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut cfg = self.build.active_config.clone();
        cfg.maven_executable = self.build.maven_exec_input.read(cx).value().trim().to_owned();
        cfg.maven_settings_xml = self
            .build
            .maven_settings_input
            .read(cx)
            .value()
            .trim()
            .to_owned();
        cfg.maven_local_repo = self
            .build
            .maven_repo_input
            .read(cx)
            .value()
            .trim()
            .to_owned();
        cfg.java_home = self.build.java_home_input.read(cx).value().trim().to_owned();
        cfg.maven_extra_args = self
            .build
            .maven_extra_input
            .read(cx)
            .value()
            .trim()
            .to_owned();
        cfg.maven_skip_tests = self.build.draft_skip_tests;
        cfg.maven_offline = false;
        cfg.node_executable = self
            .build
            .node_exec_input
            .read(cx)
            .value()
            .trim()
            .to_owned();
        cfg.node_package_manager_executable = self
            .build
            .node_pm_input
            .read(cx)
            .value()
            .trim()
            .to_owned();
        cfg.node_package_manager = aio_code::NodePackageManager::Auto;
        cfg.go_executable = self.build.go_exec_input.read(cx).value().trim().to_owned();
        cfg.go_root = self.build.go_root_input.read(cx).value().trim().to_owned();
        cfg.go_path = self.build.go_path_input.read(cx).value().trim().to_owned();
        cfg.go_proxy = self.build.go_proxy_input.read(cx).value().trim().to_owned();
        cfg.python_executable = self
            .build
            .python_exec_input
            .read(cx)
            .value()
            .trim()
            .to_owned();
        cfg.cargo_executable = self
            .build
            .cargo_exec_input
            .read(cx)
            .value()
            .trim()
            .to_owned();

        self.build.active_config = cfg;
        self.persist_active_build_config();
        self.close_overlay(window, cx);
        self.set_transient_notice("已保存当前工作空间构建配置", 3, cx);
        cx.notify();
    }

    pub fn run_build_task(
        &mut self,
        project: BuildProject,
        module_rel: Option<String>,
        task: BuildTaskItem,
        cx: &mut Context<Self>,
    ) {
        let spec = build_command_spec(
            &project,
            module_rel.as_deref(),
            &task,
            &self.build.active_config,
        );
        self.execute_build_spec(spec, cx);
    }

    pub fn rerun_last_build(&mut self, cx: &mut Context<Self>) {
        let Some(spec) = self.build.last_spec.clone() else {
            return;
        };
        self.execute_build_spec(spec, cx);
    }

    /// Runs a quick Maven goal (`generate-sources`, `dependency:resolve`, etc.) on the first
    /// Maven project in the workspace.
    pub fn run_maven_quick_goal(&mut self, goal: &'static str, cx: &mut Context<Self>) {
        let Some(proj) = self
            .build
            .projects
            .iter()
            .find(|p| p.kind == BuildKind::Maven)
            .cloned()
        else {
            self.set_transient_notice("当前工作空间未检测到 Maven 项目", 3, cx);
            return;
        };
        let task = BuildTaskItem {
            label: goal.to_owned(),
            goals: vec![goal.to_owned()],
            detail: None,
        };
        self.run_build_task(proj, None, task, cx);
    }

    /// Opens the IDEA-style centered `Run Anything` Maven goal modal.
    pub fn open_run_maven_goal_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let current_valid = self.build.run_goal_project_id.as_ref().is_some_and(|id| {
            self.build
                .projects
                .iter()
                .any(|p| p.kind == BuildKind::Maven && &p.id == id)
        });
        if !current_valid {
            self.build.run_goal_project_id = self
                .build
                .projects
                .iter()
                .find(|p| p.kind == BuildKind::Maven)
                .map(|p| p.id.clone());
        }
        self.overlay_error = None;
        self.build.run_goal_selection.reset();
        self.build.custom_goal_input.update(cx, |st, cx| {
            st.set_value("", window, cx);
            st.focus(window, cx);
        });
        self.overlay = Some(CodeOverlay::RunMavenGoal);
        cx.notify();
    }

    pub fn select_run_maven_goal_project(&mut self, project_id: String, cx: &mut Context<Self>) {
        self.build.run_goal_project_id = Some(project_id);
        cx.notify();
    }

    pub(crate) fn filtered_maven_goal_items(
        &self,
        cx: &Context<Self>,
    ) -> Vec<MavenGoalSuggestion> {
        let raw = self.build.custom_goal_input.read(cx).value();
        let trimmed = raw.trim();
        let cleaned = strip_leading_mvn(trimmed);

        if cleaned.is_empty() {
            return MAVEN_GOAL_PRESETS
                .iter()
                .map(|&(goal, desc)| MavenGoalSuggestion {
                    goal: goal.to_owned(),
                    desc,
                    is_custom: false,
                })
                .collect();
        }

        let tokens: Vec<String> = cleaned
            .split_whitespace()
            .map(str::to_ascii_lowercase)
            .collect();
        let mut results: Vec<MavenGoalSuggestion> = MAVEN_GOAL_PRESETS
            .iter()
            .filter(|&&(goal, desc)| {
                let g_low = goal.to_ascii_lowercase();
                let d_low = desc.to_ascii_lowercase();
                tokens
                    .iter()
                    .all(|tok| g_low.contains(tok) || d_low.contains(tok))
            })
            .map(|&(goal, desc)| MavenGoalSuggestion {
                goal: goal.to_owned(),
                desc,
                is_custom: false,
            })
            .collect();

        let exact_present = results
            .iter()
            .any(|item| item.goal.eq_ignore_ascii_case(cleaned));
        if !exact_present {
            results.insert(
                0,
                MavenGoalSuggestion {
                    goal: cleaned.to_owned(),
                    desc: "执行自定义命令",
                    is_custom: true,
                },
            );
        }
        results
    }

    /// Executes the currently highlighted Maven goal inside the `Run Anything` modal (Enter key).
    pub fn run_selected_maven_goal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let items = self.filtered_maven_goal_items(cx);
        let chosen = if !items.is_empty() {
            let idx = self.build.run_goal_selection.clamped(items.len());
            items[idx].goal.clone()
        } else {
            self.build
                .custom_goal_input
                .read(cx)
                .value()
                .trim()
                .to_owned()
        };
        if !chosen.is_empty() {
            self.run_maven_goal_command(&chosen, window, cx);
        }
    }

    /// Executes a Maven goal command string on the modal's selected Maven project.
    pub fn run_maven_goal_command(
        &mut self,
        raw: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let cleaned = strip_leading_mvn(raw.trim());
        let goals: Vec<String> = cleaned.split_whitespace().map(ToOwned::to_owned).collect();
        if goals.is_empty() {
            return;
        }
        let target_id = self.build.run_goal_project_id.as_deref();
        let proj = target_id
            .and_then(|id| {
                self.build
                    .projects
                    .iter()
                    .find(|p| p.kind == BuildKind::Maven && p.id == id)
            })
            .or_else(|| {
                self.build
                    .projects
                    .iter()
                    .find(|p| p.kind == BuildKind::Maven)
            })
            .cloned();
        let Some(proj) = proj else {
            self.set_transient_notice("当前工作空间未检测到 Maven 项目", 3, cx);
            return;
        };
        let task = BuildTaskItem {
            label: cleaned.to_owned(),
            goals,
            detail: None,
        };
        self.close_overlay(window, cx);
        self.build.run_goal_selection.reset();
        self.build.custom_goal_input.update(cx, |st, cx| {
            st.set_value("", window, cx);
        });
        self.run_build_task(proj, None, task, cx);
    }

    pub fn expand_all_build_tree(&mut self, cx: &mut Context<Self>) {
        for proj in &self.build.projects {
            self.build.expanded_projects.insert(proj.id.clone());
        }
        self.build.collapsed_sections.clear();
        cx.notify();
    }

    pub fn collapse_all_build_tree(&mut self, cx: &mut Context<Self>) {
        self.build.expanded_projects.clear();
        cx.notify();
    }

    pub fn stop_running_build(&mut self, cx: &mut Context<Self>) {
        if let Some(tx) = self.build.cancel_tx.take() {
            let _ = tx.send(());
            self.build.run_status = BuildRunStatus::Cancelled;
            self.build.output_lines.push_back(BuildOutputLine {
                text: ">>> 构建已手动停止".to_owned(),
                is_stderr: true,
                error_loc: None,
            });
            cx.notify();
        }
    }

    pub fn clear_build_output(&mut self, cx: &mut Context<Self>) {
        self.build.output_lines.clear();
        cx.notify();
    }

    fn execute_build_spec(&mut self, spec: BuildCommandSpec, cx: &mut Context<Self>) {
        if let Some(tx) = self.build.cancel_tx.take() {
            let _ = tx.send(());
        }
        self.build.run_seq = self.build.run_seq.wrapping_add(1);
        let seq = self.build.run_seq;

        self.build.last_spec = Some(spec.clone());
        self.build.run_status = BuildRunStatus::Running;
        self.build.output_lines.clear();
        self.build.output_open = true;
        self.git.log_open = false;

        let (cancel_tx, mut cancel_rx) = tokio::sync::oneshot::channel::<()>();
        self.build.cancel_tx = Some(cancel_tx);
        cx.notify();

        let stream = Arc::new(std::sync::Mutex::new(BuildStreamBuffer::default()));
        let stream_notify = Arc::new(tokio::sync::Notify::new());
        let stream_bg = Arc::clone(&stream);
        let notify_bg = Arc::clone(&stream_notify);
        let runtime = self.runtime.clone();
        let spec_bg = spec.clone();

        runtime.spawn(async move {
            let started = Instant::now();
            let mut cmd = build_tokio_command(&spec_bg);
            cmd.stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .kill_on_drop(true);

            let mut child = match cmd.spawn() {
                Ok(c) => c,
                Err(err) => {
                    if let Ok(mut buf) = stream_bg.lock() {
                        buf.push_line(BuildOutputLine {
                            text: format!(
                                "[ERROR] 无法启动 `{}`: {err}",
                                spec_bg.program
                            ),
                            is_stderr: true,
                            error_loc: None,
                        });
                        buf.finished = Some(BuildRunStatus::Failed {
                            exit_code: None,
                            elapsed_ms: started.elapsed().as_millis() as u64,
                        });
                    }
                    notify_bg.notify_one();
                    return;
                }
            };

            let stdout = child.stdout.take();
            let stderr = child.stderr.take();

            let stream_out = Arc::clone(&stream_bg);
            let notify_out = Arc::clone(&notify_bg);
            let env_out = spec_bg.env.clone();
            let root_out = spec_bg.host_root.clone();
            let mut out_task = tokio::spawn(async move {
                if let Some(out) = stdout {
                    let mut reader = BufReader::new(out).lines();
                    while let Ok(Some(line)) = reader.next_line().await {
                        let error_loc = parse_build_error_location(&line, &env_out, &root_out);
                        if let Ok(mut buf) = stream_out.lock() {
                            buf.push_line(BuildOutputLine {
                                text: line,
                                is_stderr: false,
                                error_loc,
                            });
                        }
                        notify_out.notify_one();
                    }
                }
            });

            let stream_err = Arc::clone(&stream_bg);
            let notify_err = Arc::clone(&notify_bg);
            let env_err = spec_bg.env.clone();
            let root_err = spec_bg.host_root.clone();
            let mut err_task = tokio::spawn(async move {
                if let Some(err) = stderr {
                    let mut reader = BufReader::new(err).lines();
                    while let Ok(Some(line)) = reader.next_line().await {
                        let error_loc = parse_build_error_location(&line, &env_err, &root_err);
                        if let Ok(mut buf) = stream_err.lock() {
                            buf.push_line(BuildOutputLine {
                                text: line,
                                is_stderr: true,
                                error_loc,
                            });
                        }
                        notify_err.notify_one();
                    }
                }
            });

            let final_status = tokio::select! {
                _ = &mut cancel_rx => {
                    let _ = child.kill().await;
                    out_task.abort();
                    err_task.abort();
                    let _ = out_task.await;
                    let _ = err_task.await;
                    BuildRunStatus::Cancelled
                }
                status_res = child.wait() => {
                    let _ = (&mut out_task).await;
                    let _ = (&mut err_task).await;
                    let elapsed_ms = started.elapsed().as_millis() as u64;
                    match status_res {
                        Ok(st) if st.success() => BuildRunStatus::Succeeded { elapsed_ms },
                        Ok(st) => BuildRunStatus::Failed {
                            exit_code: st.code(),
                            elapsed_ms,
                        },
                        Err(_) => BuildRunStatus::Failed {
                            exit_code: None,
                            elapsed_ms,
                        },
                    }
                }
            };

            if let Ok(mut buf) = stream_bg.lock() {
                buf.finished = Some(final_status);
            }
            notify_bg.notify_one();
        });

        cx.spawn(async move |this, cx| {
            loop {
                // Register interest before checking the ring buffer so notifications from the
                // background producer can never be lost between the check and the await.
                let notified = stream_notify.notified();
                let (lines, finished_status) = match stream.lock() {
                    Ok(mut buf) => {
                        let drained = if buf.lines.is_empty() {
                            Vec::new()
                        } else {
                            std::mem::take(&mut buf.lines).into_iter().collect()
                        };
                        (drained, buf.finished)
                    }
                    Err(_) => return,
                };

                if lines.is_empty() && finished_status.is_none() {
                    notified.await;
                    continue;
                }

                let ok = this.update(cx, |this, cx| {
                    if this.build.run_seq != seq {
                        return;
                    }
                    if !lines.is_empty() {
                        append_output_lines(&mut this.build.output_lines, lines);
                    }
                    if let Some(status) = finished_status {
                        this.build.cancel_tx = None;
                        this.build.run_status = status;
                    }
                    cx.notify();
                });
                if ok.is_err() || finished_status.is_some() {
                    return;
                }
                // Coalesce high-volume Maven/Cargo log bursts to <=30 FPS; bounded ring buffer
                // caps both memory and per-frame UI work to MAX_BUILD_OUTPUT_LINES.
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(32))
                    .await;
            }
        })
        .detach();
    }
}

#[derive(Default)]
struct BuildStreamBuffer {
    lines: std::collections::VecDeque<BuildOutputLine>,
    finished: Option<BuildRunStatus>,
}

impl BuildStreamBuffer {
    fn push_line(&mut self, line: BuildOutputLine) {
        if self.lines.len() >= MAX_BUILD_OUTPUT_LINES {
            self.lines.pop_front();
        }
        self.lines.push_back(line);
    }
}

fn append_output_lines(
    buf: &mut std::collections::VecDeque<BuildOutputLine>,
    lines: Vec<BuildOutputLine>,
) {
    buf.extend(lines);
    while buf.len() > MAX_BUILD_OUTPUT_LINES {
        buf.pop_front();
    }
}

const UNIX_BUILD_RUNNER_SCRIPT: &str = concat!(
    "for extra_bin in ",
    "\"$HOME/.sdkman/candidates/java/current/bin\" ",
    "\"$HOME/.sdkman/candidates/maven/current/bin\" ",
    "\"$HOME/.local/share/vite-plus/fallback-bin\" ",
    "\"$HOME/.local/share/pnpm\" ",
    "\"$HOME/.local/share/mise/shims\" ",
    "\"$HOME/.volta/bin\" ",
    "\"$HOME/.cargo/bin\" ",
    "\"$HOME/go/bin\" ",
    "/usr/local/go/bin ",
    "/opt/homebrew/bin ",
    "/opt/homebrew/sbin ",
    "/usr/local/bin ",
    "\"$HOME/.local/bin\"; do ",
    "  if [ -d \"$extra_bin\" ]; then ",
    "    case \":$PATH:\" in *\":$extra_bin:\"*) ;; *) PATH=\"$extra_bin:$PATH\" ;; esac; ",
    "  fi; ",
    "done; ",
    "if [ -n \"$1\" ]; then ",
    "  export JAVA_HOME=\"$1\"; PATH=\"$JAVA_HOME/bin:$PATH\"; ",
    "elif [ -z \"${JAVA_HOME:-}\" ] && [ -d \"$HOME/.sdkman/candidates/java/current\" ]; then ",
    "  export JAVA_HOME=\"$(readlink -f \"$HOME/.sdkman/candidates/java/current\" 2>/dev/null || printf '%s' \"$HOME/.sdkman/candidates/java/current\")\"; ",
    "fi; ",
    "if [ -n \"$2\" ]; then PATH=\"$2:$PATH\"; fi; ",
    "if [ -n \"$3\" ]; then export GOROOT=\"$3\"; PATH=\"$GOROOT/bin:$PATH\"; fi; ",
    "if [ -n \"$4\" ]; then export GOPATH=\"$4\"; fi; ",
    "if [ -n \"$5\" ]; then export GOPROXY=\"$5\"; fi; ",
    "export PATH; ",
    "shift 5; exec \"$@\""
);

fn build_tokio_command(spec: &BuildCommandSpec) -> Command {
    let env_val = |key: &str| {
        spec.env_vars
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    };
    let java_home = env_val("JAVA_HOME");
    let node_bin = env_val("AIO_NODE_BIN_DIR");
    let go_root = env_val("GOROOT");
    let go_path = env_val("GOPATH");
    let go_proxy = env_val("GOPROXY");

    #[cfg_attr(not(windows), allow(unused_mut))]
    let mut cmd = match &spec.env {
        ExecutionEnv::Local if cfg!(windows) => {
            let mut c = if spec.program.eq_ignore_ascii_case("mvn")
                || spec.program.eq_ignore_ascii_case("npm")
                || spec.program.eq_ignore_ascii_case("pnpm")
                || spec.program.eq_ignore_ascii_case("yarn")
                || spec.program.ends_with(".cmd")
                || spec.program.ends_with(".bat")
            {
                let mut cmd_exe = Command::new("cmd.exe");
                cmd_exe.arg("/C").arg(&spec.program).args(&spec.args);
                cmd_exe
            } else {
                let mut direct = Command::new(&spec.program);
                direct.args(&spec.args);
                direct
            };
            c.current_dir(&spec.cwd);
            let mut extra_path_dirs: Vec<std::path::PathBuf> = Vec::new();
            for (k, v) in &spec.env_vars {
                if k == "AIO_NODE_BIN_DIR" {
                    extra_path_dirs.push(std::path::PathBuf::from(v));
                    continue;
                }
                c.env(k, v);
                if k == "JAVA_HOME" || k == "GOROOT" {
                    extra_path_dirs.push(std::path::PathBuf::from(v).join("bin"));
                }
            }
            if !extra_path_dirs.is_empty()
                && let Some(cur_path) = std::env::var_os("PATH")
            {
                extra_path_dirs.extend(std::env::split_paths(&cur_path));
                if let Ok(joined) = std::env::join_paths(extra_path_dirs) {
                    c.env("PATH", joined);
                }
            }
            c
        }
        ExecutionEnv::Local => {
            let shell = if cfg!(target_os = "macos") {
                macos_posix_login_shell()
            } else {
                "sh".to_owned()
            };
            let mut c = Command::new(shell);
            c.current_dir(&spec.cwd)
                .arg("-lc")
                .arg(UNIX_BUILD_RUNNER_SCRIPT)
                .arg("_")
                .arg(java_home.unwrap_or(""))
                .arg(node_bin.unwrap_or(""))
                .arg(go_root.unwrap_or(""))
                .arg(go_path.unwrap_or(""))
                .arg(go_proxy.unwrap_or(""))
                .arg(&spec.program)
                .args(&spec.args);
            c
        }
        ExecutionEnv::Wsl { distro } => {
            let mut c = Command::new("wsl.exe");
            c.arg("-d")
                .arg(distro)
                .arg("--cd")
                .arg(&spec.cwd)
                .arg("--exec")
                .arg("sh")
                .arg("-lc")
                .arg(UNIX_BUILD_RUNNER_SCRIPT)
                .arg("_")
                .arg(java_home.unwrap_or(""))
                .arg(node_bin.unwrap_or(""))
                .arg(go_root.unwrap_or(""))
                .arg(go_path.unwrap_or(""))
                .arg(go_proxy.unwrap_or(""))
                .arg(&spec.program)
                .args(&spec.args);
            c
        }
    };
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    cmd
}

pub(crate) struct MavenGoalSuggestion {
    pub goal: String,
    pub desc: &'static str,
    pub is_custom: bool,
}

const MAVEN_GOAL_PRESETS: &[(&str, &str)] = &[
    ("clean", "清理 target 构建产物"),
    ("compile", "编译主源码"),
    ("deploy", "部署构件到远程仓库"),
    ("install", "安装构件到本地仓库"),
    ("package", "打包构件 (jar/war)"),
    ("site", "生成项目站点文档"),
    ("test", "运行单元测试"),
    ("validate", "校验项目结构与 POM"),
    ("verify", "运行集成测试与质量检查"),
    ("clean compile", "清理并编译"),
    ("clean package", "清理并打包"),
    ("clean install", "清理并安装到本地仓库"),
    ("clean package -DskipTests", "清理并打包（跳过测试）"),
    ("clean install -DskipTests", "清理并安装（跳过测试）"),
    ("clean:clean", "Clean 插件清理"),
    ("clean:help", "Clean 插件帮助"),
    ("compiler:compile", "编译主源码"),
    ("compiler:help", "Compiler 插件帮助"),
    ("compiler:testCompile", "编译测试源码"),
    ("dependency:tree", "查看项目依赖树"),
    ("dependency:resolve", "解析并下载依赖"),
    ("dependency:analyze", "分析未使用/未声明依赖"),
    ("deploy:deploy", "发布构件到远程仓库"),
    ("deploy:deploy-file", "上传单个构件文件"),
    ("deploy:help", "Deploy 插件帮助"),
    ("install:install", "安装构件到本地仓库"),
    ("install:help", "Install 插件帮助"),
    ("resources:resources", "复制并处理资源文件"),
    ("surefire:test", "Surefire 运行测试"),
    ("spring-boot:run", "启动 Spring Boot 应用"),
];

fn strip_leading_mvn(input: &str) -> &str {
    let trimmed = input.trim();
    if trimmed.eq_ignore_ascii_case("mvn") {
        return "";
    }
    if trimmed.len() >= 4
        && trimmed[..3].eq_ignore_ascii_case("mvn")
        && trimmed.as_bytes()[3].is_ascii_whitespace()
    {
        return trimmed[4..].trim_start();
    }
    trimmed
}
