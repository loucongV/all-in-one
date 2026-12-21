//! Async discovery, config persistence, and streaming build execution on `CodeWorkbenchView`.

use std::process::Stdio;
use std::time::Instant;

use aio_code::{
    BuildCommandSpec, BuildProject, BuildTaskItem, CURRENT_FILE_CONFIG_ID, RunConfigKind,
    RunConfiguration, WorkspaceRunConfigs, build_command_spec, build_current_file_run_config,
    build_run_command_spec, discover_build_projects, discover_run_configurations,
    merge_run_configurations, parse_build_error_location, probe_workspace_toolchains,
};
use aio_platform::ExecutionEnv;
use gpui::{Context, Window};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;

use super::{BuildOutputLine, BuildRunStatus, BuildSettingsField, MAX_BUILD_OUTPUT_LINES};
use crate::views::code::{CodeOverlay, CodeWorkbenchView};

impl CodeWorkbenchView {
    pub fn toggle_build_panel(&mut self, cx: &mut Context<Self>) {
        self.build.panel_open = !self.build.panel_open;
        if self.build.panel_open && self.build.projects.is_empty() && !self.build.loading {
            self.refresh_build_projects(cx);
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
        let saved_runs = self.build.run_store.get(&ws_id);
        self.build.discover_seq = self.build.discover_seq.wrapping_add(1);
        let seq = self.build.discover_seq;
        self.build.loading = true;
        let runtime = self.runtime.clone();

        cx.spawn(async move |this, cx| {
            let (projects, discovered_runs) = runtime
                .spawn_blocking(move || {
                    let projects = discover_build_projects(&ws_root);
                    let runs = discover_run_configurations(&ws_root);
                    (projects, runs)
                })
                .await
                .unwrap_or_default();

            let _ = this.update(cx, |this, cx| {
                if this.build.discover_seq != seq {
                    return;
                }
                this.build.loading = false;
                this.build.projects = projects;
                let merged = merge_run_configurations(&saved_runs.configs, discovered_runs);
                let next_sel = saved_runs
                    .selected_id
                    .filter(|id| {
                        id == CURRENT_FILE_CONFIG_ID || merged.iter().any(|c| &c.id == id)
                    })
                    .or_else(|| merged.first().map(|c| c.id.clone()))
                    .or_else(|| Some(CURRENT_FILE_CONFIG_ID.to_owned()));
                this.build.run_configs = merged;
                this.build.selected_run_id = next_sel;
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

    pub fn toggle_maven_offline(&mut self, cx: &mut Context<Self>) {
        self.build.active_config.maven_offline = !self.build.active_config.maven_offline;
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
        self.build.draft_node_pm = cfg.node_package_manager;
        self.build.draft_skip_tests = cfg.maven_skip_tests;
        self.build.draft_offline = cfg.maven_offline;
        self.build.open_settings_dropdown = None;
        self.build.custom_input_fields.clear();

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
            .go_exec_input
            .update(cx, |st, cx| st.set_value(cfg.go_executable, window, cx));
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
        self.build.custom_input_fields.remove(&field);
        cx.notify();
    }

    pub fn enable_custom_build_settings_field(
        &mut self,
        field: BuildSettingsField,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.build.open_settings_dropdown = None;
        self.build.custom_input_fields.insert(field);
        self.build.settings_input(field).update(cx, |st, cx| {
            st.focus(window, cx);
        });
        cx.notify();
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
        cfg.maven_offline = self.build.draft_offline;
        cfg.node_package_manager = self.build.draft_node_pm;
        cfg.go_executable = self.build.go_exec_input.read(cx).value().trim().to_owned();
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

    fn persist_active_run_configs(&mut self) {
        let Some(ws_id) = self.store.active_workspace_id.clone() else {
            return;
        };
        self.build.run_store.set(
            ws_id,
            WorkspaceRunConfigs {
                selected_id: self.build.selected_run_id.clone(),
                configs: self.build.run_configs.clone(),
            },
        );
        let _ = self.build.run_store.save(&self.db);
    }

    pub fn select_run_configuration(&mut self, id: String, cx: &mut Context<Self>) {
        self.build.selected_run_id = Some(id);
        self.persist_active_run_configs();
        cx.notify();
    }

    pub fn run_selected_configuration(&mut self, cx: &mut Context<Self>) {
        let Some(sel) = self.build.selected_run_id.clone() else {
            self.run_current_file(cx);
            return;
        };
        if sel == CURRENT_FILE_CONFIG_ID {
            self.run_current_file(cx);
        } else {
            self.run_configuration_by_id(sel, cx);
        }
    }

    pub fn run_configuration_by_id(&mut self, id: String, cx: &mut Context<Self>) {
        let Some(ws) = self.active_workspace() else {
            return;
        };
        let ws_root = ws.root();
        let Some(cfg) = self.build.run_configs.iter().find(|c| c.id == id).cloned() else {
            return;
        };
        self.build.selected_run_id = Some(id);
        self.persist_active_run_configs();
        let spec = build_run_command_spec(&cfg, &ws_root, &self.build.active_config);
        self.execute_build_spec(spec, cx);
    }

    pub fn run_current_file(&mut self, cx: &mut Context<Self>) {
        let Some(ws) = self.active_workspace() else {
            return;
        };
        let ws_root = ws.root();
        let Some(active_file) = self.active_file().cloned() else {
            self.set_transient_notice("请先在编辑器中打开一个可运行文件", 3, cx);
            return;
        };
        let Some(cfg) = build_current_file_run_config(&ws_root, &active_file) else {
            self.set_transient_notice("当前文件类型不支持直接运行", 3, cx);
            return;
        };
        let spec = build_run_command_spec(&cfg, &ws_root, &self.build.active_config);
        self.execute_build_spec(spec, cx);
    }

    pub fn open_edit_run_configs_modal(
        &mut self,
        preferred_id: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.overlay_error = None;
        let target_id = preferred_id
            .filter(|id| id != CURRENT_FILE_CONFIG_ID)
            .or_else(|| {
                self.build
                    .selected_run_id
                    .clone()
                    .filter(|id| id != CURRENT_FILE_CONFIG_ID)
            })
            .or_else(|| self.build.run_configs.first().map(|c| c.id.clone()));

        if let Some(id) = target_id {
            self.load_run_config_into_editor(&id, window, cx);
        } else {
            self.create_custom_run_config(window, cx);
        }
        self.overlay = Some(CodeOverlay::EditRunConfig);
        cx.notify();
    }

    pub fn load_run_config_into_editor(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(cfg) = self.build.run_configs.iter().find(|c| c.id == id).cloned() else {
            return;
        };
        self.build.editing_run_id = Some(cfg.id.clone());
        self.build.editing_run_kind = cfg.kind;
        self.build
            .run_name_input
            .update(cx, |st, cx| st.set_value(cfg.name, window, cx));
        self.build
            .run_target_input
            .update(cx, |st, cx| st.set_value(cfg.target, window, cx));
        self.build
            .run_wd_input
            .update(cx, |st, cx| st.set_value(cfg.working_dir_rel, window, cx));
        self.build
            .run_profiles_input
            .update(cx, |st, cx| st.set_value(cfg.active_profiles, window, cx));
        self.build
            .run_vm_input
            .update(cx, |st, cx| st.set_value(cfg.vm_options, window, cx));
        self.build
            .run_args_input
            .update(cx, |st, cx| st.set_value(cfg.program_args, window, cx));
        self.build
            .run_env_input
            .update(cx, |st, cx| st.set_value(cfg.env_vars_text, window, cx));
        cx.notify();
    }

    pub fn create_custom_run_config(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let id = format!("custom:{}", uuid::Uuid::new_v4());
        let cfg = RunConfiguration {
            id: id.clone(),
            name: "自定义启动配置".to_owned(),
            kind: RunConfigKind::ShellCustom,
            working_dir_rel: String::new(),
            maven_root_rel: None,
            maven_module_rel: None,
            target: String::new(),
            source_file_rel: None,
            active_profiles: String::new(),
            vm_options: String::new(),
            program_args: String::new(),
            env_vars_text: String::new(),
            auto_discovered: false,
        };
        self.build.run_configs.push(cfg);
        self.load_run_config_into_editor(&id, window, cx);
        self.build.run_name_input.update(cx, |st, cx| {
            st.focus(window, cx);
        });
    }

    pub fn delete_run_config(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        self.build.run_configs.retain(|c| c.id != id);
        if self.build.selected_run_id.as_deref() == Some(id.as_str()) {
            self.build.selected_run_id = self
                .build
                .run_configs
                .first()
                .map(|c| c.id.clone())
                .or_else(|| Some(CURRENT_FILE_CONFIG_ID.to_owned()));
        }
        if self.build.editing_run_id.as_deref() == Some(id.as_str()) {
            if let Some(first_id) = self.build.run_configs.first().map(|c| c.id.clone()) {
                self.load_run_config_into_editor(&first_id, window, cx);
            } else {
                self.build.editing_run_id = None;
            }
        }
        self.persist_active_run_configs();
        cx.notify();
    }

    pub fn save_edit_run_config(
        &mut self,
        and_run: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(edit_id) = self.build.editing_run_id.clone() else {
            self.close_overlay(window, cx);
            return;
        };
        let name = self.build.run_name_input.read(cx).value().trim().to_owned();
        let target = self
            .build
            .run_target_input
            .read(cx)
            .value()
            .trim()
            .to_owned();
        if name.is_empty() {
            self.overlay_error = Some("配置名称不能为空".to_owned());
            cx.notify();
            return;
        }
        if target.is_empty() && self.build.editing_run_kind != RunConfigKind::CargoBin {
            self.overlay_error = Some("启动类 / 脚本 / 命令不能为空".to_owned());
            cx.notify();
            return;
        }
        if let Some(cfg) = self.build.run_configs.iter_mut().find(|c| c.id == edit_id) {
            cfg.name = name;
            cfg.kind = self.build.editing_run_kind;
            cfg.target = target;
            cfg.working_dir_rel = self.build.run_wd_input.read(cx).value().trim().to_owned();
            cfg.active_profiles = self
                .build
                .run_profiles_input
                .read(cx)
                .value()
                .trim()
                .to_owned();
            cfg.vm_options = self.build.run_vm_input.read(cx).value().trim().to_owned();
            cfg.program_args = self.build.run_args_input.read(cx).value().trim().to_owned();
            cfg.env_vars_text = self.build.run_env_input.read(cx).value().trim().to_owned();
            cfg.auto_discovered = false;
        }
        self.build.selected_run_id = Some(edit_id.clone());
        self.persist_active_run_configs();
        self.close_overlay(window, cx);
        if and_run {
            self.run_configuration_by_id(edit_id, cx);
        } else {
            self.set_transient_notice("已保存运行配置", 3, cx);
        }
        cx.notify();
    }

    pub fn stop_running_build(&mut self, cx: &mut Context<Self>) {
        if let Some(tx) = self.build.cancel_tx.take() {
            let _ = tx.send(());
            self.build.run_status = BuildRunStatus::Cancelled;
            self.build.output_lines.push(BuildOutputLine {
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

        let (line_tx, mut line_rx) = tokio::sync::mpsc::unbounded_channel::<BuildStreamEvent>();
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
                    let _ = line_tx.send(BuildStreamEvent::Line(BuildOutputLine {
                        text: format!(
                            "[ERROR] 无法启动 `{}`: {err}",
                            spec_bg.program
                        ),
                        is_stderr: true,
                        error_loc: None,
                    }));
                    let _ = line_tx.send(BuildStreamEvent::Finished(BuildRunStatus::Failed {
                        exit_code: None,
                        elapsed_ms: started.elapsed().as_millis() as u64,
                    }));
                    return;
                }
            };

            let stdout = child.stdout.take();
            let stderr = child.stderr.take();

            let tx_out = line_tx.clone();
            let env_out = spec_bg.env.clone();
            let root_out = spec_bg.host_root.clone();
            let out_task = tokio::spawn(async move {
                if let Some(out) = stdout {
                    let mut reader = BufReader::new(out).lines();
                    while let Ok(Some(line)) = reader.next_line().await {
                        let error_loc = parse_build_error_location(&line, &env_out, &root_out);
                        let _ = tx_out.send(BuildStreamEvent::Line(BuildOutputLine {
                            text: line,
                            is_stderr: false,
                            error_loc,
                        }));
                    }
                }
            });

            let tx_err = line_tx.clone();
            let env_err = spec_bg.env.clone();
            let root_err = spec_bg.host_root.clone();
            let err_task = tokio::spawn(async move {
                if let Some(err) = stderr {
                    let mut reader = BufReader::new(err).lines();
                    while let Ok(Some(line)) = reader.next_line().await {
                        let error_loc = parse_build_error_location(&line, &env_err, &root_err);
                        let _ = tx_err.send(BuildStreamEvent::Line(BuildOutputLine {
                            text: line,
                            is_stderr: true,
                            error_loc,
                        }));
                    }
                }
            });

            let final_status = tokio::select! {
                _ = &mut cancel_rx => {
                    let _ = child.kill().await;
                    BuildRunStatus::Cancelled
                }
                status_res = child.wait() => {
                    let _ = out_task.await;
                    let _ = err_task.await;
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

            let _ = line_tx.send(BuildStreamEvent::Finished(final_status));
        });

        cx.spawn(async move |this, cx| {
            let mut batch: Vec<BuildOutputLine> = Vec::new();
            while let Some(ev) = line_rx.recv().await {
                match ev {
                    BuildStreamEvent::Line(line) => {
                        batch.push(line);
                        // Drain any immediately ready lines to avoid redundant per-line repaints.
                        while batch.len() < 64 {
                            match line_rx.try_recv() {
                                Ok(BuildStreamEvent::Line(l)) => batch.push(l),
                                Ok(BuildStreamEvent::Finished(status)) => {
                                    let lines = std::mem::take(&mut batch);
                                    let _ = this.update(cx, |this, cx| {
                                        if this.build.run_seq != seq {
                                            return;
                                        }
                                        append_output_lines(&mut this.build.output_lines, lines);
                                        this.build.cancel_tx = None;
                                        this.build.run_status = status;
                                        cx.notify();
                                    });
                                    return;
                                }
                                Err(_) => break,
                            }
                        }
                        let lines = std::mem::take(&mut batch);
                        let ok = this.update(cx, |this, cx| {
                            if this.build.run_seq != seq {
                                return;
                            }
                            append_output_lines(&mut this.build.output_lines, lines);
                            cx.notify();
                        });
                        if ok.is_err() {
                            return;
                        }
                    }
                    BuildStreamEvent::Finished(status) => {
                        let _ = this.update(cx, |this, cx| {
                            if this.build.run_seq != seq {
                                return;
                            }
                            this.build.cancel_tx = None;
                            this.build.run_status = status;
                            cx.notify();
                        });
                        return;
                    }
                }
            }
        })
        .detach();
    }
}

enum BuildStreamEvent {
    Line(BuildOutputLine),
    Finished(BuildRunStatus),
}

fn append_output_lines(buf: &mut Vec<BuildOutputLine>, lines: Vec<BuildOutputLine>) {
    buf.extend(lines);
    if buf.len() > MAX_BUILD_OUTPUT_LINES {
        let excess = buf.len() - MAX_BUILD_OUTPUT_LINES;
        buf.drain(0..excess);
    }
}

fn build_tokio_command(spec: &BuildCommandSpec) -> Command {
    #[cfg_attr(not(windows), allow(unused_mut))]
    let mut cmd = match &spec.env {
        ExecutionEnv::Local => {
            let mut c = if cfg!(windows)
                && (spec.program.eq_ignore_ascii_case("mvn")
                    || spec.program.eq_ignore_ascii_case("npm")
                    || spec.program.eq_ignore_ascii_case("pnpm")
                    || spec.program.eq_ignore_ascii_case("yarn")
                    || spec.program.ends_with(".cmd")
                    || spec.program.ends_with(".bat"))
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
            for (k, v) in &spec.env_vars {
                c.env(k, v);
                if k == "JAVA_HOME"
                    && let Some(cur_path) = std::env::var_os("PATH")
                {
                    let mut paths = vec![std::path::PathBuf::from(v).join("bin")];
                    paths.extend(std::env::split_paths(&cur_path));
                    if let Ok(joined) = std::env::join_paths(paths) {
                        c.env("PATH", joined);
                    }
                }
            }
            c
        }
        ExecutionEnv::Wsl { distro } => {
            let mut c = Command::new("wsl.exe");
            c.arg("-d").arg(distro).arg("--cd").arg(&spec.cwd);
            // Run via login-compatible `env` when JAVA_HOME is overridden, prepending $JAVA_HOME/bin.
            if let Some((_, java_home)) = spec.env_vars.iter().find(|(k, _)| k == "JAVA_HOME") {
                c.arg("--exec")
                    .arg("sh")
                    .arg("-lc")
                    .arg("export JAVA_HOME=\"$1\"; export PATH=\"$JAVA_HOME/bin:$PATH\"; shift; exec \"$@\"")
                    .arg("_")
                    .arg(java_home)
                    .arg(&spec.program)
                    .args(&spec.args);
            } else {
                c.arg("--exec").arg(&spec.program).args(&spec.args);
            }
            c
        }
    };
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    cmd
}
