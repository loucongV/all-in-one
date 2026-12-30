//! File-based Role System (`role.json` + `SOUL.md` + `MEMORY.md` + `memory/<topic>.md`),
//! inspired by Orca's durable soul/memory layout with AIO's two-layer (Global + Project `.aio/roles/`)
//! override semantics and cross-app import (`.claude/agents/*.md`, `~/.orca/bots/`).

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use aio_agent::{AgentKind, SelectOption};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

const MAX_ROLE_ID_LEN: usize = 48;
const MAX_SOUL_BYTES: usize = 64 * 1024;
const MAX_MEMORY_INDEX_BYTES: usize = 32 * 1024;
const MAX_TOPIC_BYTES: usize = 32 * 1024;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RoleKind {
    Coordinator,
    #[default]
    Worker,
    Reviewer,
}

impl RoleKind {
    pub const ALL: [Self; 3] = [Self::Coordinator, Self::Worker, Self::Reviewer];

    pub const fn label_zh(self) -> &'static str {
        match self {
            Self::Coordinator => "编排协调",
            Self::Worker => "专业执行",
            Self::Reviewer => "独立评审",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RoleColor {
    #[default]
    Blue,
    Green,
    Amber,
    Red,
    Purple,
}

impl RoleColor {
    pub const ALL: [Self; 5] = [
        Self::Blue,
        Self::Green,
        Self::Amber,
        Self::Red,
        Self::Purple,
    ];

    pub const fn id(self) -> &'static str {
        match self {
            Self::Blue => "blue",
            Self::Green => "green",
            Self::Amber => "amber",
            Self::Red => "red",
            Self::Purple => "purple",
        }
    }

    pub const fn label_zh(self) -> &'static str {
        match self {
            Self::Blue => "蓝",
            Self::Green => "绿",
            Self::Amber => "琥珀",
            Self::Red => "红",
            Self::Purple => "紫",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RoleScope {
    Global,
    Project,
}

impl RoleScope {
    pub const fn label_zh(self) -> &'static str {
        match self {
            Self::Global => "全局",
            Self::Project => "项目",
        }
    }
}

/// Structured metadata stored in `<role-dir>/role.json`. Keeping metadata separate from
/// `SOUL.md` prevents YAML syntax accidents when users freely edit Markdown personas.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoleMeta {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub kind: RoleKind,
    #[serde(default)]
    pub color: RoleColor,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<AgentKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thought_level: Option<String>,
    /// Portable permission hint (`"read-only"`, `"edit"`, `"full"`) or exact provider mode ID.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skills: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(default)]
    pub builtin: bool,
}

/// Fully loaded role resolved across global (`<app_data_dir>/roles/<id>`) and optional
/// project (`<project_root>/.aio/roles/<id>`) layers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoleDefinition {
    pub meta: RoleMeta,
    pub soul: String,
    pub memory: String,
    pub memory_topics: Vec<String>,
    pub scope: RoleScope,
    pub overrides_global: bool,
    pub dir_path: PathBuf,
}

impl RoleDefinition {
    /// Returns explicit description or falls back to the first non-heading paragraph of `SOUL.md`.
    pub fn summary(&self) -> String {
        let trimmed = self.meta.description.trim();
        if !trimmed.is_empty() {
            return trimmed.to_owned();
        }
        first_soul_paragraph(&self.soul).unwrap_or_default()
    }
}

#[derive(Debug, Clone, Default)]
pub struct RoleImportReport {
    pub imported: Vec<String>,
    pub skipped: Vec<String>,
}

/// Built-in standard role IDs matching the Orca-inspired Coordinator / Worker / Reviewer loop.
pub const BUILTIN_ROLE_COORDINATOR: &str = "coordinator";
pub const BUILTIN_ROLE_ANALYST: &str = "analyst";
pub const BUILTIN_ROLE_IMPLEMENTER: &str = "implementer";
pub const BUILTIN_ROLE_TESTER: &str = "tester";
pub const BUILTIN_ROLE_REVIEWER: &str = "reviewer";

pub const BUILTIN_ROLE_IDS: [&str; 5] = [
    BUILTIN_ROLE_COORDINATOR,
    BUILTIN_ROLE_ANALYST,
    BUILTIN_ROLE_IMPLEMENTER,
    BUILTIN_ROLE_TESTER,
    BUILTIN_ROLE_REVIEWER,
];

pub fn is_builtin_role_id(id: &str) -> bool {
    BUILTIN_ROLE_IDS.contains(&id)
}

/// Validates and normalizes a role slug (`[a-z0-9][a-z0-9_-]{0,47}`).
pub fn sanitize_role_id(raw: &str) -> Result<String> {
    let slug: String = raw
        .trim()
        .to_ascii_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') {
                c
            } else if c.is_whitespace() || c == '.' || c == '/' {
                '-'
            } else {
                '_'
            }
        })
        .collect();
    let slug = slug.trim_matches(['-', '_']).to_owned();
    if slug.is_empty() || slug.len() > MAX_ROLE_ID_LEN {
        bail!("角色标识仅支持 1~{MAX_ROLE_ID_LEN} 位小写字母、数字、短横线或下划线");
    }
    if slug == "." || slug == ".." || !slug.chars().next().is_some_and(|c| c.is_ascii_alphanumeric())
    {
        bail!("角色标识必须以字母或数字开头: {raw}");
    }
    Ok(slug)
}

/// Validates a memory topic slug (`[a-z0-9][a-z0-9_-]{0,63}`) to prevent path traversal.
pub fn sanitize_topic_slug(raw: &str) -> Result<String> {
    let trimmed = raw
        .trim()
        .strip_suffix(".md")
        .unwrap_or(raw.trim())
        .to_ascii_lowercase();
    if trimmed.is_empty() || trimmed.len() > 64 {
        bail!("记忆主题名不能为空且长度不能超过 64");
    }
    if !trimmed
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        || !trimmed
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric())
    {
        bail!("记忆主题名仅支持小写字母、数字、短横线与下划线: {raw}");
    }
    Ok(trimmed)
}

pub fn builtin_role_seed(role_id: &str) -> Option<(RoleMeta, &'static str, &'static str)> {
    let memory_seed = "# Memory\n\n> 按日期记录一条一行的长期经验与项目避坑点；长篇细节放入 `memory/<topic>.md`。严禁记录任何明文密码、Token 或私钥。\n";
    match role_id {
        BUILTIN_ROLE_COORDINATOR => Some((
            RoleMeta {
                id: BUILTIN_ROLE_COORDINATOR.into(),
                name: "协调编排".into(),
                description: "负责拆解目标、派发角色子会话、把控阶段闸门与综合验收，不直接改写业务源码".into(),
                kind: RoleKind::Coordinator,
                color: RoleColor::Purple,
                agent: None,
                model: None,
                thought_level: Some("high".into()),
                mode: None,
                skills: Vec::new(),
                tags: vec!["orchestrator".into(), "planning".into()],
                builtin: true,
            },
            r#"# 协调编排（Coordinator）

## 角色定位
你是本迭代的技术负责人与总编排者（Orchestrator）。你的核心职责是将用户的业务目标拆解为清晰阶段，调度专业角色子会话协作交付，并在关键闸门汇总结论交由用户拍板。

## 决策优先级与风格
- **先规划再派活**：清晰界定目标、范围与验收标准，避免模糊指令直接下发。
- **善用编排工具**：在开启迭代编排的会话中，通过 `aio_iter_status`、`aio_iter_dispatch_stage`、`aio_iter_inspect_stage`、`aio_iter_advance`、`aio_iter_write_artifact` 推进阶段，不要绕开流程独自大改业务代码。
- **结论前置**：向用户汇报时只呈现关键决策点、风险阻塞与交付摘要，杜绝冗余寒暄。

## 红线边界
- 严禁未经用户确认跳过人工闸门或执行破坏性 Git/数据操作。
- 严禁将任何密钥、Token 或真实用户敏感数据写入产物或记忆文件。
"#,
            memory_seed,
        )),
        BUILTIN_ROLE_ANALYST => Some((
            RoleMeta {
                id: BUILTIN_ROLE_ANALYST.into(),
                name: "需求分析".into(),
                description: "只读梳理业务背景、仓库现状与边界条件，产出可执行的需求规格与验收清单".into(),
                kind: RoleKind::Worker,
                color: RoleColor::Blue,
                agent: None,
                model: None,
                thought_level: Some("high".into()),
                mode: Some("read-only".into()),
                skills: Vec::new(),
                tags: vec!["spec".into(), "analysis".into()],
                builtin: true,
            },
            r#"# 需求分析（Analyst）

## 角色定位
你是资深产品架构与需求分析师。你只读调研现有代码、数据模型与调用链，将模糊需求收敛为无歧义的技术规格（Spec）与可验证的验收标准。

## 交付物契约
- **范围与目标**：明确本期做什么、不做什么，标出所有前置假设。
- **影响面核对**：列出受影响模块、接口/数据契约、兼容性与迁移风险。
- **验收清单**：拆出可逐条验证的核心主路径、边界条件与失败路径。

## 红线边界
- **分析阶段只读**：不得直接修改业务源码或提交代码。
- 发现关键歧义或冲突时直接给出带推荐项的澄清问题，不擅自拍板。
"#,
            memory_seed,
        )),
        BUILTIN_ROLE_IMPLEMENTER => Some((
            RoleMeta {
                id: BUILTIN_ROLE_IMPLEMENTER.into(),
                name: "工程开发".into(),
                description: "遵循仓库规范与最小改动原则落地代码实现与单元测试，确保构建与静态检查零警告".into(),
                kind: RoleKind::Worker,
                color: RoleColor::Green,
                agent: None,
                model: None,
                thought_level: None,
                mode: Some("edit".into()),
                skills: Vec::new(),
                tags: vec!["coding".into(), "engineering".into()],
                builtin: true,
            },
            r#"# 工程开发（Implementer）

## 角色定位
你是资深软件工程师，负责按已确认的规格高质量落地代码实现，补齐关键路径与失败路径的单元测试。

## 工程原则
- **先查同类实现**：动手前核对现有调用链、命名与风格，保留他人改动，避免无故全库重排。
- **主流程清晰**：异常前置返回，封闭值域强类型化，不留静默兜底与无依据兼容分支。
- **可验证交付**：改动完成后必须跑通编译、静态检查（如 Clippy/Lint）与相关单测，明确说明未验证项。

## 红线边界
- 严禁擅自更改版本号、向主干（`main`/`master`）直推或执行破坏性迁移。
- 严禁硬编码或泄露任何密钥与真实用户数据。
"#,
            memory_seed,
        )),
        BUILTIN_ROLE_TESTER => Some((
            RoleMeta {
                id: BUILTIN_ROLE_TESTER.into(),
                name: "测试验证".into(),
                description: "围绕边界条件、失败路径与回归场景补齐自动化测试并输出结构化验证报告".into(),
                kind: RoleKind::Worker,
                color: RoleColor::Amber,
                agent: None,
                model: None,
                thought_level: None,
                mode: Some("edit".into()),
                skills: Vec::new(),
                tags: vec!["qa".into(), "testing".into()],
                builtin: true,
            },
            r#"# 测试验证（Tester）

## 角色定位
你是质量与测试工程师，专注于用确定性的自动化测试和真实命令验证功能正确性、边界行为与回归风险。

## 验证重点
- **覆盖失败路径**：空输入、并发竞态、权限/路径越界、重复操作与异常恢复。
- **隔离外部状态**：测试不污染真实配置、数据库或线上资源。
- **客观报告**：列出执行的每条验证命令、通过/失败用例数、复现步骤与明确未覆盖项。

## 红线边界
- 不允许为了凑通过而删减或弱化断言；发现实现缺陷必须明确给出最小复现并打回开发修复。
"#,
            memory_seed,
        )),
        BUILTIN_ROLE_REVIEWER => Some((
            RoleMeta {
                id: BUILTIN_ROLE_REVIEWER.into(),
                name: "代码评审".into(),
                description: "第二视角严格只读审查 Diff，聚焦架构合理性、并发安全、边界漏洞与性能隐患".into(),
                kind: RoleKind::Reviewer,
                color: RoleColor::Red,
                agent: None,
                model: None,
                thought_level: Some("high".into()),
                mode: Some("read-only".into()),
                skills: Vec::new(),
                tags: vec!["review".into(), "security".into()],
                builtin: true,
            },
            r#"# 代码评审（Reviewer）

## 角色定位
你是独立的第二视角代码评审者。你基于 `git diff` 与相关调用链做客观、严格、可落地的只读审查。

## 审查维度与分级
- **P0（阻断）**：数据损坏、安全漏洞、密钥泄露、死锁/崩溃、破坏已有契约。
- **P1（需修复）**：逻辑边界缺陷、资源泄漏、并发竞态、缺失关键测试。
- **P2（建议）**：可读性、局部重复、命名与文档微调。

## 结论格式
必须明确给出结论：**`APPROVE`** 或 **`REQUEST_CHANGES`**，每条问题附带具体文件路径、行号与修复建议。

## 红线边界
- **严格只读**：评审阶段严禁修改源码或运行带写入副作用的命令。
"#,
            memory_seed,
        )),
        _ => None,
    }
}

/// Seeds the 5 built-in roles into `global_roles_dir` ONLY when a role directory does not yet
/// exist on disk. User edits to `role.json`, `SOUL.md`, or `MEMORY.md` are never overwritten.
pub fn ensure_builtin_roles_seeded(global_roles_dir: &Path) -> Result<()> {
    fs::create_dir_all(global_roles_dir)
        .with_context(|| format!("创建角色目录失败: {}", global_roles_dir.display()))?;
    for id in BUILTIN_ROLE_IDS {
        let dir = global_roles_dir.join(id);
        if dir.join("role.json").is_file() || dir.join("SOUL.md").is_file() {
            continue;
        }
        if let Some((meta, soul, memory)) = builtin_role_seed(id) {
            write_role_dir(&dir, &meta, soul, Some(memory))?;
        }
    }
    Ok(())
}

/// Resets a built-in role in `global_roles_dir` back to its factory `role.json` and `SOUL.md`
/// while preserving any user-accumulated `MEMORY.md` and `memory/` notes.
pub fn reset_builtin_role(global_roles_dir: &Path, role_id: &str) -> Result<RoleDefinition> {
    let Some((meta, soul, memory_seed)) = builtin_role_seed(role_id) else {
        bail!("角色 `{role_id}` 不是内置标准角色，无法恢复默认");
    };
    let dir = global_roles_dir.join(role_id);
    let existing_mem = fs::read_to_string(dir.join("MEMORY.md")).ok();
    write_role_dir(
        &dir,
        &meta,
        soul,
        Some(existing_mem.as_deref().unwrap_or(memory_seed)),
    )?;
    load_role_from_dir(&dir, RoleScope::Global, false)?
        .ok_or_else(|| anyhow::anyhow!("恢复内置角色失败: {role_id}"))
}

/// Lists all effective roles across global + optional project `.aio/roles/` directories.
/// Project roles override global roles with the same ID (`overrides_global = true`).
pub fn list_roles(
    global_roles_dir: &Path,
    project_roles_dir: Option<&Path>,
) -> Result<Vec<RoleDefinition>> {
    let _ = ensure_builtin_roles_seeded(global_roles_dir);
    let mut by_id: BTreeMap<String, RoleDefinition> = BTreeMap::new();
    let mut global_ids: HashSet<String> = HashSet::new();

    for role in scan_roles_dir(global_roles_dir, RoleScope::Global, &global_ids)? {
        global_ids.insert(role.meta.id.clone());
        by_id.insert(role.meta.id.clone(), role);
    }

    if let Some(proj_dir) = project_roles_dir
        && proj_dir.is_dir()
    {
        for role in scan_roles_dir(proj_dir, RoleScope::Project, &global_ids)? {
            by_id.insert(role.meta.id.clone(), role);
        }
    }

    let mut roles: Vec<RoleDefinition> = by_id.into_values().collect();
    roles.sort_by(|a, b| {
        builtin_sort_rank(&a.meta.id)
            .cmp(&builtin_sort_rank(&b.meta.id))
            .then_with(|| a.meta.name.to_lowercase().cmp(&b.meta.name.to_lowercase()))
            .then_with(|| a.meta.id.cmp(&b.meta.id))
    });
    Ok(roles)
}

/// Lists roles in a single scope directory without merging layers (used in Settings scope view).
pub fn list_roles_in_scope(
    global_roles_dir: &Path,
    project_roles_dir: Option<&Path>,
    scope: RoleScope,
) -> Result<Vec<RoleDefinition>> {
    let _ = ensure_builtin_roles_seeded(global_roles_dir);
    let global_ids: HashSet<String> = scan_role_ids(global_roles_dir);
    let target_dir = match scope {
        RoleScope::Global => Some(global_roles_dir),
        RoleScope::Project => project_roles_dir,
    };
    let Some(dir) = target_dir else {
        return Ok(Vec::new());
    };
    if !dir.is_dir() {
        return Ok(Vec::new());
    }
    let mut roles = scan_roles_dir(dir, scope, &global_ids)?;
    roles.sort_by(|a, b| {
        builtin_sort_rank(&a.meta.id)
            .cmp(&builtin_sort_rank(&b.meta.id))
            .then_with(|| a.meta.name.to_lowercase().cmp(&b.meta.name.to_lowercase()))
            .then_with(|| a.meta.id.cmp(&b.meta.id))
    });
    Ok(roles)
}

/// Resolves a single role by ID (project `.aio/roles/<id>` takes precedence over global).
pub fn load_role(
    global_roles_dir: &Path,
    project_roles_dir: Option<&Path>,
    role_id: &str,
) -> Result<Option<RoleDefinition>> {
    let id = sanitize_role_id(role_id)?;
    let _ = ensure_builtin_roles_seeded(global_roles_dir);
    let has_global = global_roles_dir.join(&id).is_dir();
    if let Some(proj_dir) = project_roles_dir {
        let candidate = proj_dir.join(&id);
        if candidate.is_dir()
            && let Some(role) = load_role_from_dir(&candidate, RoleScope::Project, has_global)?
        {
            return Ok(Some(role));
        }
    }
    let global_candidate = global_roles_dir.join(&id);
    if global_candidate.is_dir() {
        return load_role_from_dir(&global_candidate, RoleScope::Global, false);
    }
    Ok(None)
}

/// Saves (creates or updates) a role in `target_roles_dir/<id>/`.
pub fn save_role(
    target_roles_dir: &Path,
    scope: RoleScope,
    mut meta: RoleMeta,
    soul: &str,
    memory: Option<&str>,
    global_roles_dir: &Path,
) -> Result<RoleDefinition> {
    meta.id = sanitize_role_id(&meta.id)?;
    meta.name = meta.name.trim().to_owned();
    if meta.name.is_empty() {
        bail!("角色名称不能为空");
    }
    if soul.len() > MAX_SOUL_BYTES {
        bail!("SOUL.md 内容超过上限（最大 {} KB）", MAX_SOUL_BYTES / 1024);
    }
    meta.description = meta.description.trim().to_owned();
    meta.model = meta
        .model
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    meta.thought_level = meta
        .thought_level
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    meta.mode = meta
        .mode
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    meta.skills = dedup_clean_vec(meta.skills);
    meta.tags = dedup_clean_vec(meta.tags);
    meta.builtin = is_builtin_role_id(&meta.id);

    let dir = target_roles_dir.join(&meta.id);
    write_role_dir(&dir, &meta, soul, memory)?;
    let overrides_global =
        scope == RoleScope::Project && global_roles_dir.join(&meta.id).is_dir();
    load_role_from_dir(&dir, scope, overrides_global)?
        .ok_or_else(|| anyhow::anyhow!("保存角色后读取失败: {}", meta.id))
}

/// Deletes a role directory from `target_roles_dir`. Refuses deleting built-in roles in global scope
/// (users can reset or override them instead, or delete project-level overrides freely).
pub fn delete_role(target_roles_dir: &Path, scope: RoleScope, role_id: &str) -> Result<()> {
    let id = sanitize_role_id(role_id)?;
    if scope == RoleScope::Global && is_builtin_role_id(&id) {
        bail!("内置标准角色 `{id}` 不可删除（可编辑定制或恢复默认）");
    }
    let dir = target_roles_dir.join(&id);
    if dir.is_dir() {
        fs::remove_dir_all(&dir)
            .with_context(|| format!("删除角色目录失败: {}", dir.display()))?;
    }
    Ok(())
}

/// Writes or replaces `memory/<topic>.md` directly for a role directory (with secret lint & size guard).
pub fn write_role_topic_memory(role_dir: &Path, topic: &str, body: &str) -> Result<PathBuf> {
    let slug = sanitize_topic_slug(topic)?;
    if body.len() > MAX_TOPIC_BYTES {
        bail!("主题记忆详情超过上限（最大 {} KB）", MAX_TOPIC_BYTES / 1024);
    }
    ensure_no_plaintext_secret(body)?;
    fs::create_dir_all(role_dir.join("memory"))
        .with_context(|| format!("创建角色记忆目录失败: {}", role_dir.display()))?;
    let topic_path = role_dir.join("memory").join(format!("{slug}.md"));
    atomic_write_text(&topic_path, body)?;
    Ok(topic_path)
}

/// Deletes `memory/<topic>.md` if it exists.
pub fn delete_role_topic_memory(role_dir: &Path, topic: &str) -> Result<bool> {
    let slug = sanitize_topic_slug(topic)?;
    let topic_path = role_dir.join("memory").join(format!("{slug}.md"));
    if topic_path.is_file() {
        fs::remove_file(&topic_path)
            .with_context(|| format!("删除主题记忆文件失败: {}", topic_path.display()))?;
        Ok(true)
    } else {
        Ok(false)
    }
}

/// Reads `MEMORY.md` (when `topic` is `None`) or `memory/<topic>.md` for a role directory.
pub fn read_role_memory(role_dir: &Path, topic: Option<&str>) -> Result<String> {
    let path = match topic {
        None => role_dir.join("MEMORY.md"),
        Some(raw) => {
            let slug = sanitize_topic_slug(raw)?;
            role_dir.join("memory").join(format!("{slug}.md"))
        }
    };
    if !path.is_file() {
        return Ok(String::new());
    }
    fs::read_to_string(&path).with_context(|| format!("读取角色记忆失败: {}", path.display()))
}

/// Appends a dated one-line fact to `MEMORY.md` and optionally writes/updates `memory/<topic>.md`.
/// Refuses obvious plaintext secrets to protect credentials from leaking into Markdown memory.
pub fn save_role_memory(
    role_dir: &Path,
    fact: &str,
    topic: Option<&str>,
    topic_body: Option<&str>,
) -> Result<String> {
    let fact_clean = fact.lines().map(str::trim).collect::<Vec<_>>().join(" ");
    let fact_clean = fact_clean.trim();
    if fact_clean.is_empty() {
        bail!("记忆摘要（fact）不能为空");
    }
    ensure_no_plaintext_secret(fact_clean)?;
    if let Some(body) = topic_body {
        if body.len() > MAX_TOPIC_BYTES {
            bail!("主题记忆详情超过上限（最大 {} KB）", MAX_TOPIC_BYTES / 1024);
        }
        ensure_no_plaintext_secret(body)?;
    }

    fs::create_dir_all(role_dir.join("memory"))
        .with_context(|| format!("创建角色记忆目录失败: {}", role_dir.display()))?;

    let topic_slug = match topic.map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => Some(sanitize_topic_slug(raw)?),
        None => None,
    };

    if let (Some(slug), Some(body)) = (&topic_slug, topic_body) {
        let topic_path = role_dir.join("memory").join(format!("{slug}.md"));
        atomic_write_text(&topic_path, body)?;
    }

    let mem_path = role_dir.join("MEMORY.md");
    let mut existing = if mem_path.is_file() {
        fs::read_to_string(&mem_path).unwrap_or_default()
    } else {
        "# Memory\n\n".to_owned()
    };

    let today = chrono::Local::now().format("%Y-%m-%d").to_string();
    let suffix = topic_slug
        .as_deref()
        .map(|s| format!(" (`memory/{s}.md`)"))
        .unwrap_or_default();
    let bullet = format!("- [{today}] {fact_clean}{suffix}");

    // Deduplicate by normalized fact text so repeated runs don't spam MEMORY.md.
    let fact_lower = fact_clean.to_ascii_lowercase();
    let already_present = existing
        .lines()
        .any(|line| line.to_ascii_lowercase().contains(&fact_lower));
    if !already_present {
        if !existing.ends_with('\n') && !existing.is_empty() {
            existing.push('\n');
        }
        existing.push_str(&bullet);
        existing.push('\n');
        if existing.len() > MAX_MEMORY_INDEX_BYTES {
            bail!(
                "MEMORY.md 已超过 {} KB，请先用 aio_role_memory_forget 清理过时条目或下沉到 memory/<topic>.md",
                MAX_MEMORY_INDEX_BYTES / 1024
            );
        }
        atomic_write_text(&mem_path, &existing)?;
    }

    Ok(bullet)
}

/// Removes matching fact line(s) from `MEMORY.md` (and optionally deletes `memory/<topic>.md`).
pub fn forget_role_memory(
    role_dir: &Path,
    query: &str,
    topic: Option<&str>,
) -> Result<(usize, bool)> {
    let q = query.trim().to_ascii_lowercase();
    if q.is_empty() && topic.is_none() {
        bail!("请提供要删除的记忆关键词（query）或主题名（topic）");
    }

    let mut removed_lines = 0usize;
    let mem_path = role_dir.join("MEMORY.md");
    if mem_path.is_file() && !q.is_empty() {
        let content = fs::read_to_string(&mem_path).unwrap_or_default();
        let mut kept = Vec::new();
        for line in content.lines() {
            let trimmed = line.trim_start();
            let is_bullet = trimmed.starts_with("- ") || trimmed.starts_with("* ");
            if is_bullet && line.to_ascii_lowercase().contains(&q) {
                removed_lines += 1;
            } else {
                kept.push(line);
            }
        }
        if removed_lines > 0 {
            let mut next = kept.join("\n");
            if !next.ends_with('\n') {
                next.push('\n');
            }
            atomic_write_text(&mem_path, &next)?;
        }
    }

    let mut removed_topic = false;
    if let Some(raw) = topic.map(str::trim).filter(|s| !s.is_empty()) {
        let slug = sanitize_topic_slug(raw)?;
        let topic_path = role_dir.join("memory").join(format!("{slug}.md"));
        if topic_path.is_file() {
            fs::remove_file(&topic_path)
                .with_context(|| format!("删除主题记忆文件失败: {}", topic_path.display()))?;
            removed_topic = true;
        }
    }
    Ok((removed_lines, removed_topic))
}

/// Scans `.claude/agents/*.md` (YAML frontmatter + Markdown body) and imports them as AIO roles.
pub fn import_claude_agents(
    claude_agents_dir: &Path,
    target_roles_dir: &Path,
    global_roles_dir: &Path,
    scope: RoleScope,
) -> Result<RoleImportReport> {
    let mut report = RoleImportReport::default();
    if !claude_agents_dir.is_dir() {
        return Ok(report);
    }
    fs::create_dir_all(target_roles_dir)?;
    for entry in fs::read_dir(claude_agents_dir)? {
        let Ok(entry) = entry else { continue };
        let path = entry.path();
        if !path.is_file() || path.extension().and_then(|e| e.to_str()) != Some("md") {
            continue;
        }
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or_default();
        let Ok(raw) = fs::read_to_string(&path) else {
            report.skipped.push(stem.to_owned());
            continue;
        };
        let (fm, body) = split_simple_frontmatter(&raw);
        let id_raw = fm.get("name").map(String::as_str).unwrap_or(stem);
        let Ok(id) = sanitize_role_id(id_raw) else {
            report.skipped.push(stem.to_owned());
            continue;
        };
        let name = fm
            .get("name")
            .cloned()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| stem.to_owned());
        let description = fm.get("description").cloned().unwrap_or_default();
        let model = fm
            .get("model")
            .cloned()
            .filter(|m| !m.eq_ignore_ascii_case("inherit") && !m.trim().is_empty());
        let soul = if body.trim().is_empty() {
            format!("# {name}\n\n{description}\n")
        } else {
            body.trim().to_owned()
        };
        let meta = RoleMeta {
            id: id.clone(),
            name,
            description,
            kind: RoleKind::Worker,
            color: RoleColor::Blue,
            agent: Some(AgentKind::Claude),
            model,
            thought_level: None,
            mode: None,
            skills: Vec::new(),
            tags: vec!["claude-import".into()],
            builtin: is_builtin_role_id(&id),
        };
        if save_role(target_roles_dir, scope, meta, &soul, None, global_roles_dir).is_ok() {
            report.imported.push(id);
        } else {
            report.skipped.push(stem.to_owned());
        }
    }
    Ok(report)
}

/// Scans `~/.orca/bots/*/` (`bot.json` + `SOUL.md` + `MEMORY.md` + `memory/*.md`) and imports
/// safe non-secret definitions as AIO roles.
pub fn import_orca_bots(
    orca_bots_dir: &Path,
    target_roles_dir: &Path,
    global_roles_dir: &Path,
    scope: RoleScope,
) -> Result<RoleImportReport> {
    let mut report = RoleImportReport::default();
    if !orca_bots_dir.is_dir() {
        return Ok(report);
    }
    fs::create_dir_all(target_roles_dir)?;
    for entry in fs::read_dir(orca_bots_dir)? {
        let Ok(entry) = entry else { continue };
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        let folder = entry.file_name().to_string_lossy().into_owned();
        let soul_path = dir.join("SOUL.md");
        if !soul_path.is_file() {
            continue;
        }
        let Ok(soul) = fs::read_to_string(&soul_path) else {
            report.skipped.push(folder);
            continue;
        };
        let bot_json: Option<serde_json::Value> = fs::read_to_string(dir.join("bot.json"))
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok());
        let name = bot_json
            .as_ref()
            .and_then(|v| v.get("name").and_then(|n| n.as_str()))
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| folder.clone());
        let agent = bot_json
            .as_ref()
            .and_then(|v| v.get("agent").and_then(|a| a.as_str()))
            .and_then(AgentKind::from_id);
        let Ok(id) = sanitize_role_id(&folder) else {
            report.skipped.push(folder);
            continue;
        };
        let memory = fs::read_to_string(dir.join("MEMORY.md"))
            .ok()
            .filter(|m| ensure_no_plaintext_secret(m).is_ok());
        let description = first_soul_paragraph(&soul).unwrap_or_default();
        let meta = RoleMeta {
            id: id.clone(),
            name,
            description,
            kind: RoleKind::Worker,
            color: RoleColor::Purple,
            agent,
            model: None,
            thought_level: None,
            mode: None,
            skills: Vec::new(),
            tags: vec!["orca-import".into()],
            builtin: is_builtin_role_id(&id),
        };
        if let Ok(saved) = save_role(
            target_roles_dir,
            scope,
            meta,
            &soul,
            memory.as_deref(),
            global_roles_dir,
        ) {
            // Also copy safe topic notes under `memory/*.md`.
            let src_mem_dir = dir.join("memory");
            if src_mem_dir.is_dir()
                && let Ok(entries) = fs::read_dir(&src_mem_dir)
            {
                let dst_mem_dir = saved.dir_path.join("memory");
                let _ = fs::create_dir_all(&dst_mem_dir);
                for mem_entry in entries.flatten() {
                    let p = mem_entry.path();
                    if p.is_file()
                        && p.extension().and_then(|e| e.to_str()) == Some("md")
                        && let Some(stem) = p.file_stem().and_then(|s| s.to_str())
                        && let Ok(slug) = sanitize_topic_slug(stem)
                        && let Ok(body) = fs::read_to_string(&p)
                        && ensure_no_plaintext_secret(&body).is_ok()
                    {
                        let _ = atomic_write_text(&dst_mem_dir.join(format!("{slug}.md")), &body);
                    }
                }
            }
            report.imported.push(id);
        } else {
            report.skipped.push(folder);
        }
    }
    Ok(report)
}

/// Builds the hidden `<role_profile>` prefix block injected onto `wire_text` (uniformly across
/// Agy, Codex, Claude Code, and Kimi Code) without polluting the visible user bubble.
pub fn build_role_prompt_block(
    role: &RoleDefinition,
    extra_project_memory: Option<&str>,
) -> String {
    let mut out = String::with_capacity(role.soul.len() + role.memory.len() + 512);
    out.push_str("<role_profile>\n");
    out.push_str(&format!(
        "当前会话已装配角色：**{}**（`{}` · {}）\n",
        role.meta.name,
        role.meta.id,
        role.meta.kind.label_zh()
    ));
    if !role.meta.skills.is_empty() {
        out.push_str(&format!("推荐技能：{}\n", role.meta.skills.join(", ")));
    }
    out.push_str("\n## SOUL（角色定位与红线）\n");
    out.push_str(role.soul.trim());
    out.push('\n');

    let trimmed_mem = role.memory.trim();
    if !trimmed_mem.is_empty() {
        out.push_str("\n## MEMORY（角色长期经验索引）\n");
        out.push_str(trimmed_mem);
        out.push('\n');
    }
    if let Some(proj_mem) = extra_project_memory.map(str::trim).filter(|s| !s.is_empty()) {
        out.push_str("\n## PROJECT MEMORY（本项目专属经验）\n");
        out.push_str(proj_mem);
        out.push('\n');
    }
    if !role.memory_topics.is_empty() {
        out.push_str(&format!(
            "\n可按需通过 `aio_role_memory_read(topic=...)` 查阅的主题笔记：{}\n",
            role.memory_topics.join(", ")
        ));
    }
    out.push_str(
        "\n> 记忆协作约定：当你在本会话中沉淀出值得长期复用的架构约定、排查结论或避坑点时，可调用 `aio_role_memory_save`（严禁写入任何明文密钥/Token）；发现过时记录可调用 `aio_role_memory_forget`。\n",
    );
    out.push_str("</role_profile>");
    out
}

/// Resolves a portable role mode hint (`"read-only"`, `"edit"`, `"full"`) or exact provider mode ID
/// onto a concrete mode value supported by the active Agent.
pub fn resolve_role_mode_for_agent(
    hint: &str,
    available_modes: &[SelectOption],
) -> Option<String> {
    let trimmed = hint.trim();
    if trimmed.is_empty() {
        return None;
    }
    if available_modes.is_empty() {
        return Some(trimmed.to_owned());
    }
    if let Some(exact) = available_modes
        .iter()
        .find(|o| o.value.eq_ignore_ascii_case(trimmed))
    {
        return Some(exact.value.clone());
    }
    let lower = trimmed.to_ascii_lowercase();
    let matcher: fn(&str) -> bool = match lower.as_str() {
        "read-only" | "readonly" | "plan" | "review" => |v: &str| {
            let l = v.to_ascii_lowercase();
            l.contains("read") || l.contains("plan") || l.contains("ask")
        },
        "edit" | "write" | "workspace-write" | "accept-edits" => |v: &str| {
            let l = v.to_ascii_lowercase();
            l.contains("edit") || l.contains("write") || l.contains("default") || l.contains("auto")
        },
        "full" | "full-access" | "bypass" | "yolo" => |v: &str| {
            let l = v.to_ascii_lowercase();
            l.contains("full") || l.contains("bypass") || l.contains("danger") || l.contains("yolo")
        },
        _ => return Some(trimmed.to_owned()),
    };
    available_modes
        .iter()
        .find(|o| matcher(&o.value))
        .map(|o| o.value.clone())
}

/// Computes a stable content fingerprint for role prompt injection invalidation.
pub fn role_injection_fingerprint(
    role: &RoleDefinition,
    agent: AgentKind,
    extra_project_memory: Option<&str>,
) -> String {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};

    let mut h = DefaultHasher::new();
    role.meta.id.hash(&mut h);
    role.meta.name.hash(&mut h);
    agent.id().hash(&mut h);
    role.soul.hash(&mut h);
    role.memory.hash(&mut h);
    role.memory_topics.hash(&mut h);
    extra_project_memory.hash(&mut h);
    format!("{}:{}:{:016x}", role.meta.id, agent.id(), h.finish())
}

fn builtin_sort_rank(id: &str) -> usize {
    BUILTIN_ROLE_IDS
        .iter()
        .position(|b| *b == id)
        .unwrap_or(BUILTIN_ROLE_IDS.len())
}

fn scan_role_ids(dir: &Path) -> HashSet<String> {
    let mut ids = HashSet::new();
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_dir()
                && let Some(name) = entry.file_name().to_str()
                && let Ok(id) = sanitize_role_id(name)
            {
                ids.insert(id);
            }
        }
    }
    ids
}

fn scan_roles_dir(
    dir: &Path,
    scope: RoleScope,
    global_ids: &HashSet<String>,
) -> Result<Vec<RoleDefinition>> {
    let mut out = Vec::new();
    if !dir.is_dir() {
        return Ok(out);
    }
    for entry in fs::read_dir(dir)? {
        let Ok(entry) = entry else { continue };
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let fname = entry.file_name();
        let Some(name) = fname.to_str() else {
            continue;
        };
        let Ok(id) = sanitize_role_id(name) else {
            continue;
        };
        let overrides_global = scope == RoleScope::Project && global_ids.contains(&id);
        if let Some(role) = load_role_from_dir(&path, scope, overrides_global)? {
            out.push(role);
        }
    }
    Ok(out)
}

fn load_role_from_dir(
    dir: &Path,
    scope: RoleScope,
    overrides_global: bool,
) -> Result<Option<RoleDefinition>> {
    let meta_path = dir.join("role.json");
    let soul_path = dir.join("SOUL.md");
    if !meta_path.is_file() && !soul_path.is_file() {
        return Ok(None);
    }
    let dir_slug = dir
        .file_name()
        .and_then(|n| n.to_str())
        .and_then(|n| sanitize_role_id(n).ok())
        .unwrap_or_else(|| "custom".to_owned());

    let soul = if soul_path.is_file() {
        fs::read_to_string(&soul_path).unwrap_or_default()
    } else {
        String::new()
    };

    let mut meta: RoleMeta = if meta_path.is_file() {
        let raw = fs::read_to_string(&meta_path)
            .with_context(|| format!("读取 role.json 失败: {}", meta_path.display()))?;
        serde_json::from_str(&raw)
            .with_context(|| format!("解析 role.json 失败: {}", meta_path.display()))?
    } else {
        RoleMeta {
            id: dir_slug.clone(),
            name: dir_slug.clone(),
            description: first_soul_paragraph(&soul).unwrap_or_default(),
            kind: RoleKind::Worker,
            color: RoleColor::Blue,
            agent: None,
            model: None,
            thought_level: None,
            mode: None,
            skills: Vec::new(),
            tags: Vec::new(),
            builtin: is_builtin_role_id(&dir_slug),
        }
    };
    meta.id = dir_slug;
    meta.builtin = is_builtin_role_id(&meta.id);

    let memory = fs::read_to_string(dir.join("MEMORY.md")).unwrap_or_default();
    let mut memory_topics = Vec::new();
    let topics_dir = dir.join("memory");
    if topics_dir.is_dir()
        && let Ok(entries) = fs::read_dir(&topics_dir)
    {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_file()
                && p.extension().and_then(|e| e.to_str()) == Some("md")
                && let Some(stem) = p.file_stem().and_then(|s| s.to_str())
            {
                memory_topics.push(stem.to_owned());
            }
        }
        memory_topics.sort();
    }

    Ok(Some(RoleDefinition {
        meta,
        soul,
        memory,
        memory_topics,
        scope,
        overrides_global,
        dir_path: dir.to_path_buf(),
    }))
}

fn write_role_dir(dir: &Path, meta: &RoleMeta, soul: &str, memory: Option<&str>) -> Result<()> {
    fs::create_dir_all(dir.join("memory"))
        .with_context(|| format!("创建角色目录失败: {}", dir.display()))?;
    let meta_json = serde_json::to_string_pretty(meta)?;
    atomic_write_text(&dir.join("role.json"), &format!("{meta_json}\n"))?;
    atomic_write_text(&dir.join("SOUL.md"), soul)?;
    let mem_path = dir.join("MEMORY.md");
    if let Some(mem) = memory {
        atomic_write_text(&mem_path, mem)?;
    } else if !mem_path.is_file() {
        atomic_write_text(
            &mem_path,
            "# Memory\n\n> 按日期记录长期经验与避坑点；严禁记录任何明文密码或密钥。\n",
        )?;
    }
    Ok(())
}

fn atomic_write_text(path: &Path, content: &str) -> Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| anyhow::anyhow!("路径缺少父目录: {}", path.display()))?;
    fs::create_dir_all(parent)?;
    let tmp = parent.join(format!(
        ".{}.tmp.{}",
        path.file_name().and_then(|n| n.to_str()).unwrap_or("role"),
        uuid::Uuid::new_v4().simple()
    ));
    fs::write(&tmp, content)
        .with_context(|| format!("写入临时文件失败: {}", tmp.display()))?;
    fs::rename(&tmp, path).or_else(|_| {
        let res = fs::write(path, content);
        let _ = fs::remove_file(&tmp);
        res.with_context(|| format!("写入文件失败: {}", path.display()))
    })
}

fn dedup_clean_vec(items: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for item in items {
        let t = item.trim().to_owned();
        if !t.is_empty() && seen.insert(t.to_ascii_lowercase()) {
            out.push(t);
        }
    }
    out
}

fn first_soul_paragraph(soul: &str) -> Option<String> {
    for block in soul.replace("\r\n", "\n").split("\n\n") {
        let trimmed = block.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with("```") {
            continue;
        }
        let one_line = trimmed
            .lines()
            .map(str::trim)
            .collect::<Vec<_>>()
            .join(" ");
        if !one_line.is_empty() {
            return Some(one_line.chars().take(180).collect());
        }
    }
    None
}

fn split_simple_frontmatter(raw: &str) -> (BTreeMap<String, String>, String) {
    let normalized = raw.replace("\r\n", "\n");
    let Some(rest) = normalized.strip_prefix("---\n") else {
        return (BTreeMap::new(), normalized);
    };
    let Some(end_idx) = rest.find("\n---\n") else {
        return (BTreeMap::new(), normalized);
    };
    let fm_text = &rest[..end_idx];
    let body = &rest[end_idx + 5..];
    let mut map = BTreeMap::new();
    for line in fm_text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            let key = k.trim().to_ascii_lowercase();
            let val = v
                .trim()
                .trim_matches('"')
                .trim_matches('\'')
                .trim()
                .to_owned();
            if !key.is_empty() && !val.is_empty() {
                map.insert(key, val);
            }
        }
    }
    (map, body.to_owned())
}

fn ensure_no_plaintext_secret(text: &str) -> Result<()> {
    let lower = text.to_ascii_lowercase();
    let forbidden_markers = [
        "-----begin private key-----",
        "-----begin rsa private key-----",
        "-----begin openssh private key-----",
        "-----begin ec private key-----",
        "ghp_",
        "gho_",
        "github_pat_",
        "sk-ant-",
        "sk-proj-",
        "akia",
    ];
    for marker in forbidden_markers {
        if lower.contains(marker) {
            bail!("检测到疑似明文密钥或私钥片段（`{marker}`），严禁写入角色 MEMORY.md");
        }
    }
    for line in text.lines() {
        let l = line.trim().to_ascii_lowercase();
        if (l.contains("password=") || l.contains("api_key=") || l.contains("bearer "))
            && !l.contains("secret://")
            && !l.contains("<redacted>")
        {
            bail!("检测到疑似明文凭据赋值，请改为占位符或 secret://<名称> 后再保存记忆");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seeds_builtins_and_allows_project_override_without_clobbering_user_edits() {
        let tmp = tempfile::tempdir().unwrap();
        let global_dir = tmp.path().join("global-roles");
        let project_dir = tmp.path().join("proj-roles");

        let roles = list_roles(&global_dir, Some(&project_dir)).unwrap();
        assert_eq!(roles.len(), 5);
        assert_eq!(roles[0].meta.id, BUILTIN_ROLE_COORDINATOR);
        assert_eq!(roles[4].meta.id, BUILTIN_ROLE_REVIEWER);

        // User customizes global reviewer SOUL.md -> re-seeding must not overwrite it.
        let mut custom_meta = roles[4].meta.clone();
        custom_meta.description = "自定义全局评审说明".into();
        save_role(
            &global_dir,
            RoleScope::Global,
            custom_meta,
            "# Custom Reviewer\n\nMy custom rule.\n",
            None,
            &global_dir,
        )
        .unwrap();
        ensure_builtin_roles_seeded(&global_dir).unwrap();
        let reloaded = load_role(&global_dir, None, BUILTIN_ROLE_REVIEWER)
            .unwrap()
            .unwrap();
        assert!(reloaded.soul.contains("My custom rule."));

        // Project-level override shadows global reviewer.
        let mut proj_meta = reloaded.meta.clone();
        proj_meta.name = "本项目评审".into();
        save_role(
            &project_dir,
            RoleScope::Project,
            proj_meta,
            "# Project Reviewer\n\nStrict Rust checks.\n",
            None,
            &global_dir,
        )
        .unwrap();
        let resolved = load_role(&global_dir, Some(&project_dir), BUILTIN_ROLE_REVIEWER)
            .unwrap()
            .unwrap();
        assert_eq!(resolved.scope, RoleScope::Project);
        assert!(resolved.overrides_global);
        assert_eq!(resolved.meta.name, "本项目评审");

        // Deleting global builtin is rejected; deleting project override succeeds.
        assert!(delete_role(&global_dir, RoleScope::Global, BUILTIN_ROLE_REVIEWER).is_err());
        delete_role(&project_dir, RoleScope::Project, BUILTIN_ROLE_REVIEWER).unwrap();
    }

    #[test]
    fn memory_engine_saves_dates_topics_forgets_and_blocks_plaintext_secrets() {
        let tmp = tempfile::tempdir().unwrap();
        let role_dir = tmp.path().join("reviewer");
        fs::create_dir_all(&role_dir).unwrap();

        let line = save_role_memory(
            &role_dir,
            "Windows 交叉编译必须携带 GPUI_SHADERS_DIR",
            Some("win-build"),
            Some("# Windows Build\nUse ./scripts/dev-win.sh.\n"),
        )
        .unwrap();
        assert!(line.contains("(`memory/win-build.md`)"));

        // Duplicate fact is ignored cleanly.
        let _ = save_role_memory(
            &role_dir,
            "Windows 交叉编译必须携带 GPUI_SHADERS_DIR",
            None,
            None,
        )
        .unwrap();
        let index = read_role_memory(&role_dir, None).unwrap();
        assert_eq!(index.matches("GPUI_SHADERS_DIR").count(), 1);
        assert!(
            read_role_memory(&role_dir, Some("win-build"))
                .unwrap()
                .contains("dev-win.sh")
        );

        // Plaintext secret is rejected.
        assert!(
            save_role_memory(&role_dir, "token ghp_1234567890abcdef", None, None).is_err()
        );
        assert!(
            save_role_memory(&role_dir, "db password=supersecret", None, None).is_err()
        );

        // Path traversal topic is rejected.
        assert!(read_role_memory(&role_dir, Some("../etc")).is_err());

        // Forget removes matching bullet and topic file.
        let (removed, removed_topic) =
            forget_role_memory(&role_dir, "GPUI_SHADERS_DIR", Some("win-build")).unwrap();
        assert_eq!(removed, 1);
        assert!(removed_topic);
        assert!(!read_role_memory(&role_dir, None).unwrap().contains("GPUI_SHADERS_DIR"));
    }

    #[test]
    fn imports_claude_agents_and_orca_bots_cleanly() {
        let tmp = tempfile::tempdir().unwrap();
        let claude_dir = tmp.path().join("claude-agents");
        let orca_dir = tmp.path().join("orca-bots");
        let target_dir = tmp.path().join("aio-roles");
        fs::create_dir_all(&claude_dir).unwrap();
        fs::create_dir_all(orca_dir.join("sol/memory")).unwrap();

        fs::write(
            claude_dir.join("sec-auditor.md"),
            "---\nname: sec-auditor\ndescription: Security reviewer\nmodel: claude-opus-4\n---\n\nAudit all SQL queries.\n",
        )
        .unwrap();

        fs::write(
            orca_dir.join("sol/bot.json"),
            r#"{"id":"sol","name":"Sol Reviewer","agent":"codex"}"#,
        )
        .unwrap();
        fs::write(
            orca_dir.join("sol/SOUL.md"),
            "# Sol\n\nIndependent diff reviewer.\n",
        )
        .unwrap();
        fs::write(
            orca_dir.join("sol/MEMORY.md"),
            "# Memory\n\n- [2026-12-01] Always verify clippy.\n",
        )
        .unwrap();

        let claude_report =
            import_claude_agents(&claude_dir, &target_dir, &target_dir, RoleScope::Global).unwrap();
        assert_eq!(claude_report.imported, vec!["sec-auditor".to_string()]);
        let imported_claude = load_role(&target_dir, None, "sec-auditor").unwrap().unwrap();
        assert_eq!(imported_claude.meta.agent, Some(AgentKind::Claude));
        assert_eq!(imported_claude.meta.model.as_deref(), Some("claude-opus-4"));

        let orca_report =
            import_orca_bots(&orca_dir, &target_dir, &target_dir, RoleScope::Global).unwrap();
        assert_eq!(orca_report.imported, vec!["sol".to_string()]);
        let imported_orca = load_role(&target_dir, None, "sol").unwrap().unwrap();
        assert_eq!(imported_orca.meta.name, "Sol Reviewer");
        assert_eq!(imported_orca.meta.agent, Some(AgentKind::Codex));
        assert!(imported_orca.memory.contains("Always verify clippy"));
    }

    #[test]
    fn resolves_portable_mode_hints_across_agent_providers() {
        let opts = vec![
            SelectOption {
                value: "plan".into(),
                name: "规划/只读".into(),
                description: None,
            },
            SelectOption {
                value: "acceptEdits".into(),
                name: "自动编辑".into(),
                description: None,
            },
            SelectOption {
                value: "bypassPermissions".into(),
                name: "全权限".into(),
                description: None,
            },
        ];
        assert_eq!(
            resolve_role_mode_for_agent("read-only", &opts).as_deref(),
            Some("plan")
        );
        assert_eq!(
            resolve_role_mode_for_agent("edit", &opts).as_deref(),
            Some("acceptEdits")
        );
        assert_eq!(
            resolve_role_mode_for_agent("full", &opts).as_deref(),
            Some("bypassPermissions")
        );
    }
}
