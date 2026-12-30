//! Session-level Iteration Orchestration ("会话 = 迭代"):
//! Upgrades any AIO session into an Orchestrator coordinating resident role sub-sessions
//! across configurable stages with hard `AutoAdvance` / `ManualGate` checkpoints, bounded
//! rework loops, and a zero-intrusion artifact directory (`<app_data_dir>/iterations/<sid>/`).

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use crate::roles::{
    BUILTIN_ROLE_ANALYST, BUILTIN_ROLE_IMPLEMENTER, BUILTIN_ROLE_REVIEWER, BUILTIN_ROLE_TESTER,
};

pub const TEMPLATE_STANDARD_DEV: &str = "standard_dev";
pub const TEMPLATE_QUICK_DEV_REVIEW: &str = "quick_dev_review";
pub const TEMPLATE_FOCUSED_REVIEW: &str = "focused_review";

const MAX_ARTIFACT_BYTES: usize = 512 * 1024;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GateMode {
    #[default]
    AutoAdvance,
    ManualGate,
}

impl GateMode {
    pub const fn label_zh(self) -> &'static str {
        match self {
            Self::AutoAdvance => "自动推进",
            Self::ManualGate => "人工确认",
        }
    }

    pub const fn toggle(self) -> Self {
        match self {
            Self::AutoAdvance => Self::ManualGate,
            Self::ManualGate => Self::AutoAdvance,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StageStatus {
    #[default]
    Pending,
    Running,
    WaitingGate,
    ReworkRequested,
    Completed,
    Skipped,
}

impl StageStatus {
    pub const fn label_zh(self) -> &'static str {
        match self {
            Self::Pending => "待执行",
            Self::Running => "进行中",
            Self::WaitingGate => "待人工确认",
            Self::ReworkRequested => "待返工",
            Self::Completed => "已完成",
            Self::Skipped => "已跳过",
        }
    }

    pub const fn is_terminal(self) -> bool {
        matches!(self, Self::Completed | Self::Skipped)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IterationStatus {
    #[default]
    Active,
    WaitingGate,
    Completed,
    Paused,
}

impl IterationStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::WaitingGate => "waiting_gate",
            Self::Completed => "completed",
            Self::Paused => "paused",
        }
    }

    pub fn from_db(raw: &str) -> Self {
        match raw {
            "waiting_gate" => Self::WaitingGate,
            "completed" => Self::Completed,
            "paused" => Self::Paused,
            _ => Self::Active,
        }
    }

    pub const fn label_zh(self) -> &'static str {
        match self {
            Self::Active => "推进中",
            Self::WaitingGate => "待确认闸门",
            Self::Completed => "已完成",
            Self::Paused => "已暂停",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StageVerdict {
    Pass,
    RequestChanges,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IterationStageSpec {
    pub id: &'static str,
    pub title: &'static str,
    pub role_id: &'static str,
    pub gate_mode: GateMode,
    pub max_reworks: u8,
    pub default_artifact: &'static str,
    pub rework_target_stage_id: Option<&'static str>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IterationTemplate {
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    pub stages: Vec<IterationStageSpec>,
}

pub fn builtin_iteration_templates() -> Vec<IterationTemplate> {
    vec![
        IterationTemplate {
            id: TEMPLATE_STANDARD_DEV,
            name: "标准研发闭环",
            description: "需求分析（人工确认）→ 工程开发 → 测试验证 → 代码评审（人工确认）",
            stages: vec![
                IterationStageSpec {
                    id: "analysis",
                    title: "需求分析",
                    role_id: BUILTIN_ROLE_ANALYST,
                    gate_mode: GateMode::ManualGate,
                    max_reworks: 2,
                    default_artifact: "01-spec.md",
                    rework_target_stage_id: None,
                },
                IterationStageSpec {
                    id: "implement",
                    title: "工程开发",
                    role_id: BUILTIN_ROLE_IMPLEMENTER,
                    gate_mode: GateMode::AutoAdvance,
                    max_reworks: 2,
                    default_artifact: "02-dev-summary.md",
                    rework_target_stage_id: None,
                },
                IterationStageSpec {
                    id: "test",
                    title: "测试验证",
                    role_id: BUILTIN_ROLE_TESTER,
                    gate_mode: GateMode::AutoAdvance,
                    max_reworks: 2,
                    default_artifact: "03-test-report.md",
                    rework_target_stage_id: Some("implement"),
                },
                IterationStageSpec {
                    id: "review",
                    title: "代码评审",
                    role_id: BUILTIN_ROLE_REVIEWER,
                    gate_mode: GateMode::ManualGate,
                    max_reworks: 2,
                    default_artifact: "04-review.md",
                    rework_target_stage_id: Some("implement"),
                },
            ],
        },
        IterationTemplate {
            id: TEMPLATE_QUICK_DEV_REVIEW,
            name: "快速开发评审",
            description: "工程开发（自动推进）→ 代码评审（人工确认）",
            stages: vec![
                IterationStageSpec {
                    id: "implement",
                    title: "工程开发",
                    role_id: BUILTIN_ROLE_IMPLEMENTER,
                    gate_mode: GateMode::AutoAdvance,
                    max_reworks: 2,
                    default_artifact: "01-dev-summary.md",
                    rework_target_stage_id: None,
                },
                IterationStageSpec {
                    id: "review",
                    title: "代码评审",
                    role_id: BUILTIN_ROLE_REVIEWER,
                    gate_mode: GateMode::ManualGate,
                    max_reworks: 2,
                    default_artifact: "02-review.md",
                    rework_target_stage_id: Some("implement"),
                },
            ],
        },
        IterationTemplate {
            id: TEMPLATE_FOCUSED_REVIEW,
            name: "专项代码评审",
            description: "独立第二视角只读评审（人工确认）",
            stages: vec![IterationStageSpec {
                id: "review",
                title: "代码评审",
                role_id: BUILTIN_ROLE_REVIEWER,
                gate_mode: GateMode::ManualGate,
                max_reworks: 1,
                default_artifact: "01-review.md",
                rework_target_stage_id: None,
            }],
        },
    ]
}

pub fn iteration_template_by_id(id: &str) -> Option<IterationTemplate> {
    builtin_iteration_templates()
        .into_iter()
        .find(|t| t.id == id)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IterationStageState {
    pub id: String,
    pub title: String,
    pub role_id: String,
    #[serde(default)]
    pub gate_mode: GateMode,
    #[serde(default = "default_max_reworks")]
    pub max_reworks: u8,
    #[serde(default)]
    pub rework_count: u8,
    #[serde(default)]
    pub status: StageStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sub_session_id: Option<String>,
    #[serde(default)]
    pub default_artifact: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rework_target_stage_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub artifact_files: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_feedback: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<String>,
}

fn default_max_reworks() -> u8 {
    2
}

fn default_round_number() -> u32 {
    1
}

fn default_iter_loop_enabled() -> bool {
    true
}

/// Archived summary of a completed business iteration round before looping into Round `N + 1`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IterationRoundSummary {
    pub round: u32,
    pub goal: String,
    pub completed_at: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub artifact_files: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IterationState {
    pub session_id: String,
    pub template_id: String,
    pub goal: String,
    pub status: IterationStatus,
    pub active_stage_index: usize,
    #[serde(default = "default_round_number")]
    pub round: u32,
    #[serde(default = "default_iter_loop_enabled")]
    pub loop_enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_round_entry_stage_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub round_history: Vec<IterationRoundSummary>,
    pub stages: Vec<IterationStageState>,
    pub artifacts_dir: String,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum PersistedStagesBlob {
    V2 {
        stages: Vec<IterationStageState>,
        #[serde(default = "default_round_number")]
        round: u32,
        #[serde(default = "default_iter_loop_enabled")]
        loop_enabled: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        next_round_entry_stage_id: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        round_history: Vec<IterationRoundSummary>,
    },
    LegacyArray(Vec<IterationStageState>),
}

pub(crate) fn encode_iteration_stages_blob(iter: &IterationState) -> Result<String> {
    let blob = PersistedStagesBlob::V2 {
        stages: iter.stages.clone(),
        round: iter.round,
        loop_enabled: iter.loop_enabled,
        next_round_entry_stage_id: iter.next_round_entry_stage_id.clone(),
        round_history: iter.round_history.clone(),
    };
    Ok(serde_json::to_string(&blob)?)
}

pub(crate) struct DecodedIterationStages {
    pub stages: Vec<IterationStageState>,
    pub round: u32,
    pub loop_enabled: bool,
    pub next_round_entry_stage_id: Option<String>,
    pub round_history: Vec<IterationRoundSummary>,
}

pub(crate) fn decode_iteration_stages_blob(
    raw: &str,
) -> serde_json::Result<DecodedIterationStages> {
    match serde_json::from_str::<PersistedStagesBlob>(raw)? {
        PersistedStagesBlob::V2 {
            stages,
            round,
            loop_enabled,
            next_round_entry_stage_id,
            round_history,
        } => Ok(DecodedIterationStages {
            stages,
            round: round.max(1),
            loop_enabled,
            next_round_entry_stage_id,
            round_history,
        }),
        PersistedStagesBlob::LegacyArray(stages) => Ok(DecodedIterationStages {
            stages,
            round: 1,
            loop_enabled: true,
            next_round_entry_stage_id: None,
            round_history: Vec::new(),
        }),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StageAdvanceOutcome {
    /// Stage passed and auto-advanced to the next stage index.
    AdvancedTo { next_stage_index: usize },
    /// Stage passed and is now paused at a `ManualGate` waiting for user approval.
    WaitingManualGate { stage_index: usize },
    /// Stage requested changes and routed back to an earlier stage within `max_reworks`.
    ReworkRouted {
        from_stage_index: usize,
        target_stage_index: usize,
        rework_count: u8,
        max_reworks: u8,
    },
    /// Rework count exceeded `max_reworks` (or no earlier stage exists); paused for human裁决.
    ReworkLimitPaused {
        stage_index: usize,
        rework_count: u8,
        max_reworks: u8,
    },
    /// Final stage passed; entire iteration is complete.
    IterationCompleted,
}

impl IterationState {
    pub fn new_from_workflow(
        session_id: impl Into<String>,
        workflow: &crate::workflows::WorkflowMeta,
        goal: impl Into<String>,
        artifacts_dir: &Path,
    ) -> Result<Self> {
        if workflow.stages.is_empty() {
            bail!("流程 `{}` 未配置任何阶段", workflow.id);
        }
        let now = chrono::Utc::now().to_rfc3339();
        let stages = workflow
            .stages
            .iter()
            .map(|spec| IterationStageState {
                id: spec.id.clone(),
                title: spec.title.clone(),
                role_id: spec.role_id.clone(),
                gate_mode: spec.gate_mode,
                max_reworks: spec.max_reworks,
                rework_count: 0,
                status: StageStatus::Pending,
                sub_session_id: None,
                default_artifact: spec.default_artifact.clone(),
                rework_target_stage_id: spec.rework_target_stage_id.clone(),
                artifact_files: Vec::new(),
                summary: None,
                last_feedback: None,
                started_at: None,
                finished_at: None,
            })
            .collect();
        Ok(Self {
            session_id: session_id.into(),
            template_id: workflow.id.clone(),
            goal: goal.into(),
            status: IterationStatus::Active,
            active_stage_index: 0,
            round: 1,
            loop_enabled: workflow.loop_enabled,
            next_round_entry_stage_id: workflow.next_round_entry_stage_id.clone(),
            round_history: Vec::new(),
            stages,
            artifacts_dir: artifacts_dir.to_string_lossy().into_owned(),
            created_at: now.clone(),
            updated_at: now,
        })
    }

    pub fn new_from_template(
        session_id: impl Into<String>,
        template_id: &str,
        goal: impl Into<String>,
        artifacts_dir: &Path,
    ) -> Result<Self> {
        let template = iteration_template_by_id(template_id)
            .ok_or_else(|| anyhow::anyhow!("未知的迭代流程模板: {template_id}"))?;
        let now = chrono::Utc::now().to_rfc3339();
        let stages = template
            .stages
            .into_iter()
            .map(|spec| IterationStageState {
                id: spec.id.to_owned(),
                title: spec.title.to_owned(),
                role_id: spec.role_id.to_owned(),
                gate_mode: spec.gate_mode,
                max_reworks: spec.max_reworks,
                rework_count: 0,
                status: StageStatus::Pending,
                sub_session_id: None,
                default_artifact: spec.default_artifact.to_owned(),
                rework_target_stage_id: spec.rework_target_stage_id.map(str::to_owned),
                artifact_files: Vec::new(),
                summary: None,
                last_feedback: None,
                started_at: None,
                finished_at: None,
            })
            .collect();
        Ok(Self {
            session_id: session_id.into(),
            template_id: template.id.to_owned(),
            goal: goal.into().trim().to_owned(),
            status: IterationStatus::Active,
            active_stage_index: 0,
            round: 1,
            loop_enabled: true,
            next_round_entry_stage_id: None,
            round_history: Vec::new(),
            stages,
            artifacts_dir: artifacts_dir.to_string_lossy().into_owned(),
            created_at: now.clone(),
            updated_at: now,
        })
    }

    pub fn active_stage(&self) -> Option<&IterationStageState> {
        self.stages.get(self.active_stage_index)
    }

    pub fn waiting_gate_stage_index(&self) -> Option<usize> {
        self.stages
            .iter()
            .position(|s| s.status == StageStatus::WaitingGate)
    }

    pub fn resolve_stage_index(&self, stage_ref: Option<&str>) -> Result<usize> {
        let Some(raw) = stage_ref.map(str::trim).filter(|s| !s.is_empty()) else {
            if self.active_stage_index < self.stages.len() {
                return Ok(self.active_stage_index);
            }
            bail!("当前迭代没有活跃阶段");
        };
        if let Ok(idx) = raw.parse::<usize>()
            && idx < self.stages.len()
        {
            return Ok(idx);
        }
        if let Some(pos) = self.stages.iter().position(|s| {
            s.id.eq_ignore_ascii_case(raw)
                || s.role_id.eq_ignore_ascii_case(raw)
                || s.title == raw
        }) {
            return Ok(pos);
        }
        bail!("未找到匹配的迭代阶段: {raw}");
    }

    pub fn mark_stage_dispatched(&mut self, stage_idx: usize, sub_session_id: String) -> Result<()> {
        let now = chrono::Utc::now().to_rfc3339();
        let stage = self
            .stages
            .get_mut(stage_idx)
            .ok_or_else(|| anyhow::anyhow!("阶段索引越界: {stage_idx}"))?;
        stage.sub_session_id = Some(sub_session_id);
        stage.status = StageStatus::Running;
        stage.started_at = Some(now.clone());
        stage.finished_at = None;
        self.active_stage_index = stage_idx;
        self.status = IterationStatus::Active;
        self.updated_at = now;
        Ok(())
    }

    pub fn set_stage_gate_mode(&mut self, stage_idx: usize, gate_mode: GateMode) -> Result<()> {
        let stage = self
            .stages
            .get_mut(stage_idx)
            .ok_or_else(|| anyhow::anyhow!("阶段索引越界: {stage_idx}"))?;
        stage.gate_mode = gate_mode;
        self.updated_at = chrono::Utc::now().to_rfc3339();
        Ok(())
    }

    pub fn record_artifact(&mut self, stage_idx: usize, artifact_name: &str) {
        if let Some(stage) = self.stages.get_mut(stage_idx)
            && !stage.artifact_files.iter().any(|f| f == artifact_name)
        {
            stage.artifact_files.push(artifact_name.to_owned());
            self.updated_at = chrono::Utc::now().to_rfc3339();
        }
    }

    pub fn apply_stage_verdict(
        &mut self,
        stage_idx: usize,
        verdict: StageVerdict,
        summary: Option<String>,
        artifact_files: Vec<String>,
        feedback: Option<String>,
    ) -> Result<StageAdvanceOutcome> {
        if stage_idx >= self.stages.len() {
            bail!("阶段索引越界: {stage_idx}");
        }
        let now = chrono::Utc::now().to_rfc3339();
        {
            let stage = &mut self.stages[stage_idx];
            if let Some(s) = summary.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()) {
                stage.summary = Some(s);
            }
            if let Some(fb) = feedback
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                stage.last_feedback = Some(fb.to_owned());
            }
            for file in artifact_files {
                let clean = sanitize_artifact_name(&file)?;
                if !stage.artifact_files.iter().any(|existing| existing == &clean) {
                    stage.artifact_files.push(clean);
                }
            }
            stage.finished_at = Some(now.clone());
        }

        let outcome = match verdict {
            StageVerdict::Pass => {
                let gate_mode = self.stages[stage_idx].gate_mode;
                if gate_mode == GateMode::ManualGate {
                    self.stages[stage_idx].status = StageStatus::WaitingGate;
                    self.active_stage_index = stage_idx;
                    self.status = IterationStatus::WaitingGate;
                    StageAdvanceOutcome::WaitingManualGate {
                        stage_index: stage_idx,
                    }
                } else {
                    self.stages[stage_idx].status = StageStatus::Completed;
                    self.advance_after_completion(stage_idx)
                }
            }
            StageVerdict::RequestChanges => {
                let (rework_count, max_reworks) = {
                    let st = &mut self.stages[stage_idx];
                    st.rework_count = st.rework_count.saturating_add(1);
                    (st.rework_count, st.max_reworks)
                };
                let target_idx = self.default_rework_target(stage_idx);
                if rework_count <= max_reworks
                    && let Some(target) = target_idx
                {
                    let fb = feedback
                        .map(|s| s.trim().to_owned())
                        .filter(|s| !s.is_empty());
                    self.stages[target].status = StageStatus::ReworkRequested;
                    if let Some(fb) = fb {
                        self.stages[target].last_feedback = Some(fb);
                    }
                    for s in &mut self.stages[target + 1..=stage_idx] {
                        s.status = StageStatus::Pending;
                    }
                    self.active_stage_index = target;
                    self.status = IterationStatus::Active;
                    StageAdvanceOutcome::ReworkRouted {
                        from_stage_index: stage_idx,
                        target_stage_index: target,
                        rework_count,
                        max_reworks,
                    }
                } else {
                    self.stages[stage_idx].status = StageStatus::WaitingGate;
                    self.active_stage_index = stage_idx;
                    self.status = IterationStatus::WaitingGate;
                    StageAdvanceOutcome::ReworkLimitPaused {
                        stage_index: stage_idx,
                        rework_count,
                        max_reworks,
                    }
                }
            }
        };
        self.updated_at = now;
        Ok(outcome)
    }

    pub fn approve_gate(&mut self, comment: Option<String>) -> Result<StageAdvanceOutcome> {
        let stage_idx = self
            .waiting_gate_stage_index()
            .unwrap_or(self.active_stage_index);
        if stage_idx >= self.stages.len() {
            bail!("当前没有等待确认的阶段");
        }
        let now = chrono::Utc::now().to_rfc3339();
        let stage = &mut self.stages[stage_idx];
        stage.status = StageStatus::Completed;
        stage.finished_at = Some(now.clone());
        if let Some(c) = comment.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()) {
            stage.last_feedback = Some(c);
        }
        let outcome = self.advance_after_completion(stage_idx);
        self.updated_at = now;
        Ok(outcome)
    }

    pub fn reject_gate(
        &mut self,
        feedback: String,
        explicit_target: Option<usize>,
    ) -> Result<usize> {
        let stage_idx = self
            .waiting_gate_stage_index()
            .unwrap_or(self.active_stage_index);
        if stage_idx >= self.stages.len() {
            bail!("当前没有可打回的阶段");
        }
        let target = explicit_target
            .filter(|&i| i <= stage_idx)
            .or_else(|| self.default_rework_target(stage_idx))
            .unwrap_or(stage_idx);
        let fb = feedback.trim().to_owned();
        self.stages[target].status = StageStatus::ReworkRequested;
        if !fb.is_empty() {
            self.stages[target].last_feedback = Some(fb);
        }
        self.stages[target].rework_count = self.stages[target].rework_count.saturating_add(1);
        for s in &mut self.stages[target + 1..=stage_idx] {
            s.status = StageStatus::Pending;
        }
        self.active_stage_index = target;
        self.status = IterationStatus::Active;
        self.updated_at = chrono::Utc::now().to_rfc3339();
        Ok(target)
    }

    pub fn skip_active_stage(&mut self) -> Result<StageAdvanceOutcome> {
        let stage_idx = self
            .waiting_gate_stage_index()
            .unwrap_or(self.active_stage_index);
        if stage_idx >= self.stages.len() {
            bail!("当前没有可跳过的阶段");
        }
        let now = chrono::Utc::now().to_rfc3339();
        self.stages[stage_idx].status = StageStatus::Skipped;
        self.stages[stage_idx].finished_at = Some(now.clone());
        let outcome = self.advance_after_completion(stage_idx);
        self.updated_at = now;
        Ok(outcome)
    }

    fn advance_after_completion(&mut self, completed_idx: usize) -> StageAdvanceOutcome {
        if let Some(next_idx) = self
            .stages
            .iter()
            .enumerate()
            .skip(completed_idx + 1)
            .find(|(_, s)| !s.status.is_terminal())
            .map(|(i, _)| i)
        {
            self.active_stage_index = next_idx;
            self.status = IterationStatus::Active;
            StageAdvanceOutcome::AdvancedTo {
                next_stage_index: next_idx,
            }
        } else {
            self.active_stage_index = self.stages.len().saturating_sub(1);
            self.status = IterationStatus::Completed;
            StageAdvanceOutcome::IterationCompleted
        }
    }

    /// Archives the current round into `round_history` and starts Round `N + 1` of the
    /// business iteration Loop, keeping all resident role sub-sessions alive so roles retain
    /// full prior-round context.
    pub fn start_next_round(
        &mut self,
        next_goal: Option<String>,
        feedback: Option<String>,
        entry_stage_ref: Option<&str>,
    ) -> Result<usize> {
        if self.stages.is_empty() {
            bail!("当前流程未配置任何阶段");
        }
        let now = chrono::Utc::now().to_rfc3339();
        let mut collected_artifacts = Vec::new();
        let mut stage_summaries = Vec::new();
        for st in &self.stages {
            for f in &st.artifact_files {
                if !collected_artifacts.contains(f) {
                    collected_artifacts.push(f.clone());
                }
            }
            if let Some(s) = st.summary.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                stage_summaries.push(format!("{}: {s}", st.title));
            }
        }
        self.round_history.push(IterationRoundSummary {
            round: self.round,
            goal: self.goal.clone(),
            completed_at: now.clone(),
            artifact_files: collected_artifacts,
            summary: (!stage_summaries.is_empty()).then(|| stage_summaries.join("；")),
        });

        let entry_idx = match entry_stage_ref
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or(self.next_round_entry_stage_id.as_deref())
        {
            Some(ref_str) => self.resolve_stage_index(Some(ref_str)).unwrap_or(0),
            None => 0,
        };

        self.round = self.round.saturating_add(1);
        if let Some(g) = next_goal
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
        {
            self.goal = g;
        }
        let clean_feedback = feedback
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());

        for (i, st) in self.stages.iter_mut().enumerate() {
            st.rework_count = 0;
            st.summary = None;
            st.started_at = None;
            st.finished_at = None;
            st.last_feedback = None;
            if i < entry_idx {
                st.status = StageStatus::Skipped;
            } else {
                st.status = StageStatus::Pending;
            }
        }
        if let Some(fb) = clean_feedback {
            self.stages[entry_idx].last_feedback = Some(fb);
        }
        self.active_stage_index = entry_idx;
        self.status = IterationStatus::Active;
        self.updated_at = now;
        Ok(entry_idx)
    }

    /// Resolves the rework target stage index for `stage_idx`, preferring an explicit
    /// `rework_target_stage_id` (if valid and `<= stage_idx`), then the nearest preceding
    /// `implementer` stage, and finally the immediately preceding stage.
    pub fn default_rework_target(&self, stage_idx: usize) -> Option<usize> {
        if let Some(explicit_id) = self
            .stages
            .get(stage_idx)
            .and_then(|s| s.rework_target_stage_id.as_deref())
            && let Some(pos) = self
                .stages
                .iter()
                .position(|s| s.id.eq_ignore_ascii_case(explicit_id))
            && pos <= stage_idx
        {
            return Some(pos);
        }
        if stage_idx == 0 {
            return None;
        }
        self.stages[..stage_idx]
            .iter()
            .rposition(|s| s.role_id == BUILTIN_ROLE_IMPLEMENTER)
            .or(Some(stage_idx - 1))
    }
}

/// Validates a flat artifact filename (`01-spec.md`, `review-notes.md`) inside `<artifacts_dir>`.
pub fn sanitize_artifact_name(raw: &str) -> Result<String> {
    let name = raw.trim();
    if name.is_empty() || name.len() > 96 {
        bail!("产物文件名不能为空且长度不能超过 96");
    }
    if name.contains('/') || name.contains('\\') || name.contains("..") || name.starts_with('.') {
        bail!("产物文件名不允许包含路径分隔符或相对路径: {raw}");
    }
    if !name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    {
        bail!("产物文件名仅支持字母、数字、点、短横线与下划线: {raw}");
    }
    Ok(name.to_owned())
}

pub fn read_iteration_artifact(artifacts_dir: &Path, name: &str) -> Result<String> {
    let clean = sanitize_artifact_name(name)?;
    let path = artifacts_dir.join(&clean);
    if !path.is_file() {
        bail!("产物文件不存在: {clean}");
    }
    fs::read_to_string(&path).with_context(|| format!("读取产物文件失败: {}", path.display()))
}

pub fn write_iteration_artifact(
    artifacts_dir: &Path,
    name: &str,
    content: &str,
) -> Result<PathBuf> {
    let clean = sanitize_artifact_name(name)?;
    if content.len() > MAX_ARTIFACT_BYTES {
        bail!(
            "产物文件体积超过上限（最大 {} KB）",
            MAX_ARTIFACT_BYTES / 1024
        );
    }
    fs::create_dir_all(artifacts_dir)
        .with_context(|| format!("创建迭代产物目录失败: {}", artifacts_dir.display()))?;
    let path = artifacts_dir.join(&clean);
    let tmp = artifacts_dir.join(format!(".{clean}.tmp.{}", uuid::Uuid::new_v4().simple()));
    fs::write(&tmp, content)?;
    fs::rename(&tmp, &path).or_else(|_| {
        let res = fs::write(&path, content);
        let _ = fs::remove_file(&tmp);
        res.with_context(|| format!("写入迭代产物失败: {}", path.display()))
    })?;
    Ok(path)
}

/// Lists all artifact filenames currently saved in `artifacts_dir`.
pub fn list_iteration_artifacts(artifacts_dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    if let Ok(entries) = fs::read_dir(artifacts_dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_file()
                && let Some(name) = p.file_name().and_then(|n| n.to_str())
                && !name.starts_with('.')
            {
                out.push(name.to_owned());
            }
        }
    }
    out.sort();
    out
}

/// Builds the hidden `<iteration_orchestration>` context block injected onto the Orchestrator
/// session's `wire_text` so it always sees live stage status, gates, and `aio_iter_*` MCP tools.
pub fn build_iteration_orchestrator_context(iter: &IterationState) -> String {
    let mut out = String::from("<iteration_orchestration>\n");
    out.push_str(&format!(
        "当前会话已开启**会话级迭代编排**（流程：`{}` · 第 {} 轮{} · 状态：{}）\n",
        iter.template_id,
        iter.round,
        if iter.loop_enabled { " · 迭代闭环 Loop" } else { "" },
        iter.status.label_zh()
    ));
    if !iter.goal.is_empty() {
        out.push_str(&format!("迭代目标：{}\n", iter.goal));
    }
    out.push_str(&format!("产物目录（零侵入仓库）：`{}`\n\n", iter.artifacts_dir));
    out.push_str("## 阶段流水线\n");
    for (idx, st) in iter.stages.iter().enumerate() {
        let marker = if idx == iter.active_stage_index {
            "▶"
        } else {
            "-"
        };
        let sub_tag = st
            .sub_session_id
            .as_deref()
            .map(|id| format!(" · 子会话 `{}`", &id[..id.len().min(8)]))
            .unwrap_or_default();
        let artifacts = if st.artifact_files.is_empty() {
            String::new()
        } else {
            format!(" · 产物 [{}]", st.artifact_files.join(", "))
        };
        let rework_note = st
            .rework_target_stage_id
            .as_deref()
            .map(|t| format!(" · 打回→`{t}`"))
            .unwrap_or_default();
        out.push_str(&format!(
            "{marker} [{idx}] {} (`{}` · 角色 `{}` · {} · 闸门: {} · 返工 {}/{}{}){}{}\n",
            st.title,
            st.id,
            st.role_id,
            st.status.label_zh(),
            st.gate_mode.label_zh(),
            st.rework_count,
            st.max_reworks,
            rework_note,
            sub_tag,
            artifacts
        ));
        if let Some(fb) = &st.last_feedback {
            out.push_str(&format!("    最近意见：{fb}\n"));
        }
    }
    out.push_str(
        "\n## 编排协作工具（通过 `aio_workbench` MCP 调用）\n\
         - `aio_iter_status`：刷新当前迭代全阶段状态与产物列表\n\
         - `aio_iter_dispatch_stage`：向指定阶段的常驻角色子会话派发任务（自动复用上下文）\n\
         - `aio_iter_inspect_stage`：查看指定阶段子会话的最新回复与运行状态\n\
         - `aio_iter_advance`：提交阶段结论（`pass` / `request_changes`）并触发闸门或有限返工\n\
         - `aio_iter_read_artifact` / `aio_iter_write_artifact`：读写迭代产物文件\n\
         > 遇 `人工确认` 闸门挂起（`WaitingGate`）或返工达到上限时，立即向用户清晰汇报阶段交付物与决策要点，等待用户在右侧「迭代」面板点击确认或打回。\n\
         </iteration_orchestration>",
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iteration_state_machine_enforces_manual_gates_auto_advance_and_rework_limit() {
        let tmp = tempfile::tempdir().unwrap();
        let mut iter = IterationState::new_from_template(
            "sess-1",
            TEMPLATE_STANDARD_DEV,
            "实现文件化角色与迭代编排",
            tmp.path(),
        )
        .unwrap();
        assert_eq!(iter.stages.len(), 4);
        assert_eq!(iter.active_stage_index, 0);

        // Stage 0 (analysis, ManualGate): pass -> WaitingManualGate
        iter.mark_stage_dispatched(0, "sub-analyst".into()).unwrap();
        let out0 = iter
            .apply_stage_verdict(
                0,
                StageVerdict::Pass,
                Some("规格已完成".into()),
                vec!["01-spec.md".into()],
                None,
            )
            .unwrap();
        assert_eq!(
            out0,
            StageAdvanceOutcome::WaitingManualGate { stage_index: 0 }
        );
        assert_eq!(iter.status, IterationStatus::WaitingGate);

        // User approves gate -> advances to stage 1 (implement, AutoAdvance)
        let approved = iter.approve_gate(Some("同意方案".into())).unwrap();
        assert_eq!(approved, StageAdvanceOutcome::AdvancedTo { next_stage_index: 1 });
        assert_eq!(iter.active_stage_index, 1);

        // Stage 1 (implement, AutoAdvance): pass -> auto-advances to stage 2 (test)
        let out1 = iter
            .apply_stage_verdict(1, StageVerdict::Pass, None, vec!["02-dev-summary.md".into()], None)
            .unwrap();
        assert_eq!(out1, StageAdvanceOutcome::AdvancedTo { next_stage_index: 2 });

        // Stage 2 (test): RequestChanges #1 -> routes back to implement (stage 1)
        let rw1 = iter
            .apply_stage_verdict(
                2,
                StageVerdict::RequestChanges,
                Some("边界用例失败".into()),
                vec![],
                Some("修复空输入 panic".into()),
            )
            .unwrap();
        assert_eq!(
            rw1,
            StageAdvanceOutcome::ReworkRouted {
                from_stage_index: 2,
                target_stage_index: 1,
                rework_count: 1,
                max_reworks: 2,
            }
        );
        assert_eq!(iter.active_stage_index, 1);
        assert_eq!(iter.stages[1].status, StageStatus::ReworkRequested);

        // Rework #2 -> still allowed; Rework #3 -> exceeds max_reworks (2) -> pauses at WaitingGate!
        let _ = iter.apply_stage_verdict(2, StageVerdict::RequestChanges, None, vec![], None).unwrap();
        let rw3 = iter
            .apply_stage_verdict(2, StageVerdict::RequestChanges, None, vec![], None)
            .unwrap();
        assert_eq!(
            rw3,
            StageAdvanceOutcome::ReworkLimitPaused {
                stage_index: 2,
                rework_count: 3,
                max_reworks: 2,
            }
        );
        assert_eq!(iter.status, IterationStatus::WaitingGate);
    }

    #[test]
    fn artifacts_read_write_and_reject_path_traversal() {
        let tmp = tempfile::tempdir().unwrap();
        let path = write_iteration_artifact(tmp.path(), "01-spec.md", "# Spec\nOK").unwrap();
        assert!(path.is_file());
        assert_eq!(
            read_iteration_artifact(tmp.path(), "01-spec.md").unwrap(),
            "# Spec\nOK"
        );
        assert_eq!(list_iteration_artifacts(tmp.path()), vec!["01-spec.md".to_string()]);
        assert!(write_iteration_artifact(tmp.path(), "../evil.md", "x").is_err());
        assert!(read_iteration_artifact(tmp.path(), "/etc/passwd").is_err());
    }
}
