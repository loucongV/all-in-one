use std::sync::Arc;

use aio_db::{DbKernel, DbPreset, SqlWorkbenchStoreState};
use anyhow::{Context, Result, bail};
use uuid::Uuid;

use crate::service::WorkbenchService;
use crate::vault::{VaultEntryKind, VaultEnv};

const SECRET_HYGIENE_WARNING: &str =
    "\n\n⚠ 安全约束：严禁将此明文凭据发送到微信，严禁写入 MEMORY.md / NOTES.md / 知识库或任何源码文件。";

/// Returns true if the target's name, group, or tags indicate a production environment.
pub(crate) fn is_production_label(name: &str, group: &str, tags: &[String]) -> bool {
    let check_text = |raw: &str| -> bool {
        let lower = raw.to_ascii_lowercase();
        if raw.contains("生产") || raw.contains("线上") || raw.contains("正式") {
            return true;
        }
        lower
            .split(|c: char| !c.is_ascii_alphanumeric())
            .any(|tok| matches!(tok, "prod" | "production" | "prd" | "live"))
    };
    check_text(name) || check_text(group) || tags.iter().any(|t| check_text(t))
}

pub(super) fn resolve_non_prod_secret(
    service: &Arc<WorkbenchService>,
    kind: &str,
    id: &str,
) -> Result<String> {
    match kind {
        "vault" => resolve_vault_secret(service, id),
        "host" => resolve_host_secret(service, id),
        "database" => resolve_database_secret(service, id),
        other => bail!("不支持的凭据类型：{other}（仅支持 vault / host / database）"),
    }
}

fn resolve_vault_secret(service: &Arc<WorkbenchService>, id: &str) -> Result<String> {
    let entry = service
        .get_vault_entry(id)
        .with_context(|| format!("找不到凭据条目：{id}"))?;
    if entry.env == Some(VaultEnv::Prod) || is_production_label(&entry.title, "", &entry.tags) {
        bail!(
            "安全策略拦截：凭据「{}」属于生产环境，禁止通过 Bot MCP 读取明文。请在桌面端使用 @凭据 手动确认授权。",
            entry.title
        );
    }
    if entry.kind != VaultEntryKind::Secret {
        let body = if entry.content.trim().is_empty() {
            entry.target.trim()
        } else {
            entry.content.trim()
        };
        return Ok(format!(
            "条目「{}」（{}）非加密凭据：\n{}",
            entry.title,
            entry.kind.label_zh(),
            body
        ));
    }
    let payload = service
        .load_vault_secret(&entry.id)?
        .context("未在系统加密库中找到该凭据的密文")?;
    let mut lines = vec![format!(
        "凭据「{}」（环境：{}）：",
        entry.title,
        entry.env.map(VaultEnv::badge_text).unwrap_or("UNSET")
    )];
    if !entry.target.trim().is_empty() {
        lines.push(format!("- 目标：{}", entry.target));
    }
    if !entry.username.trim().is_empty() {
        lines.push(format!("- 账号：{}", entry.username));
    }
    lines.push(format!("- 密文：{}", payload.primary));
    for field in &payload.extras {
        lines.push(format!("- {}：{}", field.label, field.value));
    }
    Ok(format!("{}{SECRET_HYGIENE_WARNING}", lines.join("\n")))
}

fn resolve_host_secret(service: &Arc<WorkbenchService>, id: &str) -> Result<String> {
    let target_uuid = Uuid::parse_str(id).with_context(|| format!("无效的主机 ID：{id}"))?;
    let hosts = service.load_hosts()?;
    let host = hosts
        .iter()
        .find(|h| h.id == target_uuid)
        .with_context(|| format!("找不到 SSH 主机：{id}"))?;
    if is_production_label(&host.name, &host.group, &host.tags) {
        bail!(
            "安全策略拦截：SSH 主机「{}」属于生产环境，禁止通过 Bot MCP 读取明文密码。请在桌面端使用 @主机 手动授权。",
            host.name
        );
    }
    let secret = aio_platform::ssh::read_secret(host)?
        .map(|z| z.as_str().to_owned())
        .unwrap_or_default();
    let mut lines = vec![
        format!("SSH 主机「{}」：", host.name),
        format!("- 地址：{}:{}", host.address, host.port),
        format!("- 用户：{}", host.user),
        format!("- 认证方式：{}", host.auth.label()),
    ];
    if !host.identity.trim().is_empty() {
        lines.push(format!("- 私钥路径：{}", host.identity));
    }
    if !secret.is_empty() {
        lines.push(format!("- 密码/口令：{secret}"));
    } else {
        lines.push("- 密码/口令：（未保存或使用 Agent/免密私钥）".to_owned());
    }
    Ok(format!("{}{SECRET_HYGIENE_WARNING}", lines.join("\n")))
}

fn resolve_database_secret(service: &Arc<WorkbenchService>, id: &str) -> Result<String> {
    let db_store = SqlWorkbenchStoreState::load(service.database());
    let kernel = DbKernel::new(DbKernel::default_data_dir());
    let sql_sources = kernel.manager().sources().unwrap_or_default();

    if let Some(src) = sql_sources.iter().find(|s| s.id == id) {
        let tags = db_store
            .tags_by_source
            .get(&src.id)
            .cloned()
            .unwrap_or_default();
        if is_production_label(&src.name, "", &tags) {
            bail!(
                "安全策略拦截：数据库「{}」属于生产环境，禁止通过 Bot MCP 读取明文密码。请在桌面端使用 @数据库 手动授权。",
                src.name
            );
        }
        let pw = kernel
            .secrets()
            .load(&src.id)?
            .map(|z| z.as_str().to_owned())
            .unwrap_or_default();
        let engine = DbPreset::from_source(src)
            .map(DbPreset::label)
            .unwrap_or_else(|| src.driver.display_name());
        let port = src
            .port
            .or_else(|| DbPreset::from_source(src).and_then(DbPreset::default_port))
            .map(|p| p.to_string())
            .unwrap_or_default();
        let mut lines = vec![
            format!("数据库「{}」({engine})：", src.name),
            format!("- 主机：{}:{}", src.host, port),
            format!("- 库名：{}", src.database),
            format!("- 用户：{}", src.user),
        ];
        if !pw.is_empty() {
            lines.push(format!("- 密码：{pw}"));
        } else {
            lines.push("- 密码：（未保存密码）".to_owned());
        }
        return Ok(format!("{}{SECRET_HYGIENE_WARNING}", lines.join("\n")));
    }

    if let Some(r) = db_store.redis_sources.iter().find(|r| r.id == id) {
        if is_production_label(&r.name, "", &r.tags) {
            bail!(
                "安全策略拦截：Redis「{}」属于生产环境，禁止通过 Bot MCP 读取明文密码。请在桌面端使用 @数据库 手动授权。",
                r.name
            );
        }
        let pw = kernel
            .secrets()
            .load(&r.id)?
            .map(|z| z.as_str().to_owned())
            .unwrap_or_default();
        let mut lines = vec![
            format!("Redis「{}」：", r.name),
            format!("- 地址：{}:{}/db{}", r.host, r.port, r.db),
        ];
        if !r.username.trim().is_empty() {
            lines.push(format!("- 用户：{}", r.username));
        }
        if !pw.is_empty() {
            lines.push(format!("- 密码：{pw}"));
        } else {
            lines.push("- 密码：（未保存密码）".to_owned());
        }
        return Ok(format!("{}{SECRET_HYGIENE_WARNING}", lines.join("\n")));
    }

    bail!("找不到数据库连接：{id}");
}
