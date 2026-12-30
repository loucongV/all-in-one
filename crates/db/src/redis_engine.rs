//! Native Rust Redis engine supporting Standalone & Cluster deployments, TLS, Unix sockets,
//! `SCAN`-based incremental key discovery (never `KEYS *`), prefix tree grouping, typed value
//! inspection/editing, TTL updates, and raw CLI command execution.

use std::collections::BTreeMap;
use std::time::Instant;

use anyhow::{Context, Result, anyhow, bail};
use redis::cluster::ClusterClientBuilder;
use redis::{AsyncCommands, Cmd, Value};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Connection type matching IntelliJ DataGrip's `Connection type` selector.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectionType {
    #[default]
    Default,
    UnixSocket,
    UrlOnly,
}

impl ConnectionType {
    pub fn label(self) -> &'static str {
        match self {
            Self::Default => "默认",
            Self::UnixSocket => "Unix Socket",
            Self::UrlOnly => "仅 URL",
        }
    }
}

/// Redis topology mode.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RedisDeployMode {
    #[default]
    Standalone,
    Cluster,
}

impl RedisDeployMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Standalone => "单机 / 主从",
            Self::Cluster => "Cluster 集群",
        }
    }
}

/// Persisted configuration for a Redis data source (passwords stored separately in `DbSecretStore`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RedisSource {
    pub id: String,
    pub name: String,
    pub mode: RedisDeployMode,
    pub connection_type: ConnectionType,
    pub host: String,
    pub port: u16,
    /// Comma/newline separated `host:port` seed nodes for `RedisDeployMode::Cluster`.
    pub cluster_nodes: String,
    pub socket_path: String,
    pub url: String,
    /// Optional Redis 6+ ACL username.
    pub username: String,
    /// Logical database index (0..=15, Standalone only).
    pub db: u8,
    pub tls: bool,
    pub read_only: bool,
    pub save_password: bool,
    pub tags: Vec<String>,
    /// Optional linked AIO SSH Host ID for future tunnel forwarding.
    pub aio_ssh_host_id: Option<Uuid>,
}

impl Default for RedisSource {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            mode: RedisDeployMode::Standalone,
            connection_type: ConnectionType::Default,
            host: "127.0.0.1".into(),
            port: 6379,
            cluster_nodes: String::new(),
            socket_path: "/var/run/redis/redis-server.sock".into(),
            url: String::new(),
            username: String::new(),
            db: 0,
            tls: false,
            read_only: false,
            save_password: true,
            tags: Vec::new(),
            aio_ssh_host_id: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RedisKeySummary {
    pub key: String,
    pub key_type: String,
    pub ttl_secs: i64,
}

#[derive(Debug, Clone)]
pub struct RedisScanPage {
    pub keys: Vec<RedisKeySummary>,
    pub next_cursor: u64,
    pub done: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum RedisValue {
    String(String),
    Hash(Vec<(String, String)>),
    List(Vec<String>),
    Set(Vec<String>),
    ZSet(Vec<(String, f64)>),
    Other(String),
}

#[derive(Debug, Clone)]
pub struct RedisKeyDetail {
    pub key: String,
    pub key_type: String,
    pub ttl_secs: i64,
    pub value: RedisValue,
}

#[derive(Debug, Clone)]
pub struct RedisCommandOutput {
    pub command: String,
    pub output: String,
    pub elapsed_ms: f64,
}

/// Tree node produced by grouping Redis keys by `:` namespace delimiter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RedisKeyTreeNode {
    Folder {
        prefix: String,
        label: String,
        key_count: usize,
        children: Vec<RedisKeyTreeNode>,
    },
    Key {
        summary: RedisKeySummary,
        label: String,
    },
}

/// Groups a flat list of scanned Redis keys into a clean `:`-delimited hierarchy.
pub fn build_key_tree(keys: &[RedisKeySummary]) -> Vec<RedisKeyTreeNode> {
    #[derive(Default)]
    struct Builder {
        folders: BTreeMap<String, Builder>,
        leaves: Vec<(String, RedisKeySummary)>,
    }

    impl Builder {
        fn insert(&mut self, parts: &[&str], summary: RedisKeySummary) {
            if parts.len() <= 1 {
                let label = parts.first().copied().unwrap_or(&summary.key).to_owned();
                self.leaves.push((label, summary));
                return;
            }
            self.folders
                .entry(parts[0].to_owned())
                .or_default()
                .insert(&parts[1..], summary);
        }

        fn build(self, parent_prefix: &str) -> (Vec<RedisKeyTreeNode>, usize) {
            let mut nodes = Vec::new();
            let mut total = 0usize;
            for (name, sub) in self.folders {
                let prefix = if parent_prefix.is_empty() {
                    format!("{name}:")
                } else {
                    format!("{parent_prefix}{name}:")
                };
                let (children, count) = sub.build(&prefix);
                total += count;
                nodes.push(RedisKeyTreeNode::Folder {
                    prefix,
                    label: name,
                    key_count: count,
                    children,
                });
            }
            for (label, summary) in self.leaves {
                total += 1;
                nodes.push(RedisKeyTreeNode::Key { summary, label });
            }
            (nodes, total)
        }
    }

    let mut root = Builder::default();
    for item in keys {
        let parts: Vec<&str> = item.key.split(':').collect();
        root.insert(&parts, item.clone());
    }
    root.build("").0
}

/// Tokenizes a Redis CLI command line respecting single and double quoted arguments.
pub fn tokenize_redis_command(line: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut chars = line.chars().peekable();

    while let Some(ch) = chars.next() {
        match quote {
            Some(q) => {
                if ch == '\\'
                    && let Some(next) = chars.next()
                {
                    cur.push(next);
                } else if ch == q {
                    quote = None;
                } else {
                    cur.push(ch);
                }
            }
            None => {
                if ch == '"' || ch == '\'' {
                    quote = Some(ch);
                } else if ch.is_whitespace() {
                    if !cur.is_empty() {
                        args.push(std::mem::take(&mut cur));
                    }
                } else {
                    cur.push(ch);
                }
            }
        }
    }
    if !cur.is_empty() {
        args.push(cur);
    }
    args
}

/// Checks whether a tokenized Redis command mutates data or exposes sensitive server config
/// (subcommand-aware read-only safety guard).
pub fn is_mutating_redis_command(args: &[String]) -> bool {
    let Some(cmd) = args.first() else {
        return true;
    };
    let cmd_upper = cmd.to_ascii_uppercase();
    let sub_upper = args.get(1).map(|s| s.to_ascii_uppercase());
    match cmd_upper.as_str() {
        "PING" | "ECHO" | "INFO" | "DBSIZE" | "TIME" | "GET" | "MGET" | "STRLEN" | "EXISTS"
        | "TYPE" | "TTL" | "PTTL" | "SCAN" | "HGET" | "HGETALL" | "HKEYS" | "HVALS" | "HLEN"
        | "HEXISTS" | "HSCAN" | "LRANGE" | "LLEN" | "LINDEX" | "SMEMBERS" | "SCARD"
        | "SISMEMBER" | "SSCAN" | "ZRANGE" | "ZREVRANGE" | "ZCARD" | "ZSCORE" | "ZRANK"
        | "ZSCAN" | "XLEN" | "XRANGE" | "XREVRANGE" | "SELECT" => false,
        "CLUSTER" => !matches!(
            sub_upper.as_deref(),
            Some("INFO" | "NODES" | "SLOTS" | "SHARDS" | "KEYSLOT" | "COUNTKEYSINSLOT")
        ),
        "CLIENT" => !matches!(sub_upper.as_deref(), Some("LIST" | "ID" | "INFO")),
        "SLOWLOG" => !matches!(sub_upper.as_deref(), Some("GET" | "LEN")),
        "MEMORY" => !matches!(sub_upper.as_deref(), Some("USAGE" | "STATS" | "DOCTOR")),
        // Block `CONFIG` completely in read-only mode (prevents both `CONFIG SET` mutation
        // and `CONFIG GET requirepass` / `masterauth` credential disclosure).
        _ => true,
    }
}

/// Extracts any plaintext passwords embedded in `UrlOnly` Redis/SQL connection URLs (for redaction)
/// without external URL crate dependencies.
pub fn extract_redis_url_passwords(raw_urls: &str) -> Vec<String> {
    let mut out = Vec::new();
    for part in raw_urls
        .split([',', '\n'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let Some((_, rest)) = part.split_once("://") else {
            continue;
        };
        let (before_query, query_opt) = match rest.split_once('?') {
            Some((a, b)) => (a, Some(b)),
            None => (rest, None),
        };
        let authority = before_query.split('/').next().unwrap_or(before_query);
        if let Some((userinfo, _host)) = authority.rsplit_once('@')
            && let Some((_, pw)) = userinfo.split_once(':')
            && !pw.is_empty()
        {
            out.push(pw.to_owned());
            let decoded = percent_decode_utf8(pw);
            if decoded != pw {
                out.push(decoded);
            }
        }
        if let Some(query) = query_opt {
            let query = query.split('#').next().unwrap_or(query);
            for pair in query.split('&') {
                if let Some((k, v)) = pair.split_once('=')
                    && matches!(
                        k.to_ascii_lowercase().as_str(),
                        "pass" | "password" | "auth" | "pwd" | "secret"
                    )
                    && !v.is_empty()
                {
                    out.push(v.to_owned());
                    let decoded = percent_decode_utf8(v);
                    if decoded != v {
                        out.push(decoded);
                    }
                }
            }
        }
    }
    out
}

/// Strips embedded credentials (`user:pass@`) and query parameters (`?password=...`) from one or
/// more comma/newline-separated database connection URLs so passwords never enter UI badges,
/// SQLite chat history, or LLM wire prompts.
pub fn sanitize_connection_url(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let sep = if trimmed.contains('\n') { "\n" } else { ", " };
    trimmed
        .split([',', '\n'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(sanitize_single_url)
        .collect::<Vec<_>>()
        .join(sep)
}

fn sanitize_single_url(url: &str) -> String {
    let Some((scheme, rest)) = url.split_once("://") else {
        return url.split('?').next().unwrap_or(url).to_owned();
    };
    let no_query = rest.split(['?', '#']).next().unwrap_or(rest);
    let (authority, path_suffix) = match no_query.find('/') {
        Some(idx) => (&no_query[..idx], &no_query[idx..]),
        None => (no_query, ""),
    };
    let host_only = match authority.rsplit_once('@') {
        Some((_userinfo, host)) => host,
        None => authority,
    };
    format!("{scheme}://{host_only}{path_suffix}")
}

fn percent_decode_utf8(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Builds connection URL(s) for `redis::Client` or `ClusterClientBuilder`.
pub fn build_redis_urls(
    source: &RedisSource,
    password: Option<&str>,
    db_override: Option<u8>,
) -> Result<Vec<String>> {
    match source.connection_type {
        ConnectionType::UrlOnly => {
            let trimmed = source.url.trim();
            if trimmed.is_empty() {
                bail!("请填写 Redis 连接 URL");
            }
            Ok(trimmed
                .split([',', '\n'])
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned)
                .collect())
        }
        ConnectionType::UnixSocket => {
            let sock = source.socket_path.trim();
            if sock.is_empty() {
                bail!("请填写 Redis Unix Socket 路径");
            }
            let db = db_override.unwrap_or(source.db);
            let mut url = format!("redis+unix://{sock}?db={db}");
            if let Some(pw) = password.filter(|p| !p.is_empty()) {
                url.push_str("&pass=");
                url.push_str(&percent_encode(pw));
            }
            Ok(vec![url])
        }
        ConnectionType::Default => {
            let scheme = if source.tls { "rediss" } else { "redis" };
            let auth = match (source.username.trim(), password.filter(|p| !p.is_empty())) {
                ("", None) => String::new(),
                (user, None) => format!("{}@", percent_encode(user)),
                ("", Some(pw)) => format!(":{}@", percent_encode(pw)),
                (user, Some(pw)) => format!("{}:{}@", percent_encode(user), percent_encode(pw)),
            };
            let db = db_override.unwrap_or(source.db);

            if source.mode == RedisDeployMode::Cluster {
                let raw_nodes = if source.cluster_nodes.trim().is_empty() {
                    format!("{}:{}", source.host.trim(), source.port)
                } else {
                    source.cluster_nodes.clone()
                };
                let mut urls = Vec::new();
                for node in raw_nodes
                    .split([',', '\n', ';'])
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    if node.contains("://") {
                        urls.push(node.to_owned());
                    } else if node.contains(':') {
                        urls.push(format!("{scheme}://{auth}{node}"));
                    } else {
                        urls.push(format!("{scheme}://{auth}{node}:{}", source.port));
                    }
                }
                if urls.is_empty() {
                    bail!("请至少填写一个 Redis Cluster 节点地址");
                }
                Ok(urls)
            } else {
                let host = source.host.trim();
                if host.is_empty() {
                    bail!("请填写 Redis 主机地址");
                }
                Ok(vec![format!("{scheme}://{auth}{host}:{}/{db}", source.port)])
            }
        }
    }
}

fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for b in input.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Stateless async Redis operations facade supporting Standalone and Cluster connections.
#[derive(Default)]
pub struct RedisEngine;

enum LiveRedisConn {
    Standalone(redis::aio::MultiplexedConnection),
    Cluster(redis::cluster_async::ClusterConnection),
}

impl LiveRedisConn {
    async fn query<T: redis::FromRedisValue>(&mut self, cmd: &Cmd) -> Result<T> {
        match self {
            Self::Standalone(c) => cmd.query_async(c).await.map_err(Into::into),
            Self::Cluster(c) => cmd.query_async(c).await.map_err(Into::into),
        }
    }
}

impl RedisEngine {
    async fn connect(
        &self,
        source: &RedisSource,
        password: Option<&str>,
        db_override: Option<u8>,
    ) -> Result<LiveRedisConn> {
        let urls = build_redis_urls(source, password, db_override)?;
        if source.mode == RedisDeployMode::Cluster {
            let mut builder = ClusterClientBuilder::new(urls);
            if !source.username.trim().is_empty() {
                builder = builder.username(source.username.trim());
            }
            if let Some(pw) = password.filter(|p| !p.is_empty()) {
                builder = builder.password(pw);
            }
            let client = builder.build().context("创建 Redis Cluster 客户端失败")?;
            let conn = client
                .get_async_connection()
                .await
                .context("连接 Redis Cluster 失败")?;
            Ok(LiveRedisConn::Cluster(conn))
        } else {
            let client = redis::Client::open(urls[0].as_str()).context("解析 Redis 连接参数失败")?;
            let conn = client
                .get_multiplexed_async_connection()
                .await
                .context("连接 Redis 失败")?;
            Ok(LiveRedisConn::Standalone(conn))
        }
    }

    pub async fn test(
        &self,
        source: &RedisSource,
        password: Option<&str>,
    ) -> Result<String> {
        let mut conn = self.connect(source, password, None).await?;
        let pong: String = conn.query(&redis::cmd("PING")).await.context("PING 失败")?;
        let info: String = conn
            .query(redis::cmd("INFO").arg("server"))
            .await
            .unwrap_or_default();
        let version = info
            .lines()
            .find_map(|l| l.strip_prefix("redis_version:"))
            .map(str::trim)
            .unwrap_or("unknown");
        let mode_label = source.mode.label();
        Ok(format!("Redis {version} ({mode_label}) · {pong}"))
    }

    pub async fn scan_keys(
        &self,
        source: &RedisSource,
        password: Option<&str>,
        db_override: Option<u8>,
        pattern: &str,
        cursor: u64,
        count: usize,
    ) -> Result<RedisScanPage> {
        let pat = if pattern.trim().is_empty() {
            "*"
        } else {
            pattern.trim()
        };
        let mut conn = self.connect(source, password, db_override).await?;
        let (next_cursor, raw_keys): (u64, Vec<String>) = match &mut conn {
            LiveRedisConn::Standalone(c) => {
                redis::cmd("SCAN")
                    .arg(cursor)
                    .arg("MATCH")
                    .arg(pat)
                    .arg("COUNT")
                    .arg(count.max(50))
                    .query_async(c)
                    .await
                    .context("SCAN 失败")?
            }
            LiveRedisConn::Cluster(c) => {
                // Cluster SCAN iterates across all primary shards cleanly via AsyncCommands::scan_match.
                let mut iter = c
                    .scan_match::<_, String>(pat)
                    .await
                    .context("Redis Cluster SCAN 失败")?;
                let mut collected = Vec::new();
                while let Some(item) = iter.next_item().await {
                    if let Ok(key) = item {
                        collected.push(key);
                        if collected.len() >= count.max(200) {
                            break;
                        }
                    }
                }
                (0, collected)
            }
        };

        let mut keys = Vec::with_capacity(raw_keys.len());
        for key in raw_keys {
            let key_type: String = conn
                .query(redis::cmd("TYPE").arg(&key))
                .await
                .unwrap_or_else(|_| "unknown".into());
            let ttl_secs: i64 = conn
                .query(redis::cmd("TTL").arg(&key))
                .await
                .unwrap_or(-1);
            keys.push(RedisKeySummary {
                key,
                key_type,
                ttl_secs,
            });
        }
        keys.sort_by(|a, b| a.key.cmp(&b.key));
        Ok(RedisScanPage {
            keys,
            next_cursor,
            done: next_cursor == 0,
        })
    }

    pub async fn get_key_detail(
        &self,
        source: &RedisSource,
        password: Option<&str>,
        db_override: Option<u8>,
        key: &str,
    ) -> Result<RedisKeyDetail> {
        let mut conn = self.connect(source, password, db_override).await?;
        let key_type: String = conn.query(redis::cmd("TYPE").arg(key)).await?;
        let ttl_secs: i64 = conn.query(redis::cmd("TTL").arg(key)).await.unwrap_or(-1);
        let value = match key_type.as_str() {
            "string" => {
                let raw: Option<String> = conn.query(redis::cmd("GET").arg(key)).await?;
                RedisValue::String(raw.unwrap_or_default())
            }
            "hash" => {
                let mut pairs: Vec<(String, String)> =
                    conn.query(redis::cmd("HGETALL").arg(key)).await?;
                pairs.sort_by(|a, b| a.0.cmp(&b.0));
                RedisValue::Hash(pairs)
            }
            "list" => {
                let items: Vec<String> = conn
                    .query(redis::cmd("LRANGE").arg(key).arg(0).arg(500))
                    .await?;
                RedisValue::List(items)
            }
            "set" => {
                let mut items: Vec<String> =
                    conn.query(redis::cmd("SMEMBERS").arg(key)).await?;
                items.sort();
                RedisValue::Set(items)
            }
            "zset" => {
                let items: Vec<(String, f64)> = conn
                    .query(
                        redis::cmd("ZRANGE")
                            .arg(key)
                            .arg(0)
                            .arg(500)
                            .arg("WITHSCORES"),
                    )
                    .await?;
                RedisValue::ZSet(items)
            }
            other => RedisValue::Other(format!("暂不支持直接预览类型: {other}（可在下方 CLI 中查询）")),
        };
        Ok(RedisKeyDetail {
            key: key.to_owned(),
            key_type,
            ttl_secs,
            value,
        })
    }

    pub async fn set_string(
        &self,
        source: &RedisSource,
        password: Option<&str>,
        db_override: Option<u8>,
        key: &str,
        value: &str,
        ttl_secs: Option<i64>,
    ) -> Result<()> {
        if source.read_only {
            bail!("数据源「{}」已开启只读保护，禁止写入", source.name);
        }
        let mut conn = self.connect(source, password, db_override).await?;
        let mut cmd = redis::cmd("SET");
        cmd.arg(key).arg(value);
        if let Some(ttl) = ttl_secs
            && ttl > 0
        {
            cmd.arg("EX").arg(ttl);
        }
        let _: Value = conn.query(&cmd).await?;
        Ok(())
    }

    pub async fn set_ttl(
        &self,
        source: &RedisSource,
        password: Option<&str>,
        db_override: Option<u8>,
        key: &str,
        ttl_secs: i64,
    ) -> Result<()> {
        if source.read_only {
            bail!("数据源「{}」已开启只读保护，禁止修改 TTL", source.name);
        }
        let mut conn = self.connect(source, password, db_override).await?;
        if ttl_secs < 0 {
            let _: Value = conn.query(redis::cmd("PERSIST").arg(key)).await?;
        } else {
            let _: Value = conn.query(redis::cmd("EXPIRE").arg(key).arg(ttl_secs)).await?;
        }
        Ok(())
    }

    pub async fn delete_key(
        &self,
        source: &RedisSource,
        password: Option<&str>,
        db_override: Option<u8>,
        key: &str,
    ) -> Result<()> {
        if source.read_only {
            bail!("数据源「{}」已开启只读保护，禁止删除 Key", source.name);
        }
        let mut conn = self.connect(source, password, db_override).await?;
        let _: i64 = conn.query(redis::cmd("DEL").arg(key)).await?;
        Ok(())
    }

    pub async fn exec_command(
        &self,
        source: &RedisSource,
        password: Option<&str>,
        db_override: Option<u8>,
        line: &str,
    ) -> Result<RedisCommandOutput> {
        let args = tokenize_redis_command(line);
        if args.is_empty() {
            return Err(anyhow!("请输入 Redis 命令"));
        }
        let cmd_upper = args[0].to_ascii_uppercase();
        if source.read_only && is_mutating_redis_command(&args) {
            bail!(
                "数据源「{}」已开启只读保护，已拦截非只读/敏感命令 {cmd_upper}",
                source.name
            );
        }

        let start = Instant::now();
        let mut conn = self.connect(source, password, db_override).await?;
        let mut cmd = redis::cmd(&args[0]);
        for arg in &args[1..] {
            cmd.arg(arg);
        }
        let val: Value = conn.query(&cmd).await?;
        Ok(RedisCommandOutput {
            command: line.trim().to_owned(),
            output: format_resp_value(&val, 0),
            elapsed_ms: start.elapsed().as_secs_f64() * 1000.0,
        })
    }
}

fn format_resp_value(val: &Value, indent: usize) -> String {
    let pad = "  ".repeat(indent);
    match val {
        Value::Nil => "(nil)".to_owned(),
        Value::Int(i) => format!("(integer) {i}"),
        Value::BulkString(bytes) => String::from_utf8_lossy(bytes).into_owned(),
        Value::SimpleString(s) => s.clone(),
        Value::Okay => "OK".to_owned(),
        Value::Double(d) => d.to_string(),
        Value::Boolean(b) => b.to_string(),
        Value::Array(items) | Value::Set(items) => {
            if items.is_empty() {
                return "(empty array)".to_owned();
            }
            items
                .iter()
                .enumerate()
                .map(|(i, v)| format!("{pad}{}) {}", i + 1, format_resp_value(v, indent + 1)))
                .collect::<Vec<_>>()
                .join("\n")
        }
        Value::Map(entries) => {
            if entries.is_empty() {
                return "(empty map)".to_owned();
            }
            entries
                .iter()
                .map(|(k, v)| {
                    format!(
                        "{pad}{}: {}",
                        format_resp_value(k, 0),
                        format_resp_value(v, indent + 1)
                    )
                })
                .collect::<Vec<_>>()
                .join("\n")
        }
        other => format!("{other:?}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokenizes_quoted_redis_commands_and_flags_writes_and_dangerous_subcommands() {
        let args = tokenize_redis_command(r#"SET "user:name" 'hello world' EX 60"#);
        assert_eq!(args, vec!["SET", "user:name", "hello world", "EX", "60"]);
        assert!(is_mutating_redis_command(&args));
        assert!(is_mutating_redis_command(&tokenize_redis_command("FLUSHDB")));
        assert!(is_mutating_redis_command(&tokenize_redis_command("CONFIG GET requirepass")));
        assert!(is_mutating_redis_command(&tokenize_redis_command("CONFIG SET maxmemory 1")));
        assert!(is_mutating_redis_command(&tokenize_redis_command("CLUSTER RESET HARD")));
        assert!(is_mutating_redis_command(&tokenize_redis_command("CLIENT KILL ID 1")));
        assert!(is_mutating_redis_command(&tokenize_redis_command("SLOWLOG RESET")));
        assert!(is_mutating_redis_command(&tokenize_redis_command("MEMORY PURGE")));

        assert!(!is_mutating_redis_command(&tokenize_redis_command("GET k")));
        assert!(!is_mutating_redis_command(&tokenize_redis_command("HGETALL h")));
        assert!(!is_mutating_redis_command(&tokenize_redis_command("CLUSTER INFO")));
        assert!(!is_mutating_redis_command(&tokenize_redis_command("CLIENT LIST")));
        assert!(!is_mutating_redis_command(&tokenize_redis_command("SLOWLOG GET 5")));
        assert!(!is_mutating_redis_command(&tokenize_redis_command("MEMORY USAGE k")));

        let extracted =
            extract_redis_url_passwords("redis://:S3cr%40t@prod-redis:6379/0");
        assert!(extracted.iter().any(|p| p == "S3cr@t"));
    }

    #[test]
    fn builds_standalone_cluster_and_unix_urls() {
        let s = RedisSource {
            host: "10.0.0.1".into(),
            port: 6379,
            db: 2,
            ..Default::default()
        };
        assert_eq!(
            build_redis_urls(&s, Some("p@ss"), None).unwrap(),
            vec!["redis://:p%40ss@10.0.0.1:6379/2"]
        );

        let cluster = RedisSource {
            mode: RedisDeployMode::Cluster,
            cluster_nodes: "10.0.0.1:7001, 10.0.0.2:7002".into(),
            ..Default::default()
        };
        assert_eq!(
            build_redis_urls(&cluster, None, None).unwrap(),
            vec!["redis://10.0.0.1:7001", "redis://10.0.0.2:7002"]
        );

        let sock = RedisSource {
            connection_type: ConnectionType::UnixSocket,
            socket_path: "/tmp/redis.sock".into(),
            db: 0,
            ..Default::default()
        };
        assert_eq!(
            build_redis_urls(&sock, None, None).unwrap(),
            vec!["redis+unix:///tmp/redis.sock?db=0"]
        );
    }

    #[test]
    fn groups_colon_delimited_keys_into_prefix_tree() {
        let keys = vec![
            RedisKeySummary {
                key: "user:profile:1".into(),
                key_type: "hash".into(),
                ttl_secs: -1,
            },
            RedisKeySummary {
                key: "user:profile:2".into(),
                key_type: "hash".into(),
                ttl_secs: 120,
            },
            RedisKeySummary {
                key: "session".into(),
                key_type: "string".into(),
                ttl_secs: 30,
            },
        ];
        let tree = build_key_tree(&keys);
        assert_eq!(tree.len(), 2);
        match &tree[0] {
            RedisKeyTreeNode::Folder {
                label, key_count, ..
            } => {
                assert_eq!(label, "user");
                assert_eq!(*key_count, 2);
            }
            _ => panic!("expected folder"),
        }
    }
}
