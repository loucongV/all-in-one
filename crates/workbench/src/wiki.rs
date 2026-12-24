//! Native Local-First LLM Wiki Engine (Karpathy `llm-wiki` architecture, Obsidian-compatible):
//! - Plain UTF-8 Markdown files on disk (`raw/`, `wiki/`, `index.md`, `log.md`, `SCHEMA.md`)
//! - Derived in-process SQLite FTS5/BM25 + CJK fallback search index (`.aio-wiki-index.sqlite`)
//! - Bidirectional `[[wikilink]]` graph & YAML frontmatter parser
//! - Secret-Lint write gate blocking plaintext API keys / private keys / passwords from Markdown
//! - Staging-mirror sandbox + line-by-line Diff Proposal queue so AI edits never touch `wiki/`
//!   until the user reviews and accepts them.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::time::UNIX_EPOCH;

use anyhow::{Context, Result, bail, ensure};
use chrono::Local;
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Reserved internal project ID binding the Knowledge Base local directory (`wiki_root`)
/// to the standard Coding Agent session engine while keeping it hidden from user dev project lists.
pub const WIKI_PROJECT_ID: &str = "__aio_wiki_workspace__";

const INDEX_DB_FILE: &str = ".aio-wiki-index.sqlite";

const DEFAULT_INDEX_MD: &str = r#"# 知识库总目录（Index）

> 本文件由 AI 知识库管理员维护。每次整理收件箱（Ingest）或更新专题页后，都会同步刷新下方的一行摘要，供 AI 优先定位所需知识。

## 专题与概念（wiki/）

- 暂无条目。将零散笔记、报错日志、文档丢进左侧「收件箱 (`raw/`)」，点击右侧「整理收件箱 (Ingest)」即可由 AI 自动编译归档。
"#;

const DEFAULT_LOG_MD: &str = r#"# 知识库变更日志（Log）

> 只追加（Append-Only）时间线，记录每一次投喂整理（ingest）、知识回流（query）与体检修复（lint）。

"#;

const DEFAULT_SCHEMA_MD: &str = r#"# LLM Wiki 维护规范（SCHEMA）

你是 All-in-One 内置的 **AI 知识库管理员**。本目录遵循 Karpathy LLM Wiki 架构：人类负责投喂原始素材和提问，你负责编译、组织、建立双向链接与定期体检。

## 目录结构与权限
1. `raw/`（只读原始层）：人类投喂的原始笔记、报错日志、会话摘录与资料。**严格禁止修改、移动或删除 `raw/` 下的任何文件**。
2. `wiki/`（AI 编译维护层）：你维护的中等粒度主题 Markdown 页面（例如 `wiki/architecture/`、`wiki/runbooks/`、`wiki/concepts/`、`wiki/envs/`）。
3. `index.md`（总导航目录）：列出 `wiki/` 中所有页面的一行 TL;DR 摘要，查询时先读它定位。
4. `log.md`（追加日志）：每次完成任务后在末尾追加一条 `## [YYYY-MM-DD HH:MM] ingest|query|lint | 简述`。

## 写作与安全硬约束
- 每篇 `wiki/` 页面顶部包含 YAML Frontmatter：`title`、`type`、`tags`、`sources`（指向 `raw/...` 溯源）、`updated`。
- 页面间使用 `[[页面标题]]` 或 `[[wiki/路径|显示名]]` 建立双向链接，避免制造孤儿页。
- **零明文凭据**：严禁在任何 Markdown 中写入真实密码、Token、私钥或 API Key；需要引用系统加密凭据时统一写成 `secret://<凭据名称>`。
- **最小 Diff 原则**：更新已有页面时尽量做精准增量修改，不要无故重写无关段落。
"#;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WikiSection {
    Raw,
    Wiki,
    Meta,
}

impl WikiSection {
    pub fn label_zh(self) -> &'static str {
        match self {
            Self::Raw => "收件箱",
            Self::Wiki => "知识 Wiki",
            Self::Meta => "系统索引",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WikiLinkRef {
    pub rel_path: String,
    pub title: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WikiDocumentSummary {
    pub rel_path: String,
    pub title: String,
    pub section: WikiSection,
    pub folder: String,
    pub tags: Vec<String>,
    pub summary: String,
    pub updated_at: String,
    pub outgoing_links: Vec<String>,
    pub backlinks_count: usize,
    pub byte_len: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WikiDocument {
    pub summary: WikiDocumentSummary,
    pub content: String,
    pub sources: Vec<String>,
    pub backlinks: Vec<WikiLinkRef>,
    pub resolved_outgoing: Vec<WikiLinkRef>,
    pub secret_refs: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WikiSearchHit {
    pub rel_path: String,
    pub title: String,
    pub section: WikiSection,
    pub snippet: String,
    pub score: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WikiChangeKind {
    Create,
    Modify,
    Delete,
}

impl WikiChangeKind {
    pub fn label_zh(self) -> &'static str {
        match self {
            Self::Create => "新增",
            Self::Modify => "修改",
            Self::Delete => "删除",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiffLineKind {
    Context,
    Added,
    Removed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WikiDiffLine {
    pub kind: DiffLineKind,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WikiChangeProposal {
    pub id: String,
    pub rel_path: String,
    pub kind: WikiChangeKind,
    pub old_content: String,
    pub new_content: String,
    pub added_lines: usize,
    pub removed_lines: usize,
    pub diff_lines: Vec<WikiDiffLine>,
    pub secret_warnings: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WikiAiTaskKind {
    Ingest,
    Query,
    Lint,
    Custom,
}

impl WikiAiTaskKind {
    pub fn label_zh(self) -> &'static str {
        match self {
            Self::Ingest => "整理收件箱",
            Self::Query => "知识库问答",
            Self::Lint => "知识库体检",
            Self::Custom => "自定义指令",
        }
    }

    pub fn log_verb(self) -> &'static str {
        match self {
            Self::Ingest => "ingest",
            Self::Query => "query",
            Self::Lint => "lint",
            Self::Custom => "edit",
        }
    }
}

#[derive(Debug, Clone)]
pub enum WikiAiStreamEvent {
    Status(String),
    Delta(String),
    ToolActivity(String),
    Completed {
        answer: String,
        proposals: Vec<WikiChangeProposal>,
        staging_dir: PathBuf,
    },
    Failed(String),
}

#[derive(Debug, Clone, Default)]
pub struct ParsedFrontmatter {
    pub title: Option<String>,
    pub tags: Vec<String>,
    pub summary: Option<String>,
    pub sources: Vec<String>,
    pub updated: Option<String>,
}

/// Ensures the LLM Wiki folder structure (`raw/`, `wiki/`, `index.md`, `log.md`, `SCHEMA.md`)
/// exists cleanly without overwriting any existing user files.
pub fn ensure_wiki_layout(root: &Path) -> Result<()> {
    fs::create_dir_all(root.join("raw"))
        .with_context(|| format!("创建 raw/ 目录失败: {}", root.display()))?;
    fs::create_dir_all(root.join("wiki"))
        .with_context(|| format!("创建 wiki/ 目录失败: {}", root.display()))?;
    let index_path = root.join("index.md");
    if !index_path.exists() {
        fs::write(&index_path, DEFAULT_INDEX_MD)?;
    }
    let log_path = root.join("log.md");
    if !log_path.exists() {
        fs::write(&log_path, DEFAULT_LOG_MD)?;
    }
    let schema_path = root.join("SCHEMA.md");
    if !schema_path.exists() {
        fs::write(&schema_path, DEFAULT_SCHEMA_MD)?;
    }
    Ok(())
}

/// Normalizes and validates a relative path inside the wiki root, rejecting path traversal.
pub fn normalize_wiki_rel_path(raw: &str) -> Result<String> {
    let trimmed = raw.trim().replace('\\', "/");
    ensure!(!trimmed.is_empty(), "文档路径不能为空");
    let path = Path::new(&trimmed);
    let mut parts = Vec::new();
    for comp in path.components() {
        match comp {
            Component::Normal(seg) => {
                let s = seg.to_string_lossy();
                ensure!(!s.is_empty() && !s.contains('\0'), "文档路径包含非法字符");
                parts.push(s.into_owned());
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                bail!("禁止越界路径: {raw}");
            }
        }
    }
    ensure!(!parts.is_empty(), "文档路径不能为空");
    Ok(parts.join("/"))
}

pub fn classify_section(rel_path: &str) -> WikiSection {
    if rel_path == "index.md" || rel_path == "log.md" || rel_path == "SCHEMA.md" {
        WikiSection::Meta
    } else if rel_path.starts_with("raw/") {
        WikiSection::Raw
    } else {
        WikiSection::Wiki
    }
}

/// Lists all Markdown documents in the wiki root, refreshes the derived FTS5 index, and
/// computes bidirectional backlink counts.
pub fn list_wiki_documents(root: &Path) -> Result<Vec<WikiDocumentSummary>> {
    ensure_wiki_layout(root)?;
    let files = collect_markdown_files(root)?;
    let mut raw_entries: Vec<(String, String, u64, usize)> = Vec::with_capacity(files.len());
    for (rel_path, abs_path) in files {
        let Ok(content) = fs::read_to_string(&abs_path) else {
            continue;
        };
        let meta = fs::metadata(&abs_path).ok();
        let mtime = meta
            .as_ref()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_secs());
        let len = content.len();
        raw_entries.push((rel_path, content, mtime, len));
    }

    let mut summaries = Vec::with_capacity(raw_entries.len());
    let mut index_rows: Vec<(String, String, String, String, u64, usize)> =
        Vec::with_capacity(raw_entries.len());

    for (rel_path, content, mtime, byte_len) in &raw_entries {
        let fm = parse_frontmatter(content);
        let title = fm
            .title
            .clone()
            .or_else(|| first_h1_heading(content))
            .unwrap_or_else(|| file_stem_title(rel_path));
        let summary = fm
            .summary
            .clone()
            .unwrap_or_else(|| first_body_preview(content, 110));
        let section = classify_section(rel_path);
        let folder = rel_path
            .rsplit_once('/')
            .map(|(dir, _)| dir.to_owned())
            .unwrap_or_default();
        let updated_at = fm
            .updated
            .clone()
            .unwrap_or_else(|| format_unix_date(*mtime));
        let outgoing_links = extract_wikilinks(content);
        let tags_joined = fm.tags.join(" ");

        index_rows.push((
            rel_path.clone(),
            title.clone(),
            tags_joined,
            content.clone(),
            *mtime,
            *byte_len,
        ));
        summaries.push(WikiDocumentSummary {
            rel_path: rel_path.clone(),
            title,
            section,
            folder,
            tags: fm.tags,
            summary,
            updated_at,
            outgoing_links,
            backlinks_count: 0,
            byte_len: *byte_len,
        });
    }

    // Build lookup map (stem / title / rel_path -> index) to count backlinks accurately.
    let lookup = build_link_lookup(&summaries);
    let mut backlink_sets: Vec<HashSet<usize>> = vec![HashSet::new(); summaries.len()];
    for (src_idx, doc) in summaries.iter().enumerate() {
        for link in &doc.outgoing_links {
            if let Some(&target_idx) = resolve_link_target(&lookup, link)
                && target_idx != src_idx
            {
                backlink_sets[target_idx].insert(src_idx);
            }
        }
    }
    for (idx, set) in backlink_sets.into_iter().enumerate() {
        summaries[idx].backlinks_count = set.len();
    }

    // Keep FTS5 derived index synced (best-effort; never breaks document browsing).
    let _ = sync_fts_index(root, &index_rows);

    summaries.sort_by(|a, b| {
        section_sort_rank(a.section)
            .cmp(&section_sort_rank(b.section))
            .then_with(|| a.rel_path.cmp(&b.rel_path))
    });
    Ok(summaries)
}

/// Loads one Markdown document with its resolved outgoing links, backlinks, and secret references.
pub fn read_wiki_document(
    root: &Path,
    rel_path: &str,
    all_summaries: &[WikiDocumentSummary],
) -> Result<WikiDocument> {
    let clean = normalize_wiki_rel_path(rel_path)?;
    let abs = root.join(&clean);
    let content =
        fs::read_to_string(&abs).with_context(|| format!("读取知识库文档失败: {clean}"))?;
    let fm = parse_frontmatter(&content);
    let lookup = build_link_lookup(all_summaries);

    let summary = all_summaries
        .iter()
        .find(|d| d.rel_path == clean)
        .cloned()
        .unwrap_or_else(|| WikiDocumentSummary {
            rel_path: clean.clone(),
            title: fm
                .title
                .clone()
                .or_else(|| first_h1_heading(&content))
                .unwrap_or_else(|| file_stem_title(&clean)),
            section: classify_section(&clean),
            folder: clean
                .rsplit_once('/')
                .map(|(dir, _)| dir.to_owned())
                .unwrap_or_default(),
            tags: fm.tags.clone(),
            summary: fm
                .summary
                .clone()
                .unwrap_or_else(|| first_body_preview(&content, 110)),
            updated_at: fm.updated.clone().unwrap_or_default(),
            outgoing_links: extract_wikilinks(&content),
            backlinks_count: 0,
            byte_len: content.len(),
        });

    let mut backlinks = Vec::new();
    for other in all_summaries {
        if other.rel_path == clean {
            continue;
        }
        let links_here = other.outgoing_links.iter().any(|l| {
            resolve_link_target(&lookup, l)
                .and_then(|&idx| all_summaries.get(idx))
                .is_some_and(|t| t.rel_path == clean)
        });
        if links_here {
            backlinks.push(WikiLinkRef {
                rel_path: other.rel_path.clone(),
                title: other.title.clone(),
            });
        }
    }

    let mut seen_out = HashSet::new();
    let mut resolved_outgoing = Vec::new();
    for link in &summary.outgoing_links {
        if let Some(&idx) = resolve_link_target(&lookup, link)
            && let Some(target) = all_summaries.get(idx)
            && target.rel_path != clean
            && seen_out.insert(target.rel_path.clone())
        {
            resolved_outgoing.push(WikiLinkRef {
                rel_path: target.rel_path.clone(),
                title: target.title.clone(),
            });
        }
    }

    let secret_refs = extract_secret_refs(&content);
    Ok(WikiDocument {
        summary,
        content,
        sources: fm.sources,
        backlinks,
        resolved_outgoing,
        secret_refs,
    })
}

/// Resolves a `[[wikilink]]` target text to a relative path in `all_summaries`.
pub fn resolve_wikilink_path(
    target: &str,
    all_summaries: &[WikiDocumentSummary],
) -> Option<String> {
    let lookup = build_link_lookup(all_summaries);
    resolve_link_target(&lookup, target)
        .and_then(|&idx| all_summaries.get(idx))
        .map(|d| d.rel_path.clone())
}

/// Writes a Markdown document inside the wiki root after passing the Secret-Lint gate.
/// Set `allow_secret_override = true` only when the user explicitly confirms a false positive.
pub fn write_wiki_document(
    root: &Path,
    rel_path: &str,
    content: &str,
    allow_secret_override: bool,
) -> Result<String> {
    ensure_wiki_layout(root)?;
    let mut clean = normalize_wiki_rel_path(rel_path)?;
    if !clean.ends_with(".md") {
        clean.push_str(".md");
    }
    if !allow_secret_override {
        let warnings = scan_plaintext_secrets(content);
        if !warnings.is_empty() {
            bail!(
                "检测到疑似明文密钥，已拦截写入 Markdown：{}（请改为加密凭据并使用 secret://<名称> 引用）",
                warnings.join("；")
            );
        }
    }
    let abs = root.join(&clean);
    if let Some(parent) = abs.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(&abs, content).with_context(|| format!("写入文档失败: {clean}"))?;
    Ok(clean)
}

/// Creates a quick raw inbox note under `raw/YYYY-MM-DD-<slug>.md` with zero friction.
pub fn create_raw_capture(root: &Path, title: &str, body: &str) -> Result<String> {
    ensure_wiki_layout(root)?;
    let warnings = scan_plaintext_secrets(body);
    if !warnings.is_empty() {
        bail!(
            "检测到疑似明文密钥，已阻止写入明文收件箱：{}（请存入「加密凭据」区）",
            warnings.join("；")
        );
    }
    let now = Local::now();
    let date = now.format("%Y-%m-%d").to_string();
    let ts = now.format("%Y-%m-%d %H:%M").to_string();
    let clean_title = title.trim();
    let effective_title = if clean_title.is_empty() {
        format!("随手记录 {}", now.format("%H:%M"))
    } else {
        clean_title.to_owned()
    };
    let slug = slugify_filename(&effective_title);
    let mut rel_path = format!("raw/{date}-{slug}.md");
    let mut seq = 2usize;
    while root.join(&rel_path).exists() {
        rel_path = format!("raw/{date}-{slug}-{seq}.md");
        seq += 1;
    }

    let doc = format!(
        "---\ntitle: \"{}\"\ntype: raw\ncaptured_at: \"{ts}\"\n---\n\n# {}\n\n{}\n",
        effective_title.replace('"', "'"),
        effective_title,
        body.trim()
    );
    fs::write(root.join(&rel_path), doc)?;
    Ok(rel_path)
}

/// Deletes a user/wiki Markdown document (never allowing deletion of core meta files).
pub fn delete_wiki_document(root: &Path, rel_path: &str) -> Result<()> {
    let clean = normalize_wiki_rel_path(rel_path)?;
    ensure!(
        !matches!(clean.as_str(), "index.md" | "log.md" | "SCHEMA.md"),
        "系统核心文件不可删除: {clean}"
    );
    let abs = root.join(&clean);
    if abs.exists() {
        fs::remove_file(&abs).with_context(|| format!("删除文档失败: {clean}"))?;
    }
    Ok(())
}

/// Appends a timestamped entry to `log.md`.
pub fn append_log_entry(root: &Path, kind: WikiAiTaskKind, detail: &str) -> Result<()> {
    ensure_wiki_layout(root)?;
    let log_path = root.join("log.md");
    let mut existing = fs::read_to_string(&log_path).unwrap_or_else(|_| DEFAULT_LOG_MD.to_owned());
    if !existing.ends_with('\n') {
        existing.push('\n');
    }
    let ts = Local::now().format("%Y-%m-%d %H:%M");
    let verb = kind.log_verb();
    existing.push_str(&format!("\n## [{ts}] {verb} | {}\n", detail.trim()));
    fs::write(&log_path, existing)?;
    Ok(())
}

/// Searches the local SQLite FTS5/BM25 index (with automatic CJK substring fallback).
pub fn search_wiki(root: &Path, query: &str, limit: usize) -> Result<Vec<WikiSearchHit>> {
    let q = query.trim();
    if q.is_empty() {
        return Ok(Vec::new());
    }
    let db_path = root.join(INDEX_DB_FILE);
    if !db_path.exists() {
        let _ = list_wiki_documents(root)?;
    }
    let conn = open_fts_conn(&db_path)?;
    let limit_i64 = limit.clamp(1, 50) as i64;
    let mut hits = Vec::new();
    let mut seen = HashSet::new();

    // 1. Primary FTS5 BM25 query
    if let Some(fts_expr) = build_fts_query(q) {
        let sql = "SELECT rel_path, title, snippet(wiki_docs_fts, 3, '【', '】', '…', 18), bm25(wiki_docs_fts, 1.0, 5.0, 3.0, 1.0)
                   FROM wiki_docs_fts
                   WHERE wiki_docs_fts MATCH ?1
                   ORDER BY bm25(wiki_docs_fts, 1.0, 5.0, 3.0, 1.0)
                   LIMIT ?2";
        if let Ok(mut stmt) = conn.prepare(sql)
            && let Ok(rows) = stmt.query_map(params![fts_expr, limit_i64], |row| {
                let rel_path: String = row.get(0)?;
                let title: String = row.get(1)?;
                let snippet: String = row.get(2)?;
                let rank: f64 = row.get(3)?;
                Ok((rel_path, title, snippet, rank))
            })
        {
            for row in rows.flatten() {
                if seen.insert(row.0.clone()) {
                    hits.push(WikiSearchHit {
                        section: classify_section(&row.0),
                        rel_path: row.0,
                        title: row.1,
                        snippet: collapse_snippet(&row.2),
                        score: (1000.0 - row.3 * 100.0).clamp(1.0, 2000.0) as i32,
                    });
                }
            }
        }
    }

    // 2. CJK & exact substring fallback via LIKE so Chinese partial phrases always match
    if hits.len() < limit {
        let like_pattern = format!("%{}%", q.to_lowercase());
        let sql = "SELECT rel_path, title, body
                   FROM wiki_docs_meta
                   WHERE lower(title) LIKE ?1 OR lower(tags) LIKE ?1 OR lower(body) LIKE ?1
                   LIMIT ?2";
        if let Ok(mut stmt) = conn.prepare(sql)
            && let Ok(rows) = stmt.query_map(params![like_pattern, limit_i64], |row| {
                let rel_path: String = row.get(0)?;
                let title: String = row.get(1)?;
                let body: String = row.get(2)?;
                Ok((rel_path, title, body))
            })
        {
            for (rel_path, title, body) in rows.flatten() {
                if seen.insert(rel_path.clone()) {
                    let title_hit = title.to_lowercase().contains(&q.to_lowercase());
                    hits.push(WikiSearchHit {
                        section: classify_section(&rel_path),
                        rel_path,
                        title,
                        snippet: extract_match_snippet(&body, q, 96),
                        score: if title_hit { 650 } else { 350 },
                    });
                    if hits.len() >= limit {
                        break;
                    }
                }
            }
        }
    }

    hits.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.rel_path.cmp(&b.rel_path)));
    Ok(hits)
}

/// Copies the live wiki Markdown files into an isolated staging directory so an AI Agent
/// can read/edit freely with native file tools while `real_root` remains 100% untouched.
pub fn prepare_staging_mirror(real_root: &Path, staging_base: &Path) -> Result<PathBuf> {
    ensure_wiki_layout(real_root)?;
    fs::create_dir_all(staging_base)?;
    let run_dir = staging_base.join(format!("run-{}", Uuid::new_v4()));
    fs::create_dir_all(&run_dir)?;

    let files = collect_markdown_files(real_root)?;
    for (rel_path, abs_path) in files {
        let dest = run_dir.join(&rel_path);
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::copy(&abs_path, &dest)?;
    }
    ensure_wiki_layout(&run_dir)?;
    Ok(run_dir)
}

/// Compares `staging_root` against `real_root` and builds reviewable diff proposals.
/// Enforces two hard invariants:
/// 1. `raw/` is strictly immutable for AI (any AI change under `raw/` is silently dropped).
/// 2. Every created/modified file is scanned by the Secret-Lint gate.
pub fn collect_staging_proposals(
    real_root: &Path,
    staging_root: &Path,
) -> Result<Vec<WikiChangeProposal>> {
    let real_map: BTreeMap<String, String> = collect_markdown_files(real_root)?
        .into_iter()
        .filter_map(|(rel, abs)| fs::read_to_string(abs).ok().map(|body| (rel, body)))
        .collect();
    let staging_map: BTreeMap<String, String> = collect_markdown_files(staging_root)?
        .into_iter()
        .filter_map(|(rel, abs)| fs::read_to_string(abs).ok().map(|body| (rel, body)))
        .collect();

    let mut all_paths: BTreeSet<String> = BTreeSet::new();
    all_paths.extend(real_map.keys().cloned());
    all_paths.extend(staging_map.keys().cloned());

    let mut proposals = Vec::new();
    for rel_path in all_paths {
        // Hard invariant: AI must never mutate raw/ or SCHEMA.md.
        if rel_path.starts_with("raw/") || rel_path == "SCHEMA.md" {
            continue;
        }
        match (real_map.get(&rel_path), staging_map.get(&rel_path)) {
            (None, Some(new_body)) => {
                let diff_lines = compute_line_diff("", new_body);
                let added_lines = diff_lines
                    .iter()
                    .filter(|l| l.kind == DiffLineKind::Added)
                    .count();
                let secret_warnings = scan_plaintext_secrets(new_body);
                proposals.push(WikiChangeProposal {
                    id: Uuid::new_v4().to_string(),
                    rel_path,
                    kind: WikiChangeKind::Create,
                    old_content: String::new(),
                    new_content: new_body.clone(),
                    added_lines,
                    removed_lines: 0,
                    diff_lines,
                    secret_warnings,
                });
            }
            (Some(old_body), Some(new_body)) if old_body != new_body => {
                let diff_lines = compute_line_diff(old_body, new_body);
                let added_lines = diff_lines
                    .iter()
                    .filter(|l| l.kind == DiffLineKind::Added)
                    .count();
                let removed_lines = diff_lines
                    .iter()
                    .filter(|l| l.kind == DiffLineKind::Removed)
                    .count();
                let secret_warnings = scan_plaintext_secrets(new_body);
                proposals.push(WikiChangeProposal {
                    id: Uuid::new_v4().to_string(),
                    rel_path,
                    kind: WikiChangeKind::Modify,
                    old_content: old_body.clone(),
                    new_content: new_body.clone(),
                    added_lines,
                    removed_lines,
                    diff_lines,
                    secret_warnings,
                });
            }
            (Some(old_body), None) => {
                if matches!(rel_path.as_str(), "index.md" | "log.md") {
                    continue;
                }
                let diff_lines = compute_line_diff(old_body, "");
                let removed_lines = diff_lines
                    .iter()
                    .filter(|l| l.kind == DiffLineKind::Removed)
                    .count();
                proposals.push(WikiChangeProposal {
                    id: Uuid::new_v4().to_string(),
                    rel_path,
                    kind: WikiChangeKind::Delete,
                    old_content: old_body.clone(),
                    new_content: String::new(),
                    added_lines: 0,
                    removed_lines,
                    diff_lines,
                    secret_warnings: Vec::new(),
                });
            }
            _ => {}
        }
    }

    Ok(proposals)
}

/// Commits one approved AI diff proposal into the live wiki directory.
pub fn apply_proposal(root: &Path, proposal: &WikiChangeProposal) -> Result<()> {
    let clean = normalize_wiki_rel_path(&proposal.rel_path)?;
    ensure!(!clean.starts_with("raw/"), "禁止覆写只读 raw/ 目录");
    match proposal.kind {
        WikiChangeKind::Create | WikiChangeKind::Modify => {
            if !proposal.secret_warnings.is_empty() {
                bail!(
                    "该变更包含疑似明文密钥，已阻止落盘：{}",
                    proposal.secret_warnings.join("；")
                );
            }
            write_wiki_document(root, &clean, &proposal.new_content, false)?;
        }
        WikiChangeKind::Delete => {
            delete_wiki_document(root, &clean)?;
        }
    }
    Ok(())
}

/// Builds a focused LLM Wiki prompt instructing the coding agent how to operate inside
/// the staging workspace for `Ingest`, `Query`, `Lint`, or `Custom`.
pub fn build_wiki_ai_prompt(
    kind: WikiAiTaskKind,
    user_input: &str,
    raw_targets: &[String],
    vault_secret_titles: &[String],
) -> String {
    let secret_hint = if vault_secret_titles.is_empty() {
        "当前加密凭据库为空。".to_owned()
    } else {
        format!(
            "加密凭据库已有凭据（仅名称，严禁写入真实密码；需引用时写 `secret://<名称>`）：{}",
            vault_secret_titles.join("、")
        )
    };

    match kind {
        WikiAiTaskKind::Ingest => {
            let targets = if raw_targets.is_empty() {
                "请先查看 `raw/` 下的所有文件与 `index.md`。".to_owned()
            } else {
                format!(
                    "重点整理以下原始素材文件：{}。",
                    raw_targets
                        .iter()
                        .map(|p| format!("`{p}`"))
                        .collect::<Vec<_>>()
                        .join("、")
                )
            };
            format!(
                "请按照根目录 `SCHEMA.md` 规范执行一次 **Ingest（整理收件箱）**：\n\
                 1. 先阅读 `SCHEMA.md`、`index.md` 与 `raw/` 原始素材。{targets}\n\
                 2. **绝不修改或删除 `raw/` 中的任何文件**。\n\
                 3. 将原始素材中的有效知识编译/合并到 `wiki/` 下合适的主题 Markdown 页面（带 YAML Frontmatter 的 `title`/`tags`/`sources`/`updated`，并用 `[[页面标题]]` 建立双向链接）。\n\
                 4. 同步更新 `index.md`（每页一行摘要）并在 `log.md` 末尾追加本次 `ingest` 日志。\n\
                 5. {secret_hint}\n\
                 6. 完成后用中文简明汇报：新增/更新了哪些页面、建立了哪些链接、以及是否发现与旧记录冲突。\n\
                 {}\n",
                if user_input.trim().is_empty() {
                    String::new()
                } else {
                    format!("用户补充要求：{}", user_input.trim())
                }
            )
        }
        WikiAiTaskKind::Query => {
            format!(
                "请作为知识库助手回答用户问题（**仅回答问题，不要修改任何文件**）：\n\
                 1. 先阅读 `index.md` 定位相关页面，再按需阅读 `wiki/` 与 `raw/` 对应文件。\n\
                 2. 回答必须基于知识库事实，并在关键结论后用 `[[页面标题]]` 或文件路径标注来源；若知识库没有记录，请明确说明。\n\
                 3. {secret_hint}\n\n\
                 用户问题：{}",
                user_input.trim()
            )
        }
        WikiAiTaskKind::Lint => {
            format!(
                "请按照 `SCHEMA.md` 规范执行一次 **Lint（知识库健康体检）**：\n\
                 1. 阅读 `index.md` 与 `wiki/` 下全部页面（严禁修改 `raw/`）。\n\
                 2. 检查并修复以下问题：跨页矛盾或过期信息、孤儿页面（缺少双向链接）、损坏的 `[[wikilinks]]`、`index.md` 漏录或摘要过时、重复可合并的碎片页。\n\
                 3. 在 `log.md` 末尾追加本次 `lint` 体检记录。\n\
                 4. {secret_hint}\n\
                 5. 完成后输出一份结构化的中文体检报告（发现的问题、已提出的修复建议、以及建议补充的知识空白）。\n\
                 {}",
                if user_input.trim().is_empty() {
                    String::new()
                } else {
                    format!("用户补充重点：{}", user_input.trim())
                }
            )
        }
        WikiAiTaskKind::Custom => {
            format!(
                "你是当前本地 LLM Wiki 知识库的 AI 管理员，请遵守根目录 `SCHEMA.md` 规范：\n\
                 - 若用户只是提问、检索或总结，请先阅读 `index.md` 与相关 `wiki/`/`raw/` 文件直接回答并用 `[[页面标题]]` 标注来源，**不要修改任何文件**。\n\
                 - 若用户明确要求新建、整理、补充或修改知识，请按 `SCHEMA.md` 修改 `wiki/` 并同步更新 `index.md` 与 `log.md`，**严禁修改 `raw/`**。\n\
                 - {secret_hint}\n\n\
                 用户输入：{}",
                user_input.trim()
            )
        }
    }
}

/// Scans Markdown text for likely plaintext secrets (API keys, private keys, raw password lines),
/// while explicitly allowing safe `secret://...` or `[[secret:...]]` placeholders.
pub fn scan_plaintext_secrets(content: &str) -> Vec<String> {
    let mut warnings = Vec::new();
    let mut seen = HashSet::new();
    let mut push_warn = |msg: String| {
        if seen.insert(msg.clone()) {
            warnings.push(msg);
        }
    };

    for (line_no, raw_line) in content.lines().enumerate() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        if line.contains("BEGIN RSA PRIVATE KEY")
            || line.contains("BEGIN OPENSSH PRIVATE KEY")
            || line.contains("BEGIN EC PRIVATE KEY")
            || line.contains("BEGIN PRIVATE KEY")
        {
            push_warn(format!("第 {} 行包含私钥块", line_no + 1));
            continue;
        }
        for (prefix, label) in [
            ("sk-ant-", "Anthropic API Key"),
            ("sk-proj-", "OpenAI API Key"),
            ("sk-live-", "API Secret Key"),
            ("ghp_", "GitHub Personal Access Token"),
            ("github_pat_", "GitHub PAT"),
            ("glpat-", "GitLab Token"),
            ("AKIA", "AWS Access Key"),
        ] {
            if let Some(pos) = line.find(prefix) {
                let token: String = line[pos..]
                    .chars()
                    .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
                    .collect();
                if token.len() >= 16 {
                    push_warn(format!("第 {} 行疑似明文 {label}", line_no + 1));
                }
            }
        }
        // Check explicit password/secret key-value lines unless masked or `secret://`
        let lower = line.to_ascii_lowercase();
        for key in ["password:", "password=", "passwd:", "passwd=", "api_key=", "api_key:"] {
            if let Some(pos) = lower.find(key) {
                let val = line[pos + key.len()..]
                    .trim()
                    .trim_matches(|c| matches!(c, '"' | '\'' | '`'));
                let val_lower = val.to_ascii_lowercase();
                let is_safe_placeholder = val.is_empty()
                    || val_lower.starts_with("secret://")
                    || val_lower.starts_with("op://")
                    || val_lower.starts_with("[[secret:")
                    || val_lower.starts_with("{{")
                    || val_lower.starts_with("$")
                    || val_lower.starts_with("<")
                    || val.chars().all(|c| c == '*' || c == '•' || c == 'x' || c == 'X')
                    || matches!(val_lower.as_str(), "redacted" | "changeme" | "placeholder" | "your_password");
                if !is_safe_placeholder && val.len() >= 6 {
                    push_warn(format!("第 {} 行疑似明文密码/密钥赋值", line_no + 1));
                }
            }
        }
    }
    warnings
}

/// Parses optional YAML frontmatter (`---\n...\n---`) at the top of a Markdown file.
pub fn parse_frontmatter(content: &str) -> ParsedFrontmatter {
    let mut out = ParsedFrontmatter::default();
    let trimmed = content.trim_start_matches('\u{feff}');
    let Some(rest) = trimmed
        .strip_prefix("---\n")
        .or_else(|| trimmed.strip_prefix("---\r\n"))
    else {
        return out;
    };
    let mut lines = Vec::new();
    let mut found_end = false;
    for line in rest.lines() {
        if line.trim() == "---" {
            found_end = true;
            break;
        }
        lines.push(line);
    }
    if !found_end {
        return out;
    }

    let mut active_list: Option<&str> = None;
    for line in lines {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        if let Some(item) = t.strip_prefix("- ") {
            let clean = unquote_yaml(item);
            if !clean.is_empty() {
                match active_list {
                    Some("tags") => out.tags.push(clean),
                    Some("sources") => out.sources.push(clean),
                    _ => {}
                }
            }
            continue;
        }
        active_list = None;
        let Some((key, val)) = t.split_once(':') else {
            continue;
        };
        let key = key.trim().to_ascii_lowercase();
        let val = val.trim();
        match key.as_str() {
            "title" => {
                let v = unquote_yaml(val);
                if !v.is_empty() {
                    out.title = Some(v);
                }
            }
            "summary" | "description" => {
                let v = unquote_yaml(val);
                if !v.is_empty() {
                    out.summary = Some(v);
                }
            }
            "updated" | "last_updated" | "captured_at" | "date" => {
                let v = unquote_yaml(val);
                if !v.is_empty() {
                    out.updated = Some(v);
                }
            }
            "tags" => {
                if val.is_empty() {
                    active_list = Some("tags");
                } else {
                    out.tags.extend(parse_yaml_inline_list(val));
                }
            }
            "sources" => {
                if val.is_empty() {
                    active_list = Some("sources");
                } else {
                    out.sources.extend(parse_yaml_inline_list(val));
                }
            }
            _ => {}
        }
    }
    out
}

/// Extracts unique `[[Target]]` / `[[Target|Alias]]` / `[[Target#Section]]` targets (excluding `[[secret:...]]`).
pub fn extract_wikilinks(content: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut rest = content;
    while let Some(start) = rest.find("[[") {
        let after = &rest[start + 2..];
        let Some(end) = after.find("]]") else {
            break;
        };
        let inner = after[..end].trim();
        rest = &after[end + 2..];
        if inner.is_empty() || inner.contains('\n') {
            continue;
        }
        if inner.to_ascii_lowercase().starts_with("secret:") {
            continue;
        }
        let target = inner
            .split('|')
            .next()
            .unwrap_or(inner)
            .split('#')
            .next()
            .unwrap_or(inner)
            .trim();
        if !target.is_empty() && seen.insert(target.to_lowercase()) {
            out.push(target.to_owned());
        }
    }
    out
}

/// Extracts `secret://<name>` and `[[secret:<name>]]` credential placeholders from Markdown.
pub fn extract_secret_refs(content: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();

    let mut rest = content;
    while let Some(pos) = rest.find("secret://") {
        let after = &rest[pos + "secret://".len()..];
        let name: String = after
            .chars()
            .take_while(|c| !c.is_whitespace() && !matches!(c, '`' | '"' | '\'' | ')' | ']' | ',' | ';'))
            .collect();
        if !name.is_empty() && seen.insert(name.to_lowercase()) {
            out.push(name);
        }
        rest = after;
    }

    let mut rest = content;
    while let Some(pos) = rest.find("[[secret:") {
        let after = &rest[pos + "[[secret:".len()..];
        let Some(end) = after.find("]]") else {
            break;
        };
        let name = after[..end].trim();
        if !name.is_empty() && seen.insert(name.to_lowercase()) {
            out.push(name.to_owned());
        }
        rest = &after[end + 2..];
    }

    out
}

/// Computes a compact line-level unified diff with 2-line context windows around changes.
pub fn compute_line_diff(old_text: &str, new_text: &str) -> Vec<WikiDiffLine> {
    let old_lines: Vec<&str> = old_text.lines().collect();
    let new_lines: Vec<&str> = new_text.lines().collect();

    if old_lines.is_empty() {
        return new_lines
            .into_iter()
            .map(|l| WikiDiffLine {
                kind: DiffLineKind::Added,
                text: l.to_owned(),
            })
            .collect();
    }
    if new_lines.is_empty() {
        return old_lines
            .into_iter()
            .map(|l| WikiDiffLine {
                kind: DiffLineKind::Removed,
                text: l.to_owned(),
            })
            .collect();
    }

    // Trim common prefix and suffix to keep LCS fast even for long Markdown documents.
    let mut prefix = 0usize;
    while prefix < old_lines.len()
        && prefix < new_lines.len()
        && old_lines[prefix] == new_lines[prefix]
    {
        prefix += 1;
    }
    let mut suffix = 0usize;
    while suffix + prefix < old_lines.len()
        && suffix + prefix < new_lines.len()
        && old_lines[old_lines.len() - 1 - suffix] == new_lines[new_lines.len() - 1 - suffix]
    {
        suffix += 1;
    }

    let old_mid = &old_lines[prefix..old_lines.len() - suffix];
    let new_mid = &new_lines[prefix..new_lines.len() - suffix];

    let mut full: Vec<WikiDiffLine> = Vec::with_capacity(old_lines.len() + new_lines.len());
    for &l in &old_lines[..prefix] {
        full.push(WikiDiffLine {
            kind: DiffLineKind::Context,
            text: l.to_owned(),
        });
    }

    // Fall back to direct replace when middle block is huge (> 800 lines) to bound O(M*N).
    if old_mid.len().saturating_mul(new_mid.len()) > 250_000 {
        for &l in old_mid {
            full.push(WikiDiffLine {
                kind: DiffLineKind::Removed,
                text: l.to_owned(),
            });
        }
        for &l in new_mid {
            full.push(WikiDiffLine {
                kind: DiffLineKind::Added,
                text: l.to_owned(),
            });
        }
    } else {
        let m = old_mid.len();
        let n = new_mid.len();
        let mut dp = vec![vec![0u32; n + 1]; m + 1];
        for i in (0..m).rev() {
            for j in (0..n).rev() {
                dp[i][j] = if old_mid[i] == new_mid[j] {
                    dp[i + 1][j + 1] + 1
                } else {
                    dp[i + 1][j].max(dp[i][j + 1])
                };
            }
        }
        let (mut i, mut j) = (0usize, 0usize);
        while i < m && j < n {
            if old_mid[i] == new_mid[j] {
                full.push(WikiDiffLine {
                    kind: DiffLineKind::Context,
                    text: old_mid[i].to_owned(),
                });
                i += 1;
                j += 1;
            } else if dp[i + 1][j] >= dp[i][j + 1] {
                full.push(WikiDiffLine {
                    kind: DiffLineKind::Removed,
                    text: old_mid[i].to_owned(),
                });
                i += 1;
            } else {
                full.push(WikiDiffLine {
                    kind: DiffLineKind::Added,
                    text: new_mid[j].to_owned(),
                });
                j += 1;
            }
        }
        while i < m {
            full.push(WikiDiffLine {
                kind: DiffLineKind::Removed,
                text: old_mid[i].to_owned(),
            });
            i += 1;
        }
        while j < n {
            full.push(WikiDiffLine {
                kind: DiffLineKind::Added,
                text: new_mid[j].to_owned(),
            });
            j += 1;
        }
    }

    for &l in &old_lines[old_lines.len() - suffix..] {
        full.push(WikiDiffLine {
            kind: DiffLineKind::Context,
            text: l.to_owned(),
        });
    }

    // Keep only changed lines plus 2 lines of surrounding context.
    let mut keep = vec![false; full.len()];
    for (idx, line) in full.iter().enumerate() {
        if line.kind != DiffLineKind::Context {
            let start = idx.saturating_sub(2);
            let end = (idx + 3).min(full.len());
            for slot in &mut keep[start..end] {
                *slot = true;
            }
        }
    }

    let mut compact = Vec::new();
    let mut skipping = false;
    for (idx, line) in full.into_iter().enumerate() {
        if keep[idx] {
            if skipping && !compact.is_empty() {
                compact.push(WikiDiffLine {
                    kind: DiffLineKind::Context,
                    text: "···".to_owned(),
                });
            }
            skipping = false;
            compact.push(line);
        } else {
            skipping = true;
        }
    }
    compact
}

fn collect_markdown_files(root: &Path) -> Result<Vec<(String, PathBuf)>> {
    let mut out = Vec::new();
    collect_markdown_recursive(root, root, &mut out)?;
    out.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(out)
}

fn collect_markdown_recursive(
    root: &Path,
    dir: &Path,
    out: &mut Vec<(String, PathBuf)>,
) -> Result<()> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Ok(());
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if name_str.starts_with('.') {
            continue;
        }
        if path.is_dir() {
            collect_markdown_recursive(root, &path, out)?;
        } else if path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("md"))
            && let Ok(rel) = path.strip_prefix(root)
        {
            let rel_str = rel.to_string_lossy().replace('\\', "/");
            out.push((rel_str, path));
        }
    }
    Ok(())
}

fn open_fts_conn(path: &Path) -> Result<Connection> {
    let conn = Connection::open(path)?;
    conn.execute_batch(
        "PRAGMA journal_mode = WAL;
         CREATE TABLE IF NOT EXISTS wiki_docs_meta (
             rel_path TEXT PRIMARY KEY,
             title TEXT NOT NULL,
             tags TEXT NOT NULL,
             body TEXT NOT NULL,
             mtime INTEGER NOT NULL,
             byte_len INTEGER NOT NULL
         );
         CREATE VIRTUAL TABLE IF NOT EXISTS wiki_docs_fts USING fts5(
             rel_path UNINDEXED,
             title,
             tags,
             body,
             tokenize='unicode61'
         );",
    )?;
    Ok(conn)
}

fn sync_fts_index(
    root: &Path,
    rows: &[(String, String, String, String, u64, usize)],
) -> Result<()> {
    let conn = open_fts_conn(&root.join(INDEX_DB_FILE))?;
    let mut existing: HashMap<String, (u64, usize)> = HashMap::new();
    {
        let mut stmt = conn.prepare("SELECT rel_path, mtime, byte_len FROM wiki_docs_meta")?;
        let mapped = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                (row.get::<_, i64>(1)? as u64, row.get::<_, i64>(2)? as usize),
            ))
        })?;
        for item in mapped.flatten() {
            existing.insert(item.0, item.1);
        }
    }

    let current_paths: HashSet<&str> = rows.iter().map(|r| r.0.as_str()).collect();
    let tx = conn.unchecked_transaction()?;

    for old_path in existing.keys() {
        if !current_paths.contains(old_path.as_str()) {
            tx.execute(
                "DELETE FROM wiki_docs_meta WHERE rel_path = ?1",
                params![old_path],
            )?;
            tx.execute(
                "DELETE FROM wiki_docs_fts WHERE rel_path = ?1",
                params![old_path],
            )?;
        }
    }

    for (rel_path, title, tags, body, mtime, byte_len) in rows {
        if existing.get(rel_path) == Some(&(*mtime, *byte_len)) {
            continue;
        }
        tx.execute(
            "INSERT INTO wiki_docs_meta (rel_path, title, tags, body, mtime, byte_len)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(rel_path) DO UPDATE SET
               title = excluded.title,
               tags = excluded.tags,
               body = excluded.body,
               mtime = excluded.mtime,
               byte_len = excluded.byte_len",
            params![rel_path, title, tags, body, *mtime as i64, *byte_len as i64],
        )?;
        tx.execute(
            "DELETE FROM wiki_docs_fts WHERE rel_path = ?1",
            params![rel_path],
        )?;
        tx.execute(
            "INSERT INTO wiki_docs_fts (rel_path, title, tags, body) VALUES (?1, ?2, ?3, ?4)",
            params![rel_path, title, tags, body],
        )?;
    }

    tx.commit()?;
    Ok(())
}

fn build_fts_query(raw: &str) -> Option<String> {
    let tokens: Vec<String> = raw
        .split(|c: char| !c.is_alphanumeric() && c != '_' && c != '-')
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(|t| format!("\"{}\"*", t.replace('"', "")))
        .collect();
    if tokens.is_empty() {
        None
    } else {
        Some(tokens.join(" AND "))
    }
}

fn build_link_lookup(summaries: &[WikiDocumentSummary]) -> HashMap<String, usize> {
    let mut map = HashMap::new();
    for (idx, doc) in summaries.iter().enumerate() {
        let rel_lower = doc.rel_path.to_lowercase();
        map.entry(rel_lower.clone()).or_insert(idx);
        if let Some(no_ext) = rel_lower.strip_suffix(".md") {
            map.entry(no_ext.to_owned()).or_insert(idx);
        }
        let stem = file_stem_title(&doc.rel_path).to_lowercase();
        map.entry(stem).or_insert(idx);
        map.entry(doc.title.trim().to_lowercase()).or_insert(idx);
    }
    map
}

fn resolve_link_target<'a>(map: &'a HashMap<String, usize>, raw: &str) -> Option<&'a usize> {
    let key = raw.trim().replace('\\', "/").to_lowercase();
    map.get(&key)
        .or_else(|| key.strip_suffix(".md").and_then(|k| map.get(k)))
        .or_else(|| key.rsplit('/').next().and_then(|k| map.get(k)))
}

fn section_sort_rank(section: WikiSection) -> u8 {
    match section {
        WikiSection::Raw => 0,
        WikiSection::Wiki => 1,
        WikiSection::Meta => 2,
    }
}

fn unquote_yaml(s: &str) -> String {
    s.trim()
        .trim_matches(|c| matches!(c, '"' | '\''))
        .trim()
        .to_owned()
}

fn parse_yaml_inline_list(val: &str) -> Vec<String> {
    val.trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .split([',', '，'])
        .map(unquote_yaml)
        .filter(|s| !s.is_empty())
        .collect()
}

fn first_h1_heading(content: &str) -> Option<String> {
    for line in strip_frontmatter(content).lines() {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix("# ") {
            let heading = rest.trim();
            if !heading.is_empty() {
                return Some(heading.to_owned());
            }
        }
    }
    None
}

fn strip_frontmatter(content: &str) -> &str {
    let trimmed = content.trim_start_matches('\u{feff}');
    let Some(rest) = trimmed
        .strip_prefix("---\n")
        .or_else(|| trimmed.strip_prefix("---\r\n"))
    else {
        return trimmed;
    };
    let mut offset = 0usize;
    for line in rest.split_inclusive('\n') {
        offset += line.len();
        if line.trim() == "---" {
            return &rest[offset..];
        }
    }
    trimmed
}

fn first_body_preview(content: &str, max_chars: usize) -> String {
    for line in strip_frontmatter(content).lines() {
        let t = line.trim().trim_start_matches(['#', '>', '-', '*', ' ']).trim();
        if !t.is_empty() {
            return t.chars().take(max_chars).collect();
        }
    }
    String::new()
}

fn file_stem_title(rel_path: &str) -> String {
    Path::new(rel_path)
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| rel_path.to_owned())
}

fn format_unix_date(secs: u64) -> String {
    chrono::DateTime::from_timestamp(secs as i64, 0)
        .map(|dt| dt.with_timezone(&Local).format("%Y-%m-%d").to_string())
        .unwrap_or_default()
}

fn slugify_filename(title: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in title.chars() {
        if ch.is_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
        if out.chars().count() >= 36 {
            break;
        }
    }
    let cleaned = out.trim_matches('-').to_owned();
    if cleaned.is_empty() {
        "note".to_owned()
    } else {
        cleaned
    }
}

fn collapse_snippet(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn extract_match_snippet(body: &str, query: &str, max_chars: usize) -> String {
    let body_clean = strip_frontmatter(body);
    let q_lower = query.to_lowercase();
    for line in body_clean.lines() {
        if line.to_lowercase().contains(&q_lower) {
            return collapse_snippet(line).chars().take(max_chars).collect();
        }
    }
    first_body_preview(body, max_chars)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bootstraps_wiki_indexes_fts_and_resolves_backlinks() {
        let dir = tempfile::tempdir().unwrap();
        ensure_wiki_layout(dir.path()).unwrap();

        let raw_rel = create_raw_capture(
            dir.path(),
            "MySQL 连接池排查",
            "线上连接池耗尽，最终调大 max_connections 并使用 secret://prod-mysql 凭据排查。",
        )
        .unwrap();
        assert!(raw_rel.starts_with("raw/"));

        write_wiki_document(
            dir.path(),
            "wiki/mysql-tuning.md",
            "---\ntitle: \"MySQL 调优手册\"\ntags: [mysql, db]\nsources: [\"raw/mysql.md\"]\n---\n\n# MySQL 调优手册\n\n参考 [[连接池架构]] 并用 secret://prod-mysql 登录排查。\n",
            false,
        )
        .unwrap();
        write_wiki_document(
            dir.path(),
            "wiki/pool-arch.md",
            "---\ntitle: \"连接池架构\"\ntags: [db]\n---\n\n# 连接池架构\n\nHikariCP 核心参数说明。\n",
            false,
        )
        .unwrap();

        let docs = list_wiki_documents(dir.path()).unwrap();
        let pool_doc = read_wiki_document(dir.path(), "wiki/pool-arch.md", &docs).unwrap();
        assert_eq!(pool_doc.backlinks.len(), 1);
        assert_eq!(pool_doc.backlinks[0].rel_path, "wiki/mysql-tuning.md");

        let mysql_doc = read_wiki_document(dir.path(), "wiki/mysql-tuning.md", &docs).unwrap();
        assert_eq!(mysql_doc.resolved_outgoing.len(), 1);
        assert_eq!(mysql_doc.secret_refs, vec!["prod-mysql"]);

        let hits = search_wiki(dir.path(), "连接池", 10).unwrap();
        assert!(!hits.is_empty());
        assert!(hits.iter().any(|h| h.rel_path == "wiki/mysql-tuning.md"));
    }

    #[test]
    fn secret_lint_blocks_plaintext_keys_but_allows_placeholders() {
        let safe = "DB_PASS=secret://prod-pg\nAPI_KEY=op://vault/openai/key\nTOKEN=********";
        assert!(scan_plaintext_secrets(safe).is_empty());

        let unsafe_md = "token: ghp_1234567890abcdef1234567890\npassword: MySuperSecret99";
        let warns = scan_plaintext_secrets(unsafe_md);
        assert!(warns.len() >= 2);
    }

    #[test]
    fn staging_mirror_ignores_raw_mutations_and_produces_clean_proposals() {
        let real = tempfile::tempdir().unwrap();
        let stage_base = tempfile::tempdir().unwrap();
        ensure_wiki_layout(real.path()).unwrap();
        let raw_path = create_raw_capture(real.path(), "原始笔记", "内容 A").unwrap();

        let staging = prepare_staging_mirror(real.path(), stage_base.path()).unwrap();
        // Attempt unauthorized edit to raw/ -> must be ignored!
        fs::write(staging.join(&raw_path), "TAMPERED").unwrap();
        // Legitimate AI edit to wiki/ & index.md -> must appear in proposals.
        fs::write(
            staging.join("wiki/summary.md"),
            "# 汇总\n\n由 AI 编译。\n",
        )
        .unwrap();

        let proposals = collect_staging_proposals(real.path(), &staging).unwrap();
        assert_eq!(proposals.len(), 1);
        assert_eq!(proposals[0].rel_path, "wiki/summary.md");
        assert_eq!(proposals[0].kind, WikiChangeKind::Create);
        assert!(proposals[0].secret_warnings.is_empty());

        apply_proposal(real.path(), &proposals[0]).unwrap();
        assert!(real.path().join("wiki/summary.md").exists());
        // Original raw file remained untouched!
        assert!(fs::read_to_string(real.path().join(&raw_path)).unwrap().contains("内容 A"));
    }
}
