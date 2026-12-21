//! IDEA-style right-side Maven / Build tool window, Build Tools settings modal,
//! and bottom streaming Build Output panel for `CodeWorkbenchView`.

pub mod actions;
pub mod output_panel;
pub mod panel;
pub mod run_widget;
pub mod settings_modal;

use std::collections::HashSet;

use aio_code::{
    BuildCommandSpec, BuildConfigStore, BuildErrorLoc, BuildKind, BuildProject,
    CURRENT_FILE_CONFIG_ID, NodePackageManager, RunConfigKind, RunConfigStore, RunConfiguration,
    ToolchainCandidate, WorkspaceBuildConfig, WorkspaceToolchainProbe,
};
use aio_platform::Database;
use gpui::{App, AppContext as _, Entity, Window};
use gpui_component::input::InputState;

use crate::theme::{ACCENT_AMBER, ACCENT_BLUE, ACCENT_GREEN, TEXT_SECONDARY};

pub const CODE_RIGHT_RAIL_WIDTH: f32 = 40.0;
pub const CODE_BUILD_PANEL_WIDTH: f32 = 280.0;
pub const MAX_BUILD_OUTPUT_LINES: usize = 4_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BuildRunStatus {
    #[default]
    Idle,
    Running,
    Succeeded {
        elapsed_ms: u64,
    },
    Failed {
        exit_code: Option<i32>,
        elapsed_ms: u64,
    },
    Cancelled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BuildSettingsField {
    MavenExec,
    MavenSettings,
    MavenLocalRepo,
    JavaHome,
    GoExec,
    PythonExec,
    CargoExec,
}

#[derive(Debug, Clone)]
pub struct BuildOutputLine {
    pub text: String,
    pub is_stderr: bool,
    pub error_loc: Option<BuildErrorLoc>,
}

pub struct BuildState {
    pub panel_open: bool,
    pub panel_width: f32,
    pub output_open: bool,
    pub output_height: f32,

    pub config_store: BuildConfigStore,
    pub active_config: WorkspaceBuildConfig,

    // IDEA Run Widget & Run Configurations state
    pub run_store: RunConfigStore,
    pub run_configs: Vec<RunConfiguration>,
    pub selected_run_id: Option<String>,
    pub editing_run_id: Option<String>,
    pub editing_run_kind: RunConfigKind,
    pub run_name_input: Entity<InputState>,
    pub run_target_input: Entity<InputState>,
    pub run_wd_input: Entity<InputState>,
    pub run_profiles_input: Entity<InputState>,
    pub run_vm_input: Entity<InputState>,
    pub run_args_input: Entity<InputState>,
    pub run_env_input: Entity<InputState>,

    pub projects: Vec<BuildProject>,
    pub loading: bool,
    pub discover_seq: u64,
    pub collapsed_projects: HashSet<String>,
    pub collapsed_sections: HashSet<String>,

    pub toolchain_probe: Option<WorkspaceToolchainProbe>,
    pub toolchain_probing: bool,
    pub toolchain_probe_seq: u64,
    pub open_settings_dropdown: Option<BuildSettingsField>,
    pub custom_input_fields: HashSet<BuildSettingsField>,

    pub last_spec: Option<BuildCommandSpec>,
    pub run_status: BuildRunStatus,
    pub run_seq: u64,
    pub cancel_tx: Option<tokio::sync::oneshot::Sender<()>>,
    pub output_lines: Vec<BuildOutputLine>,

    // Build Tools settings modal inputs (draft state while dialog is open)
    pub maven_exec_input: Entity<InputState>,
    pub maven_settings_input: Entity<InputState>,
    pub maven_repo_input: Entity<InputState>,
    pub java_home_input: Entity<InputState>,
    pub maven_extra_input: Entity<InputState>,
    pub go_exec_input: Entity<InputState>,
    pub python_exec_input: Entity<InputState>,
    pub cargo_exec_input: Entity<InputState>,
    pub draft_node_pm: NodePackageManager,
    pub draft_skip_tests: bool,
    pub draft_offline: bool,
}

impl BuildState {
    pub fn new(db: &Database, window: &mut Window, cx: &mut App) -> Self {
        let config_store = BuildConfigStore::load(db);
        let run_store = RunConfigStore::load(db);
        let run_name_input = cx.new(|cx| InputState::new(window, cx).placeholder("配置名称"));
        let run_target_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("例如 com.example.DemoApplication 或 npm script / 命令")
        });
        let run_wd_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("相对工作空间目录（留空为根目录）")
        });
        let run_profiles_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("例如 dev 或 dev,local"));
        let run_vm_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("例如 -Xmx1g -Dfile.encoding=UTF-8")
        });
        let run_args_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("例如 --server.port=8081"));
        let run_env_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("KEY=VALUE，多项用分号 ; 分隔")
        });
        let maven_exec_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("留空自动探测 ./mvnw 或 mvn")
        });
        let maven_settings_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("例如 ~/.m2/settings.xml（留空使用 Maven 默认）")
        });
        let maven_repo_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("例如 ~/.m2/repository（留空使用默认）")
        });
        let java_home_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("例如 /usr/lib/jvm/java-17-openjdk（留空跟随环境）")
        });
        let maven_extra_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("例如 -T 1C -Denv=dev")
        });
        let go_exec_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("留空使用默认 go"));
        let python_exec_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("留空自动探测 .venv 或 python3")
        });
        let cargo_exec_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("留空使用默认 cargo"));

        Self {
            panel_open: false,
            panel_width: CODE_BUILD_PANEL_WIDTH,
            output_open: false,
            output_height: 248.0,
            config_store,
            active_config: WorkspaceBuildConfig::default(),
            run_store,
            run_configs: Vec::new(),
            selected_run_id: None,
            editing_run_id: None,
            editing_run_kind: RunConfigKind::SpringBoot,
            run_name_input,
            run_target_input,
            run_wd_input,
            run_profiles_input,
            run_vm_input,
            run_args_input,
            run_env_input,
            projects: Vec::new(),
            loading: false,
            discover_seq: 0,
            collapsed_projects: HashSet::new(),
            collapsed_sections: HashSet::new(),
            toolchain_probe: None,
            toolchain_probing: false,
            toolchain_probe_seq: 0,
            open_settings_dropdown: None,
            custom_input_fields: HashSet::new(),
            last_spec: None,
            run_status: BuildRunStatus::Idle,
            run_seq: 0,
            cancel_tx: None,
            output_lines: Vec::new(),
            maven_exec_input,
            maven_settings_input,
            maven_repo_input,
            java_home_input,
            maven_extra_input,
            go_exec_input,
            python_exec_input,
            cargo_exec_input,
            draft_node_pm: NodePackageManager::Auto,
            draft_skip_tests: false,
            draft_offline: false,
        }
    }

    pub fn clear_for_workspace(&mut self) {
        if let Some(tx) = self.cancel_tx.take() {
            let _ = tx.send(());
        }
        self.projects.clear();
        self.run_configs.clear();
        self.selected_run_id = None;
        self.editing_run_id = None;
        self.collapsed_projects.clear();
        self.collapsed_sections.clear();
        self.toolchain_probe = None;
        self.toolchain_probing = false;
        self.open_settings_dropdown = None;
        self.custom_input_fields.clear();
        self.last_spec = None;
        self.run_status = BuildRunStatus::Idle;
        self.output_lines.clear();
    }

    pub fn probed_candidates(&self, field: BuildSettingsField) -> &[ToolchainCandidate] {
        let Some(ref probe) = self.toolchain_probe else {
            return &[];
        };
        match field {
            BuildSettingsField::MavenExec => &probe.maven_executables,
            BuildSettingsField::MavenSettings => &probe.maven_settings_files,
            BuildSettingsField::MavenLocalRepo => &probe.maven_local_repos,
            BuildSettingsField::JavaHome => &probe.java_homes,
            BuildSettingsField::GoExec => &probe.go_executables,
            BuildSettingsField::PythonExec => &probe.python_executables,
            BuildSettingsField::CargoExec => &probe.cargo_executables,
        }
    }

    pub fn settings_input(&self, field: BuildSettingsField) -> &Entity<InputState> {
        match field {
            BuildSettingsField::MavenExec => &self.maven_exec_input,
            BuildSettingsField::MavenSettings => &self.maven_settings_input,
            BuildSettingsField::MavenLocalRepo => &self.maven_repo_input,
            BuildSettingsField::JavaHome => &self.java_home_input,
            BuildSettingsField::GoExec => &self.go_exec_input,
            BuildSettingsField::PythonExec => &self.python_exec_input,
            BuildSettingsField::CargoExec => &self.cargo_exec_input,
        }
    }

    pub fn is_running(&self) -> bool {
        matches!(self.run_status, BuildRunStatus::Running)
    }

    pub fn has_maven(&self) -> bool {
        self.projects.iter().any(|p| p.kind == BuildKind::Maven)
    }

    pub fn active_run_config(&self) -> Option<&RunConfiguration> {
        let sel = self.selected_run_id.as_deref()?;
        if sel == CURRENT_FILE_CONFIG_ID {
            return None;
        }
        self.run_configs.iter().find(|c| c.id == sel)
    }

    pub fn is_current_file_selected(&self) -> bool {
        self.selected_run_id.as_deref() == Some(CURRENT_FILE_CONFIG_ID)
    }
}

pub fn build_kind_color(kind: BuildKind) -> u32 {
    match kind {
        BuildKind::Maven => ACCENT_AMBER,
        BuildKind::Node => ACCENT_GREEN,
        BuildKind::Go => ACCENT_BLUE,
        BuildKind::Cargo => ACCENT_AMBER,
        BuildKind::Python => ACCENT_BLUE,
    }
}

pub fn output_line_color(line: &BuildOutputLine) -> u32 {
    let trimmed = line.text.trim();
    if trimmed.contains("BUILD SUCCESS") {
        ACCENT_GREEN
    } else if trimmed.starts_with("[ERROR]")
        || trimmed.contains("BUILD FAILURE")
        || trimmed.starts_with("error:")
        || trimmed.starts_with("error[")
        || (line.is_stderr && line.error_loc.is_some())
    {
        crate::theme::ACCENT_RED
    } else if trimmed.starts_with("[WARNING]") || trimmed.starts_with("warning:") {
        ACCENT_AMBER
    } else if trimmed.starts_with("[INFO]") {
        TEXT_SECONDARY
    } else {
        crate::theme::TEXT_PRIMARY
    }
}
