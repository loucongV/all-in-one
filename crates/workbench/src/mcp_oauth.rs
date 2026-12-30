//! Standard MCP OAuth 2.1 (RFC 9728 Protected Resource Metadata + RFC 8414 Authorization Server
//! Metadata + RFC 7591 Dynamic Client Registration + PKCE S256) and HTTP MCP connectivity probing.
//!
//! A single OAuth login in AIO authenticates the remote HTTP MCP server for **both** Agy and Codex:
//! tokens are stored in [`OsSecretStore`] (never written to SQLite or `.codex`/`.gemini` config
//! files), refreshed transparently on expiry, and injected as Bearer headers / memory-only env
//! vars when Agent sessions connect.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock, Weak};
use std::time::{Duration, Instant};

use aio_platform::{
    Database, ExecutionEnv, OsSecretStore, no_proxy_matches_host, normalize_no_proxy_list,
};
use anyhow::{Context, Result, anyhow, bail, ensure};
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::{Mutex as AsyncMutex, mpsc, oneshot};
use url::Url;

use crate::agents::ResolvedAgentProxy;

const OAUTH_INDEX_KV_KEY: &str = "workbench.mcp_oauth_index.v1";
const HTTP_TIMEOUT: Duration = Duration::from_secs(12);
const OAUTH_CALLBACK_TIMEOUT: Duration = Duration::from_secs(300);
const CALLBACK_CONN_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_CALLBACK_ATTEMPTS: usize = 32;
const REFRESH_SKEW_SECS: i64 = 60;
const MAX_CALLBACK_REQUEST_BYTES: usize = 16 * 1024;
const MAX_OAUTH_JSON_BYTES: usize = 256 * 1024;
const MAX_MCP_PROBE_BYTES: usize = 2 * 1024 * 1024;
const ENV_PROXY_CACHE_TTL: Duration = Duration::from_secs(30);
const MAX_CACHED_HTTP_CLIENTS: usize = 8;

/// Non-secret OAuth session metadata cached in SQLite `app_kv` for instant UI rendering.
/// Actual secrets (`access_token`, `refresh_token`, `client_secret`) live solely in [`OsSecretStore`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct McpOAuthMeta {
    pub canonical_url: String,
    pub server_url: String,
    #[serde(default)]
    pub resource: String,
    pub token_endpoint: String,
    pub client_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at_unix: Option<i64>,
    #[serde(default)]
    pub has_refresh_token: bool,
    #[serde(default)]
    pub has_client_secret: bool,
    #[serde(default)]
    pub ttl_secs: Option<i64>,
    pub updated_at: String,
}

impl McpOAuthMeta {
    pub fn is_expired(&self) -> bool {
        self.expires_at_unix
            .is_some_and(|exp| chrono::Utc::now().timestamp() >= exp)
    }

    fn needs_refresh(&self) -> bool {
        let skew = match self.ttl_secs {
            Some(ttl) if ttl > 0 => REFRESH_SKEW_SECS.min((ttl / 4).max(1)),
            _ => REFRESH_SKEW_SECS,
        };
        self.expires_at_unix
            .is_some_and(|exp| chrono::Utc::now().timestamp().saturating_add(skew) >= exp)
    }
}

/// Result of probing a remote HTTP/Streamable-HTTP MCP server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum McpHttpProbeStatus {
    Connected {
        tool_count: Option<usize>,
        uses_oauth: bool,
    },
    AuthRequired {
        scope: Option<String>,
        has_saved_oauth: bool,
    },
    Error(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpHttpProbeResult {
    pub url: String,
    pub status: McpHttpProbeStatus,
}

/// Typed distinction between expired/revoked OAuth credentials and transient network/proxy
/// failures so callers never mislabel a 502/DNS outage as "认证已过期".
#[derive(Debug)]
pub enum ResolveTokenError {
    ReauthRequired(String),
    Transport(String),
}

impl std::fmt::Display for ResolveTokenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ReauthRequired(msg) | Self::Transport(msg) => f.write_str(msg),
        }
    }
}

impl std::error::Error for ResolveTokenError {}

#[derive(Debug, Clone)]
struct CachedSystemProxy {
    proxy_url: Option<String>,
    no_proxy: Option<String>,
    fetched_at: Instant,
    epoch: u64,
}

/// Short-TTL cache of system `(proxy_url, no_proxy)` per [`ExecutionEnv`], avoiding repeated
/// `reg.exe` / `scutil` / `wsl.exe bash -lc` subprocess storms across probes and session connects.
pub struct EnvProxyCache {
    entries: RwLock<HashMap<ExecutionEnv, CachedSystemProxy>>,
    epoch: AtomicU64,
}

impl Default for EnvProxyCache {
    fn default() -> Self {
        Self::new()
    }
}

impl EnvProxyCache {
    pub fn new() -> Self {
        Self {
            entries: RwLock::new(HashMap::new()),
            epoch: AtomicU64::new(0),
        }
    }

    pub fn invalidate(&self) {
        self.epoch.fetch_add(1, Ordering::AcqRel);
        self.entries
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }

    pub async fn get_or_detect(&self, env: &ExecutionEnv) -> (Option<String>, Option<String>) {
        let cur_epoch = self.epoch.load(Ordering::Acquire);
        if let Some(hit) = self
            .entries
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(env)
            .filter(|c| c.epoch == cur_epoch && c.fetched_at.elapsed() < ENV_PROXY_CACHE_TTL)
            .cloned()
        {
            return (hit.proxy_url, hit.no_proxy);
        }

        let (proxy_url, no_proxy) = env.detect_system_proxy_config().await;
        // Skip caching if settings were invalidated mid-detection, and avoid pinning transient
        // empty lookups for the full TTL window.
        if self.epoch.load(Ordering::Acquire) == cur_epoch
            && (proxy_url.is_some() || no_proxy.is_some())
        {
            self.entries
                .write()
                .unwrap_or_else(|e| e.into_inner())
                .insert(
                    env.clone(),
                    CachedSystemProxy {
                        proxy_url: proxy_url.clone(),
                        no_proxy: no_proxy.clone(),
                        fetched_at: Instant::now(),
                        epoch: cur_epoch,
                    },
                );
        }
        (proxy_url, no_proxy)
    }
}

/// Manages MCP OAuth credentials, token refresh serialization, browser OAuth login, and HTTP MCP
/// connectivity probing.
pub struct McpOAuthManager {
    db: Database,
    secrets: Arc<OsSecretStore>,
    proxy_cache: Arc<EnvProxyCache>,
    index: RwLock<HashMap<String, McpOAuthMeta>>,
    generations: RwLock<HashMap<String, u64>>,
    refresh_locks: RwLock<HashMap<String, Weak<AsyncMutex<()>>>>,
    /// Serializes whole-map SQLite `OAUTH_INDEX_KV_KEY` + keyring persistence across concurrent
    /// logins, refreshes, and logouts (never held across network I/O). Lock order:
    /// `refresh_lock` -> `persist_lock` -> sync `RwLock`s.
    persist_lock: AsyncMutex<()>,
    http_clients: RwLock<HashMap<(Option<String>, String), reqwest::Client>>,
}

impl McpOAuthManager {
    pub fn new(
        db: Database,
        secrets: Arc<OsSecretStore>,
        proxy_cache: Arc<EnvProxyCache>,
    ) -> Self {
        let index: HashMap<String, McpOAuthMeta> = db
            .get_kv(OAUTH_INDEX_KV_KEY)
            .ok()
            .flatten()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default();
        Self {
            db,
            secrets,
            proxy_cache,
            index: RwLock::new(index),
            generations: RwLock::new(HashMap::new()),
            refresh_locks: RwLock::new(HashMap::new()),
            persist_lock: AsyncMutex::new(()),
            http_clients: RwLock::new(HashMap::new()),
        }
    }

    pub fn meta_for_url(&self, server_url: &str) -> Option<McpOAuthMeta> {
        let key = canonical_mcp_url(server_url)?;
        self.index
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(&key)
            .cloned()
    }

    /// Cheap read-only existence check avoiding cloning [`McpOAuthMeta`] on every UI frame.
    pub fn has_token_for_url(&self, server_url: &str) -> bool {
        let Some(key) = canonical_mcp_url(server_url) else {
            return false;
        };
        self.index
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .contains_key(&key)
    }

    pub fn has_any_tokens(&self) -> bool {
        !self
            .index
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .is_empty()
    }

    /// Removes stored OAuth tokens and metadata for `server_url` off the async executor / UI
    /// thread, bumping the URL generation under `persist_lock` so any in-flight token refresh
    /// cannot overwrite SQLite or resurrect keyring secrets.
    pub async fn logout_async(&self, server_url: &str) -> Result<()> {
        let Some(canonical) = canonical_mcp_url(server_url) else {
            return Ok(());
        };
        let _persist = self.persist_lock.lock().await;
        self.bump_generation(&canonical);

        let serialized_opt = {
            let guard = self.index.read().unwrap_or_else(|e| e.into_inner());
            if !guard.contains_key(&canonical) {
                None
            } else {
                let mut next = guard.clone();
                next.remove(&canonical);
                Some(serde_json::to_string(&next)?)
            }
        };

        let secrets = Arc::clone(&self.secrets);
        let db = self.db.clone();
        let hash = keyring_prefix(&canonical);
        tokio::task::spawn_blocking(move || -> Result<()> {
            if let Some(json) = serialized_opt {
                db.set_kv(OAUTH_INDEX_KV_KEY, &json)?;
            }
            for suffix in ["at", "rt", "cs"] {
                if let Err(err) = secrets.forget(&format!("{hash}-{suffix}")) {
                    tracing::warn!(%err, key = %format!("{hash}-{suffix}"), "failed to remove MCP OAuth secret");
                }
            }
            Ok(())
        })
        .await
        .map_err(anyhow::Error::from)??;

        self.index
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&canonical);
        self.refresh_locks
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&canonical);
        Ok(())
    }

    /// Returns a valid OAuth access token for `server_url` if one has been stored via AIO OAuth,
    /// transparently refreshing it via `refresh_token` when expired or near expiry.
    pub async fn resolve_or_refresh_bearer_token(
        &self,
        env: &ExecutionEnv,
        proxy: &ResolvedAgentProxy,
        server_url: &str,
        force_refresh: bool,
    ) -> std::result::Result<Option<String>, ResolveTokenError> {
        let Some(canonical) = canonical_mcp_url(server_url) else {
            return Ok(None);
        };
        if !self.has_token_for_url(server_url) {
            return Ok(None);
        }
        let http = self
            .http_client_for(env, proxy)
            .await
            .map_err(|e| ResolveTokenError::Transport(e.to_string()))?;
        self.resolve_bearer_token_with_client(&http, &canonical, server_url, force_refresh)
            .await
    }

    async fn resolve_bearer_token_with_client(
        &self,
        http: &reqwest::Client,
        canonical: &str,
        server_url: &str,
        force_refresh: bool,
    ) -> std::result::Result<Option<String>, ResolveTokenError> {
        let lock = self.refresh_lock_for(canonical);
        let _guard = lock.lock().await;

        let Some(meta) = self.meta_for_url(server_url) else {
            return Ok(None);
        };
        let start_gen = self.current_generation(canonical);
        let hash = keyring_prefix(canonical);

        let secrets_load = Arc::clone(&self.secrets);
        let at_key = format!("{hash}-at");
        let access_token = tokio::task::spawn_blocking(move || secrets_load.load(&at_key))
            .await
            .map_err(|e| ResolveTokenError::Transport(e.to_string()))?
            .map_err(|e| ResolveTokenError::Transport(e.to_string()))?;

        if !force_refresh
            && !meta.needs_refresh()
            && let Some(token) = access_token.as_ref().filter(|t| !t.trim().is_empty())
        {
            return Ok(Some(token.as_str().to_owned()));
        }

        if !meta.has_refresh_token {
            if !force_refresh
                && !meta.is_expired()
                && let Some(token) = access_token.filter(|t| !t.trim().is_empty())
            {
                return Ok(Some(token.as_str().to_owned()));
            }
            return Err(ResolveTokenError::ReauthRequired(
                "MCP OAuth 凭据已过期且无刷新令牌，请重新进行 OAuth 登录".to_owned(),
            ));
        }

        let secrets_rt = Arc::clone(&self.secrets);
        let rt_key = format!("{hash}-rt");
        let cs_key = format!("{hash}-cs");
        let load_cs = meta.has_client_secret;
        let (refresh_token, client_secret) = tokio::task::spawn_blocking(move || -> Result<_> {
            let rt = secrets_rt.load(&rt_key)?;
            let cs = if load_cs {
                secrets_rt.load(&cs_key)?
            } else {
                None
            };
            Ok((rt, cs))
        })
        .await
        .map_err(|e| ResolveTokenError::Transport(e.to_string()))?
        .map_err(|e| ResolveTokenError::Transport(e.to_string()))?;

        let Some(refresh_token) = refresh_token.filter(|t| !t.trim().is_empty()) else {
            if !force_refresh
                && !meta.is_expired()
                && let Some(token) = access_token.filter(|t| !t.trim().is_empty())
            {
                return Ok(Some(token.as_str().to_owned()));
            }
            return Err(ResolveTokenError::ReauthRequired(
                "MCP OAuth 刷新令牌缺失，请重新进行 OAuth 登录".to_owned(),
            ));
        };

        let base_url = Url::parse(server_url)
            .map_err(|e| ResolveTokenError::Transport(format!("无效 MCP 地址：{e}")))?;
        validate_oauth_endpoint_url(&meta.token_endpoint, &base_url, None)
            .map_err(|e| ResolveTokenError::ReauthRequired(e.to_string()))?;

        let refreshed = refresh_oauth_token(
            http,
            &meta,
            refresh_token.as_str(),
            client_secret.as_deref().map(|s| s.as_str()),
        )
        .await?;

        // Refuse to resurrect credentials if the user logged out or re-logged in while refreshing.
        if self.current_generation(canonical) != start_gen || !self.has_token_for_url(server_url) {
            return Ok(None);
        }

        let updated_meta = McpOAuthMeta {
            canonical_url: canonical.to_owned(),
            server_url: meta.server_url,
            resource: meta.resource,
            token_endpoint: meta.token_endpoint,
            client_id: meta.client_id,
            scope: refreshed.scope.or(meta.scope),
            expires_at_unix: refreshed.expires_at_unix,
            has_refresh_token: refreshed.refresh_token.is_some() || meta.has_refresh_token,
            has_client_secret: meta.has_client_secret,
            ttl_secs: refreshed.ttl_secs.or(meta.ttl_secs),
            updated_at: chrono::Utc::now().to_rfc3339(),
        };
        self.update_refreshed_tokens_async(
            canonical,
            start_gen,
            updated_meta,
            &refreshed.access_token,
            refreshed.refresh_token.as_deref(),
        )
        .await
        .map_err(|e| ResolveTokenError::Transport(e.to_string()))?;
        Ok(Some(refreshed.access_token))
    }

    /// Probes an HTTP MCP server (`initialize` + optional `tools/list`), respecting explicit
    /// static `headers` or AIO-managed OAuth tokens and normalized `NO_PROXY` rules.
    pub async fn probe_http_mcp(
        &self,
        env: &ExecutionEnv,
        proxy: &ResolvedAgentProxy,
        server_url: &str,
        static_headers: &[(String, String)],
    ) -> McpHttpProbeResult {
        let http = match self.http_client_for(env, proxy).await {
            Ok(c) => c,
            Err(err) => {
                return McpHttpProbeResult {
                    url: server_url.to_owned(),
                    status: McpHttpProbeStatus::Error(format!("构建 HTTP 客户端失败：{err}")),
                };
            }
        };

        let has_static_auth = static_headers
            .iter()
            .any(|(k, _)| k.eq_ignore_ascii_case("authorization"));
        let canonical = canonical_mcp_url(server_url);

        let mut oauth_token: Option<String> = None;
        if !has_static_auth
            && let Some(canon) = canonical.as_deref()
            && self.has_token_for_url(server_url)
        {
            match self
                .resolve_bearer_token_with_client(&http, canon, server_url, false)
                .await
            {
                Ok(tok) => oauth_token = tok,
                Err(ResolveTokenError::ReauthRequired(_)) => {
                    return McpHttpProbeResult {
                        url: server_url.to_owned(),
                        status: McpHttpProbeStatus::AuthRequired {
                            scope: self.meta_for_url(server_url).and_then(|m| m.scope),
                            has_saved_oauth: self.has_token_for_url(server_url),
                        },
                    };
                }
                Err(ResolveTokenError::Transport(msg)) => {
                    return McpHttpProbeResult {
                        url: server_url.to_owned(),
                        status: McpHttpProbeStatus::Error(msg),
                    };
                }
            }
        }

        let attempt = probe_initialize_once(
            &http,
            server_url,
            static_headers,
            oauth_token.as_deref(),
        )
        .await;

        match attempt {
            ProbeOnceOutcome::Connected { tool_count } => McpHttpProbeResult {
                url: server_url.to_owned(),
                status: McpHttpProbeStatus::Connected {
                    tool_count,
                    uses_oauth: oauth_token.is_some(),
                },
            },
            ProbeOnceOutcome::Unauthorized { scope } => {
                // Retry once with a forced refresh if we used a saved OAuth token.
                if !has_static_auth
                    && oauth_token.is_some()
                    && let Some(canon) = canonical.as_deref()
                    && let Ok(Some(refreshed)) = self
                        .resolve_bearer_token_with_client(&http, canon, server_url, true)
                        .await
                    && let ProbeOnceOutcome::Connected { tool_count } =
                        probe_initialize_once(&http, server_url, static_headers, Some(&refreshed))
                            .await
                {
                    return McpHttpProbeResult {
                        url: server_url.to_owned(),
                        status: McpHttpProbeStatus::Connected {
                            tool_count,
                            uses_oauth: true,
                        },
                    };
                }
                McpHttpProbeResult {
                    url: server_url.to_owned(),
                    status: McpHttpProbeStatus::AuthRequired {
                        scope,
                        has_saved_oauth: self.has_token_for_url(server_url),
                    },
                }
            }
            ProbeOnceOutcome::Error(msg) => McpHttpProbeResult {
                url: server_url.to_owned(),
                status: McpHttpProbeStatus::Error(msg),
            },
        }
    }

    /// Runs the full MCP OAuth 2.1 + PKCE + Dynamic Client Registration browser login flow.
    /// Sends the browser authorization URL through `auth_url_tx` as soon as the local callback
    /// listener is ready, then waits for the browser redirect and exchanges the code for tokens.
    pub async fn start_oauth_login(
        &self,
        env: &ExecutionEnv,
        proxy: &ResolvedAgentProxy,
        server_url: &str,
        static_headers: &[(String, String)],
        auth_url_tx: oneshot::Sender<String>,
    ) -> Result<McpOAuthMeta> {
        let canonical =
            canonical_mcp_url(server_url).ok_or_else(|| anyhow!("无效的 MCP 服务地址"))?;
        let http = self.http_client_for(env, proxy).await?;
        let non_auth_headers: Vec<(String, String)> = static_headers
            .iter()
            .filter(|(k, _)| !k.eq_ignore_ascii_case("authorization"))
            .cloned()
            .collect();

        // 1. Trigger a lightweight unauthenticated probe to read `WWW-Authenticate` metadata.
        let challenge = fetch_www_authenticate_challenge(&http, server_url, &non_auth_headers).await;

        // 2. Discover & strictly validate Protected Resource Metadata (RFC 9728) & AS Metadata (RFC 8414).
        let discovered = discover_oauth_metadata(&http, server_url, challenge.as_ref()).await?;

        // 3. Bind local ephemeral loopback callback listener on the host machine (same machine as browser).
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .context("无法绑定本地 OAuth 回调端口")?;
        let port = listener
            .local_addr()
            .context("无法读取 OAuth 回调端口")?
            .port();
        let redirect_uri = format!("http://127.0.0.1:{port}/callback");

        // 4. Register dynamic public client (RFC 7591).
        let registration = register_dynamic_client(
            &http,
            &discovered.registration_endpoint,
            &redirect_uri,
        )
        .await?;

        // 5. Generate PKCE S256 verifier/challenge and CSRF state.
        let code_verifier = generate_random_urlsafe_token();
        let code_challenge = pkce_s256_challenge(&code_verifier);
        let state = generate_random_urlsafe_token();

        let requested_scope = challenge
            .as_ref()
            .and_then(|c| c.scope.clone())
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                (!discovered.scopes_supported.is_empty())
                    .then(|| discovered.scopes_supported.join(" "))
            });

        let mut auth_url = Url::parse(&discovered.authorization_endpoint)
            .context("授权地址 (authorization_endpoint) 格式无效")?;
        {
            let mut pairs = auth_url.query_pairs_mut();
            pairs.append_pair("response_type", "code");
            pairs.append_pair("client_id", &registration.client_id);
            pairs.append_pair("redirect_uri", &redirect_uri);
            pairs.append_pair("state", &state);
            pairs.append_pair("code_challenge", &code_challenge);
            pairs.append_pair("code_challenge_method", "S256");
            if let Some(resource) = discovered.resource.as_deref().filter(|r| !r.is_empty()) {
                pairs.append_pair("resource", resource);
            }
            if let Some(scope) = &requested_scope {
                pairs.append_pair("scope", scope);
            }
        }
        if auth_url_tx.send(auth_url.to_string()).is_err() {
            bail!("OAuth 登录已取消");
        }

        // 6. Wait for browser redirect callback on 127.0.0.1:<port>/callback.
        let code = wait_for_oauth_callback(&listener, &state).await?;

        // 7. Exchange authorization code for access_token (+ optional refresh_token).
        let token_res = exchange_authorization_code(
            &http,
            &CodeExchangeRequest {
                token_endpoint: &discovered.token_endpoint,
                client_id: &registration.client_id,
                client_secret: registration.client_secret.as_deref(),
                code: &code,
                redirect_uri: &redirect_uri,
                code_verifier: &code_verifier,
                resource: discovered.resource.as_deref().unwrap_or(""),
            },
        )
        .await?;

        let meta = McpOAuthMeta {
            canonical_url: canonical.clone(),
            server_url: canonical.clone(),
            resource: discovered.resource.unwrap_or_default(),
            token_endpoint: discovered.token_endpoint,
            client_id: registration.client_id,
            scope: token_res.scope.or(requested_scope),
            expires_at_unix: token_res.expires_at_unix,
            has_refresh_token: token_res.refresh_token.is_some(),
            has_client_secret: registration.client_secret.is_some(),
            ttl_secs: token_res.ttl_secs,
            updated_at: chrono::Utc::now().to_rfc3339(),
        };
        self.replace_oauth_session_async(
            &canonical,
            meta.clone(),
            &token_res.access_token,
            token_res.refresh_token.as_deref(),
            registration.client_secret.as_deref(),
        )
        .await?;
        Ok(meta)
    }

    async fn http_client_for(
        &self,
        env: &ExecutionEnv,
        proxy: &ResolvedAgentProxy,
    ) -> Result<reqwest::Client> {
        let (proxy_url, no_proxy_rules) = match proxy {
            ResolvedAgentProxy::Direct => (None, String::new()),
            ResolvedAgentProxy::Custom { url, no_proxy } => {
                (Some(url.clone()), normalize_no_proxy_list(no_proxy))
            }
            ResolvedAgentProxy::System => {
                let (detected_proxy, detected_no_proxy) = self.proxy_cache.get_or_detect(env).await;
                let norm = if detected_proxy.is_some() {
                    detected_no_proxy
                        .as_deref()
                        .map(normalize_no_proxy_list)
                        .unwrap_or_else(|| normalize_no_proxy_list(""))
                } else {
                    String::new()
                };
                (detected_proxy, norm)
            }
        };

        let cache_key = (proxy_url.clone(), no_proxy_rules.clone());
        if let Some(cached) = self
            .http_clients
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(&cache_key)
            .cloned()
        {
            return Ok(cached);
        }

        // Building a rustls client loads OS native root certificates synchronously; run it on
        // the blocking pool so Tokio workers are never stalled.
        let client = tokio::task::spawn_blocking(move || {
            build_mcp_http_client_sync(proxy_url.as_deref(), &no_proxy_rules)
        })
        .await
        .map_err(anyhow::Error::from)??;

        let mut guard = self.http_clients.write().unwrap_or_else(|e| e.into_inner());
        if guard.len() >= MAX_CACHED_HTTP_CLIENTS {
            guard.clear();
        }
        guard.insert(cache_key, client.clone());
        Ok(client)
    }

    async fn replace_oauth_session_async(
        &self,
        canonical: &str,
        meta: McpOAuthMeta,
        access_token: &str,
        refresh_token: Option<&str>,
        client_secret: Option<&str>,
    ) -> Result<()> {
        let lock = self.refresh_lock_for(canonical);
        let _guard = lock.lock().await;
        let _persist = self.persist_lock.lock().await;
        self.bump_generation(canonical);

        let serialized = {
            let mut next = self.index.read().unwrap_or_else(|e| e.into_inner()).clone();
            next.insert(canonical.to_owned(), meta.clone());
            serde_json::to_string(&next)?
        };
        let secrets = Arc::clone(&self.secrets);
        let db = self.db.clone();
        let hash = keyring_prefix(canonical);
        let at = access_token.to_owned();
        let rt = refresh_token
            .filter(|s| !s.trim().is_empty())
            .map(str::to_owned);
        let cs = client_secret
            .filter(|s| !s.trim().is_empty())
            .map(str::to_owned);

        tokio::task::spawn_blocking(move || -> Result<()> {
            secrets.save(&format!("{hash}-at"), &at)?;
            match rt {
                Some(v) => secrets.save(&format!("{hash}-rt"), &v)?,
                None => {
                    let _ = secrets.forget(&format!("{hash}-rt"));
                }
            }
            match cs {
                Some(v) => secrets.save(&format!("{hash}-cs"), &v)?,
                None => {
                    let _ = secrets.forget(&format!("{hash}-cs"));
                }
            }
            db.set_kv(OAUTH_INDEX_KV_KEY, &serialized)?;
            Ok(())
        })
        .await
        .map_err(anyhow::Error::from)??;

        self.index
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .insert(canonical.to_owned(), meta);
        Ok(())
    }

    async fn update_refreshed_tokens_async(
        &self,
        canonical: &str,
        expected_gen: u64,
        meta: McpOAuthMeta,
        access_token: &str,
        rotated_refresh_token: Option<&str>,
    ) -> Result<()> {
        let _persist = self.persist_lock.lock().await;
        if self.current_generation(canonical) != expected_gen {
            return Ok(());
        }
        let serialized = {
            let mut next = self.index.read().unwrap_or_else(|e| e.into_inner()).clone();
            if !next.contains_key(canonical) {
                return Ok(());
            }
            next.insert(canonical.to_owned(), meta.clone());
            serde_json::to_string(&next)?
        };

        let secrets = Arc::clone(&self.secrets);
        let db = self.db.clone();
        let hash = keyring_prefix(canonical);
        let at = access_token.to_owned();
        let rt = rotated_refresh_token
            .filter(|s| !s.trim().is_empty())
            .map(str::to_owned);

        tokio::task::spawn_blocking(move || -> Result<()> {
            // Persist rotated refresh token first so a subsequent failure never loses the new
            // refresh token after the server invalidated the previous one.
            if let Some(v) = rt {
                secrets.save(&format!("{hash}-rt"), &v)?;
            }
            secrets.save(&format!("{hash}-at"), &at)?;
            db.set_kv(OAUTH_INDEX_KV_KEY, &serialized)?;
            Ok(())
        })
        .await
        .map_err(anyhow::Error::from)??;

        self.index
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .insert(canonical.to_owned(), meta);
        Ok(())
    }

    fn current_generation(&self, canonical: &str) -> u64 {
        self.generations
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(canonical)
            .copied()
            .unwrap_or(0)
    }

    fn bump_generation(&self, canonical: &str) -> u64 {
        let mut guard = self.generations.write().unwrap_or_else(|e| e.into_inner());
        let entry = guard.entry(canonical.to_owned()).or_insert(0);
        *entry = entry.wrapping_add(1);
        *entry
    }

    fn refresh_lock_for(&self, canonical: &str) -> Arc<AsyncMutex<()>> {
        if let Some(existing) = self
            .refresh_locks
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(canonical)
            .and_then(Weak::upgrade)
        {
            return existing;
        }
        let mut guard = self
            .refresh_locks
            .write()
            .unwrap_or_else(|e| e.into_inner());
        guard.retain(|_, weak| weak.strong_count() > 0);
        if let Some(existing) = guard.get(canonical).and_then(Weak::upgrade) {
            return existing;
        }
        let fresh = Arc::new(AsyncMutex::new(()));
        guard.insert(canonical.to_owned(), Arc::downgrade(&fresh));
        fresh
    }
}

/// Canonicalizes an HTTP(S) MCP URL into a stable cache/keyring key: rejects embedded userinfo,
/// strips query strings & fragments (avoiding secret leakage into SQLite), lowercases scheme+host,
/// strips default ports, and normalizes trailing slashes on the path component only.
pub fn canonical_mcp_url(raw: &str) -> Option<String> {
    let mut parsed = Url::parse(raw.trim()).ok()?;
    if !matches!(parsed.scheme(), "http" | "https") || !parsed.has_host() {
        return None;
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return None;
    }
    parsed.set_query(None);
    parsed.set_fragment(None);
    let trimmed_path = parsed.path().trim_end_matches('/').to_owned();
    if trimmed_path.is_empty() {
        parsed.set_path("/");
    } else {
        parsed.set_path(&trimmed_path);
    }
    Some(parsed.to_string())
}

fn keyring_prefix(canonical_url: &str) -> String {
    let digest = sha256_hex(canonical_url.as_bytes());
    format!("mcp-{}", &digest[..32])
}

fn is_loopback_or_link_local_host(host: &str) -> bool {
    let clean = host
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .trim_end_matches('.')
        .to_ascii_lowercase();
    if clean == "localhost" || clean.ends_with(".localhost") {
        return true;
    }
    if let Ok(ip) = clean.parse::<IpAddr>() {
        return match ip {
            IpAddr::V4(v4) => {
                v4.is_loopback() || v4.is_link_local() || v4.is_unspecified()
            }
            IpAddr::V6(v6) => {
                v6.is_loopback()
                    || v6.is_unspecified()
                    || (v6.segments()[0] & 0xffc0) == 0xfe80
                    || v6.to_ipv4_mapped().is_some_and(|v4| {
                        v4.is_loopback() || v4.is_link_local() || v4.is_unspecified()
                    })
            }
        };
    }
    false
}

/// Validates every server-supplied OAuth URL (`resource_metadata`, `authorization_servers`,
/// `authorization_endpoint`, `token_endpoint`, `registration_endpoint`) against URI-scheme
/// execution, HTTPS downgrade, userinfo smuggling, SSRF to loopback/link-local, and origin mix-up.
fn validate_oauth_endpoint_url(
    raw: &str,
    base_server: &Url,
    require_same_origin_with: Option<&Url>,
) -> Result<Url> {
    let trimmed = raw.trim();
    let parsed = Url::parse(trimmed).context("OAuth 端点 URL 格式无效")?;
    ensure!(
        matches!(parsed.scheme(), "http" | "https") && parsed.has_host(),
        "OAuth 端点必须使用 http:// 或 https:// 协议"
    );
    ensure!(
        parsed.username().is_empty() && parsed.password().is_none(),
        "OAuth 端点不允许包含内嵌凭据"
    );
    if base_server.scheme() == "https" {
        ensure!(
            parsed.scheme() == "https",
            "HTTPS MCP 服务不允许降级到明文 HTTP OAuth 端点"
        );
    }
    let base_is_loopback = base_server
        .host_str()
        .is_some_and(is_loopback_or_link_local_host);
    if !base_is_loopback
        && parsed
            .host_str()
            .is_some_and(is_loopback_or_link_local_host)
    {
        bail!("拒绝重定向到本机或链路本地地址的 OAuth 端点");
    }
    if let Some(expected_origin) = require_same_origin_with {
        ensure!(
            parsed.origin() == expected_origin.origin(),
            "OAuth 端点与授权服务器不同源，已拒绝以防 Mix-Up 攻击"
        );
    }
    Ok(parsed)
}

fn build_mcp_http_client_sync(proxy_url: Option<&str>, no_proxy_rules: &str) -> Result<reqwest::Client> {
    let mut builder = reqwest::Client::builder()
        .timeout(HTTP_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy();

    if let Some(proxy_url) = proxy_url
        && let Ok(parsed_proxy) = Url::parse(proxy_url)
    {
        let rules = Arc::new(no_proxy_rules.to_owned());
        builder = builder.proxy(reqwest::Proxy::custom(move |target_url| {
            let host = target_url.host_str().unwrap_or("");
            if no_proxy_matches_host(&rules, host) {
                None
            } else {
                Some(parsed_proxy.clone())
            }
        }));
    }

    builder.build().context("初始化 HTTP 客户端失败")
}

fn apply_mcp_headers(
    mut req: reqwest::RequestBuilder,
    static_headers: &[(String, String)],
    oauth_bearer: Option<&str>,
    session_id: Option<&str>,
) -> reqwest::RequestBuilder {
    req = req
        .header("Accept", "application/json, text/event-stream")
        .header("Content-Type", "application/json");
    for (k, v) in static_headers {
        req = req.header(k.as_str(), v.as_str());
    }
    if let Some(tok) = oauth_bearer {
        req = req.bearer_auth(tok);
    }
    if let Some(sid) = session_id {
        req = req.header("Mcp-Session-Id", sid);
    }
    req
}

fn mcp_initialize_body() -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-03-26",
            "capabilities": {},
            "clientInfo": {
                "name": "all-in-one",
                "version": env!("CARGO_PKG_VERSION"),
            }
        }
    })
}

/// Reads an HTTP response body with a strict byte ceiling, and optionally stops as soon as the
/// first complete JSON-RPC `data:` frame arrives on an open `text/event-stream` response so
/// Streamable HTTP endpoints never hang until timeout.
async fn read_response_bounded(
    mut resp: reqwest::Response,
    max_bytes: usize,
    stop_on_first_sse_json: bool,
) -> Result<String> {
    let is_sse = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| ct.to_ascii_lowercase().starts_with("text/event-stream"));
    let mut buf: Vec<u8> = Vec::new();
    while let Some(chunk) = resp.chunk().await.context("读取 HTTP 响应体失败")? {
        if buf.len().saturating_add(chunk.len()) > max_bytes {
            bail!("HTTP 响应体超过上限（{max_bytes} 字节）");
        }
        buf.extend_from_slice(&chunk);
        if stop_on_first_sse_json && is_sse {
            let text = String::from_utf8_lossy(&buf);
            if parse_jsonrpc_or_sse_payload(&text).is_some() {
                return Ok(text.into_owned());
            }
        }
    }
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct WwwAuthChallenge {
    resource_metadata: Option<String>,
    scope: Option<String>,
}

fn parse_www_authenticate_bearer(header: &str) -> Option<WwwAuthChallenge> {
    let trimmed = header.trim();
    let lower = trimmed.to_ascii_lowercase();
    let bearer_pos = lower.find("bearer")?;
    let mut rest = trimmed[bearer_pos + "bearer".len()..].trim_start();
    let mut resource_metadata = None;
    let mut scope = None;

    while !rest.is_empty() {
        rest = rest.trim_start_matches(|c: char| c == ',' || c.is_whitespace());
        if rest.is_empty() {
            break;
        }
        let Some(eq_idx) = rest.find('=') else {
            break;
        };
        let key = rest[..eq_idx].trim().to_ascii_lowercase();
        let after_eq = rest[eq_idx + 1..].trim_start();
        let (val, consumed) = if let Some(quoted) = after_eq.strip_prefix('"') {
            let mut value = String::new();
            let mut chars = quoted.char_indices();
            let mut end_idx = quoted.len();
            let mut escaped = false;
            for (idx, ch) in &mut chars {
                if escaped {
                    value.push(ch);
                    escaped = false;
                } else if ch == '\\' {
                    escaped = true;
                } else if ch == '"' {
                    end_idx = idx + 1;
                    break;
                } else {
                    value.push(ch);
                }
            }
            (value, 1 + end_idx)
        } else {
            let end_idx = after_eq
                .find(|c: char| c == ',' || c.is_whitespace())
                .unwrap_or(after_eq.len());
            (after_eq[..end_idx].to_owned(), end_idx)
        };
        if key == "resource_metadata" && !val.trim().is_empty() {
            resource_metadata = Some(val);
        } else if key == "scope" && !val.trim().is_empty() {
            scope = Some(val);
        }
        rest = &after_eq[consumed.min(after_eq.len())..];
    }

    Some(WwwAuthChallenge {
        resource_metadata,
        scope,
    })
}

enum ProbeOnceOutcome {
    Connected { tool_count: Option<usize> },
    Unauthorized { scope: Option<String> },
    Error(String),
}

async fn probe_initialize_once(
    http: &reqwest::Client,
    server_url: &str,
    static_headers: &[(String, String)],
    oauth_bearer: Option<&str>,
) -> ProbeOnceOutcome {
    let resp = match apply_mcp_headers(
        http.post(server_url),
        static_headers,
        oauth_bearer,
        None,
    )
    .json(&mcp_initialize_body())
    .send()
    .await
    {
        Ok(r) => r,
        Err(err) => return ProbeOnceOutcome::Error(classify_reqwest_error(err)),
    };

    let status = resp.status();
    if status == reqwest::StatusCode::UNAUTHORIZED {
        let scope = resp
            .headers()
            .get(reqwest::header::WWW_AUTHENTICATE)
            .and_then(|v| v.to_str().ok())
            .and_then(parse_www_authenticate_bearer)
            .and_then(|c| c.scope);
        return ProbeOnceOutcome::Unauthorized { scope };
    }
    if status.is_redirection() {
        return ProbeOnceOutcome::Error(format!(
            "HTTP {} 重定向（请直接填写最终 MCP 地址或检查是否被 SSO 拦截）",
            status.as_u16()
        ));
    }
    if !status.is_success() {
        let code = status.as_u16();
        let hint = if code == 502 || code == 503 {
            format!("HTTP {code}（可能是代理无法访问内网域名，或远端服务不可用）")
        } else {
            format!("HTTP {code}")
        };
        return ProbeOnceOutcome::Error(hint);
    }

    let session_id = resp
        .headers()
        .get("mcp-session-id")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let body = match read_response_bounded(resp, MAX_MCP_PROBE_BYTES, true).await {
        Ok(b) => b,
        Err(err) => return ProbeOnceOutcome::Error(err.to_string()),
    };
    let Some(payload) = parse_jsonrpc_or_sse_payload(&body) else {
        return ProbeOnceOutcome::Error(
            "服务端返回非 MCP JSON-RPC 响应（请检查地址是否为 Streamable HTTP MCP 端点）"
                .to_owned(),
        );
    };
    if let Some(rpc_err) = payload.get("error").filter(|v| !v.is_null()) {
        let msg = rpc_err
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("MCP 返回 JSON-RPC 错误");
        return ProbeOnceOutcome::Error(msg.to_owned());
    }
    if payload.get("result").is_none_or(Value::is_null) {
        return ProbeOnceOutcome::Error("MCP 初始化响应缺少 result 字段".to_owned());
    }

    // Best-effort `notifications/initialized` + `tools/list`, then close the probe session.
    let tool_count = fetch_tool_count(
        http,
        server_url,
        static_headers,
        oauth_bearer,
        session_id.as_deref(),
    )
    .await;
    if let Some(sid) = session_id.as_deref() {
        let _ = apply_mcp_headers(http.delete(server_url), static_headers, oauth_bearer, Some(sid))
            .send()
            .await;
    }
    ProbeOnceOutcome::Connected { tool_count }
}

async fn fetch_tool_count(
    http: &reqwest::Client,
    server_url: &str,
    static_headers: &[(String, String)],
    oauth_bearer: Option<&str>,
    session_id: Option<&str>,
) -> Option<usize> {
    let _ = apply_mcp_headers(http.post(server_url), static_headers, oauth_bearer, session_id)
        .json(&json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }))
        .send()
        .await;

    let resp = apply_mcp_headers(http.post(server_url), static_headers, oauth_bearer, session_id)
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/list",
            "params": {}
        }))
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let body = read_response_bounded(resp, MAX_MCP_PROBE_BYTES, true)
        .await
        .ok()?;
    let payload = parse_jsonrpc_or_sse_payload(&body)?;
    payload
        .pointer("/result/tools")
        .and_then(Value::as_array)
        .map(Vec::len)
}

fn parse_jsonrpc_or_sse_payload(body: &str) -> Option<Value> {
    let trimmed = body.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(val) = serde_json::from_str::<Value>(trimmed)
        && val.is_object()
    {
        return Some(val);
    }
    // Streamable HTTP may reply with `text/event-stream` (`data: {...}\n\n`).
    for line in trimmed.lines() {
        if let Some(data) = line.strip_prefix("data:") {
            let payload = data.trim();
            if let Ok(val) = serde_json::from_str::<Value>(payload)
                && val.is_object()
            {
                return Some(val);
            }
        }
    }
    None
}

fn classify_reqwest_error(err: reqwest::Error) -> String {
    if err.is_timeout() {
        "连接超时".to_owned()
    } else if err.is_connect() {
        "无法连接到 MCP 服务地址".to_owned()
    } else {
        // Strip full URL so query strings or embedded tokens never enter errors/logs.
        format!("请求失败：{}", err.without_url())
    }
}

async fn fetch_www_authenticate_challenge(
    http: &reqwest::Client,
    server_url: &str,
    non_auth_headers: &[(String, String)],
) -> Option<WwwAuthChallenge> {
    let resp = apply_mcp_headers(http.post(server_url), non_auth_headers, None, None)
        .json(&mcp_initialize_body())
        .send()
        .await
        .ok()?;
    resp.headers()
        .get(reqwest::header::WWW_AUTHENTICATE)
        .and_then(|v| v.to_str().ok())
        .and_then(parse_www_authenticate_bearer)
}

struct DiscoveredOAuthMetadata {
    resource: Option<String>,
    authorization_endpoint: String,
    token_endpoint: String,
    registration_endpoint: String,
    scopes_supported: Vec<String>,
}

fn resource_matches_server(advertised_resource: &str, canonical_server: &str) -> bool {
    let Some(adv_canon) = canonical_mcp_url(advertised_resource) else {
        return false;
    };
    if adv_canon == canonical_server {
        return true;
    }
    // RFC 9728 §3.3 allows the protected resource identifier to be a parent path prefix on the
    // exact same origin (e.g. `https://api.example.com` for `https://api.example.com/mcp`).
    let (Ok(adv), Ok(srv)) = (Url::parse(&adv_canon), Url::parse(canonical_server)) else {
        return false;
    };
    if adv.origin() != srv.origin() {
        return false;
    }
    let adv_path = adv.path().trim_end_matches('/');
    let srv_path = srv.path().trim_end_matches('/');
    adv_path.is_empty()
        || srv_path == adv_path
        || (srv_path.starts_with(adv_path)
            && srv_path.as_bytes().get(adv_path.len()) == Some(&b'/'))
}

async fn fetch_json_bounded(http: &reqwest::Client, url: &str) -> Option<Value> {
    let resp = http
        .get(url)
        .header("Accept", "application/json")
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let body = read_response_bounded(resp, MAX_OAUTH_JSON_BYTES, false)
        .await
        .ok()?;
    serde_json::from_str::<Value>(&body).ok()
}

async fn discover_oauth_metadata(
    http: &reqwest::Client,
    server_url: &str,
    challenge: Option<&WwwAuthChallenge>,
) -> Result<DiscoveredOAuthMetadata> {
    let canonical_server =
        canonical_mcp_url(server_url).ok_or_else(|| anyhow!("MCP 服务地址格式无效"))?;
    let parsed = Url::parse(&canonical_server).context("MCP 服务地址格式无效")?;
    let origin = parsed.origin().ascii_serialization();
    let path = parsed.path().trim_end_matches('/');

    let mut prm_candidates: Vec<String> = Vec::new();
    if let Some(rm) = challenge.and_then(|c| c.resource_metadata.as_deref())
        && validate_oauth_endpoint_url(rm, &parsed, Some(&parsed)).is_ok()
    {
        prm_candidates.push(rm.to_owned());
    }
    if !path.is_empty() && path != "/" {
        prm_candidates.push(format!("{origin}/.well-known/oauth-protected-resource{path}"));
    }
    prm_candidates.push(format!("{origin}/.well-known/oauth-protected-resource"));

    let mut prm_json: Option<Value> = None;
    for candidate in &prm_candidates {
        if let Some(val) = fetch_json_bounded(http, candidate).await {
            prm_json = Some(val);
            break;
        }
    }

    let resource = match prm_json
        .as_ref()
        .and_then(|v| v.get("resource").and_then(Value::as_str))
    {
        Some(adv) => {
            ensure!(
                resource_matches_server(adv, &canonical_server),
                "OAuth 资源标识 (resource) 与当前 MCP 地址不匹配，已拒绝以防 Mix-Up 攻击"
            );
            Some(adv.to_owned())
        }
        None => prm_json.as_ref().map(|_| canonical_server.clone()),
    };

    let scopes_supported: Vec<String> = prm_json
        .as_ref()
        .and_then(|v| v.get("scopes_supported").and_then(Value::as_array))
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();

    let mut auth_servers: Vec<String> = prm_json
        .as_ref()
        .and_then(|v| v.get("authorization_servers").and_then(Value::as_array))
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(|s| s.trim().trim_end_matches('/').to_owned())
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default();
    if auth_servers.is_empty() {
        auth_servers.push(origin.clone());
    }

    let mut discovered_as: Option<(Url, String, Value)> = None;
    for auth_server in &auth_servers {
        let Ok(auth_parsed) = validate_oauth_endpoint_url(auth_server, &parsed, None) else {
            continue;
        };
        let auth_origin = auth_parsed.origin().ascii_serialization();
        let auth_path = auth_parsed.path().trim_end_matches('/');

        let mut as_candidates = Vec::new();
        if !auth_path.is_empty() && auth_path != "/" {
            as_candidates.push(format!(
                "{auth_origin}/.well-known/oauth-authorization-server{auth_path}"
            ));
            as_candidates.push(format!(
                "{auth_origin}/.well-known/openid-configuration{auth_path}"
            ));
        }
        as_candidates.push(format!("{auth_origin}/.well-known/oauth-authorization-server"));
        as_candidates.push(format!("{auth_server}/.well-known/openid-configuration"));

        for candidate in &as_candidates {
            if let Some(val) = fetch_json_bounded(http, candidate).await
                && val.get("authorization_endpoint").is_some()
                && val.get("token_endpoint").is_some()
            {
                discovered_as = Some((auth_parsed, auth_server.clone(), val));
                break;
            }
        }
        if discovered_as.is_some() {
            break;
        }
    }

    let (_auth_parsed, auth_server_str, as_meta) = discovered_as.ok_or_else(|| {
        anyhow!("未能发现该 MCP 的有效 OAuth 元数据（/.well-known/oauth-authorization-server）")
    })?;

    // RFC 8414 §3.3: `issuer` MUST match the authorization server identifier used for discovery
    // (canonicalized so explicit default ports like `:443` match omitted default ports).
    if let Some(issuer) = as_meta.get("issuer").and_then(Value::as_str) {
        let issuer_canon = canonical_mcp_url(issuer);
        let auth_canon = canonical_mcp_url(&auth_server_str);
        ensure!(
            issuer_canon.is_some() && issuer_canon == auth_canon,
            "OAuth 元数据 issuer 与授权服务器不匹配，已拒绝以防 Mix-Up 攻击"
        );
    }

    let raw_auth_ep = as_meta["authorization_endpoint"]
        .as_str()
        .context("OAuth 元数据缺少 authorization_endpoint")?;
    let raw_token_ep = as_meta["token_endpoint"]
        .as_str()
        .context("OAuth 元数据缺少 token_endpoint")?;
    let raw_reg_ep = as_meta["registration_endpoint"]
        .as_str()
        .ok_or_else(|| {
            anyhow!(
                "该 OAuth 服务未开启动态客户端注册（registration_endpoint），请改用静态 Bearer Token 请求头"
            )
        })?;

    // Real-world OAuth IdPs (e.g. Google `accounts.google.com` + `oauth2.googleapis.com` or
    // enterprise SSO gateways) routinely serve authorize/token/register on separate hosts, so
    // enforce scheme, TLS downgrade, userinfo, and SSRF protections without requiring same-origin.
    let authorization_endpoint =
        validate_oauth_endpoint_url(raw_auth_ep, &parsed, None)?.to_string();
    let token_endpoint = validate_oauth_endpoint_url(raw_token_ep, &parsed, None)?.to_string();
    let registration_endpoint =
        validate_oauth_endpoint_url(raw_reg_ep, &parsed, None)?.to_string();

    Ok(DiscoveredOAuthMetadata {
        resource,
        authorization_endpoint,
        token_endpoint,
        registration_endpoint,
        scopes_supported,
    })
}

struct DynamicClientRegistration {
    client_id: String,
    client_secret: Option<String>,
}

fn summarize_oauth_error_body(status_code: u16, body: &str) -> String {
    if let Ok(val) = serde_json::from_str::<Value>(body) {
        let code = val.get("error").and_then(Value::as_str).unwrap_or("");
        let desc = val
            .get("error_description")
            .and_then(Value::as_str)
            .unwrap_or("");
        if !code.is_empty() && !desc.is_empty() {
            let short_desc: String = desc.chars().take(120).collect();
            return format!("HTTP {status_code} ({code}: {short_desc})");
        }
        if !code.is_empty() {
            return format!("HTTP {status_code} ({code})");
        }
    }
    format!("HTTP {status_code}")
}

async fn register_dynamic_client(
    http: &reqwest::Client,
    registration_endpoint: &str,
    redirect_uri: &str,
) -> Result<DynamicClientRegistration> {
    let resp = http
        .post(registration_endpoint)
        .json(&json!({
            "client_name": "All-in-One",
            "redirect_uris": [redirect_uri],
            "grant_types": ["authorization_code", "refresh_token"],
            "response_types": ["code"],
            "token_endpoint_auth_method": "none",
        }))
        .send()
        .await
        .map_err(|err| anyhow!("动态注册 OAuth 客户端请求失败：{}", classify_reqwest_error(err)))?;
    let status = resp.status();
    let body = read_response_bounded(resp, MAX_OAUTH_JSON_BYTES, false)
        .await
        .unwrap_or_default();
    ensure!(
        status.is_success(),
        "动态注册 OAuth 客户端失败（{}）",
        summarize_oauth_error_body(status.as_u16(), &body)
    );
    let val: Value = serde_json::from_str(&body).context("解析 OAuth 客户端注册响应失败")?;
    let client_id = val["client_id"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .context("OAuth 客户端注册响应缺少 client_id")?
        .to_owned();
    let client_secret = val["client_secret"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned);
    Ok(DynamicClientRegistration {
        client_id,
        client_secret,
    })
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

async fn wait_for_oauth_callback(listener: &TcpListener, expected_state: &str) -> Result<String> {
    let (result_tx, mut result_rx) = mpsc::channel::<Result<String>>(4);
    let expected = Arc::new(expected_state.to_owned());

    let run = async {
        let mut attempts = 0usize;
        loop {
            tokio::select! {
                maybe_outcome = result_rx.recv() => {
                    if let Some(outcome) = maybe_outcome {
                        return outcome;
                    }
                }
                accepted = listener.accept() => {
                    let (stream, _) = accepted.context("等待 OAuth 回调失败")?;
                    attempts += 1;
                    if attempts > MAX_CALLBACK_ATTEMPTS {
                        bail!("本地 OAuth 回调收到过多无效请求，已中止");
                    }
                    let tx = result_tx.clone();
                    let expected = Arc::clone(&expected);
                    // Handle each accepted socket concurrently with a short read timeout so idle
                    // browser pre-connect sockets cannot block the real redirect callback.
                    tokio::spawn(async move {
                        if let Some(outcome) = handle_callback_connection(stream, &expected).await {
                            let _ = tx.send(outcome).await;
                        }
                    });
                }
            }
        }
    };

    tokio::time::timeout(OAUTH_CALLBACK_TIMEOUT, run)
        .await
        .map_err(|_| anyhow!("等待浏览器 OAuth 回调超时（5 分钟），请重试"))?
}

async fn handle_callback_connection(
    mut stream: tokio::net::TcpStream,
    expected_state: &str,
) -> Option<Result<String>> {
    let mut buf = Vec::with_capacity(2048);
    let mut chunk = [0u8; 2048];
    let read_res = tokio::time::timeout(CALLBACK_CONN_TIMEOUT, async {
        loop {
            let n = stream.read(&mut chunk).await.ok()?;
            if n == 0 {
                break;
            }
            let remaining = MAX_CALLBACK_REQUEST_BYTES.saturating_sub(buf.len());
            if remaining == 0 {
                break;
            }
            buf.extend_from_slice(&chunk[..n.min(remaining)]);
            if buf.windows(4).any(|w| w == b"\r\n\r\n") {
                break;
            }
        }
        Some(())
    })
    .await;
    if read_res.is_err() || buf.is_empty() {
        return None;
    }

    let req_text = String::from_utf8_lossy(&buf);
    let request_line = req_text.lines().next()?;
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let target = parts.next().unwrap_or("");
    if method != "GET" || !target.starts_with('/') || target.starts_with("//") {
        let _ = write_http_response(
            &mut stream,
            "405 Method Not Allowed",
            "text/plain; charset=utf-8",
            "Method Not Allowed",
        )
        .await;
        return None;
    }

    let parsed = Url::parse(&format!("http://127.0.0.1{target}")).ok()?;
    if parsed.path() != "/callback" {
        let _ = write_http_response(
            &mut stream,
            "404 Not Found",
            "text/plain; charset=utf-8",
            "Not Found",
        )
        .await;
        return None;
    }

    let params: HashMap<String, String> = parsed.query_pairs().into_owned().collect();
    let state = params.get("state").map(String::as_str).unwrap_or("");
    // Verify CSRF `state` BEFORE inspecting `error` or `code`; keep listening on stale/stray hits.
    if !constant_time_eq(state.as_bytes(), expected_state.as_bytes()) {
        let _ = write_http_response(
            &mut stream,
            "400 Bad Request",
            "text/html; charset=utf-8",
            &render_callback_html(false, "state 校验失败，请返回 All-in-One 重试"),
        )
        .await;
        return None;
    }

    if let Some(err_code) = params.get("error") {
        let desc = params
            .get("error_description")
            .map(String::as_str)
            .unwrap_or(err_code.as_str());
        let short_desc: String = desc.chars().take(160).collect();
        let _ = write_http_response(
            &mut stream,
            "400 Bad Request",
            "text/html; charset=utf-8",
            &render_callback_html(false, &short_desc),
        )
        .await;
        return Some(Err(anyhow!("OAuth 授权被拒绝或失败：{short_desc}")));
    }

    let Some(code) = params.get("code").filter(|c| !c.trim().is_empty()) else {
        let _ = write_http_response(
            &mut stream,
            "400 Bad Request",
            "text/html; charset=utf-8",
            &render_callback_html(false, "回调缺少授权码 (code)"),
        )
        .await;
        return Some(Err(anyhow!("OAuth 回调缺少授权码 (code)")));
    };

    let _ = write_http_response(
        &mut stream,
        "200 OK",
        "text/html; charset=utf-8",
        &render_callback_html(true, "授权已完成，可关闭此标签页返回 All-in-One。"),
    )
    .await;
    Some(Ok(code.clone()))
}

async fn write_http_response(
    stream: &mut tokio::net::TcpStream,
    status: &str,
    content_type: &str,
    body: &str,
) -> Result<()> {
    let resp = format!(
        "HTTP/1.1 {status}\r\n\
         Content-Type: {content_type}\r\n\
         Content-Length: {}\r\n\
         Cache-Control: no-store\r\n\
         Referrer-Policy: no-referrer\r\n\
         X-Content-Type-Options: nosniff\r\n\
         Content-Security-Policy: default-src 'none'; style-src 'unsafe-inline'\r\n\
         Connection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(resp.as_bytes()).await?;
    stream.shutdown().await?;
    Ok(())
}

fn render_callback_html(ok: bool, detail: &str) -> String {
    let escaped = detail
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;");
    let (title, accent) = if ok {
        ("MCP OAuth 授权成功", "#22c55e")
    } else {
        ("MCP OAuth 授权失败", "#ef4444")
    };
    format!(
        "<!doctype html><html lang=\"zh-CN\"><head><meta charset=\"utf-8\"><title>{title}</title>\
         <style>body{{margin:0;min-height:100vh;display:flex;align-items:center;justify-content:center;\
         background:#0f1117;color:#e5e7eb;font-family:system-ui,-apple-system,sans-serif;}}\
         .card{{max-width:420px;padding:28px 32px;border-radius:14px;background:#171a22;\
         border:1px solid #262b36;text-align:center;box-shadow:0 16px 40px rgba(0,0,0,.45);}}\
         h1{{margin:0 0 10px;font-size:18px;color:{accent};}}p{{margin:0;font-size:14px;color:#9ca3af;line-height:1.6;}}</style>\
         </head><body><div class=\"card\"><h1>{title}</h1><p>{escaped}</p></div></body></html>"
    )
}

struct TokenExchangeResponse {
    access_token: String,
    refresh_token: Option<String>,
    scope: Option<String>,
    expires_at_unix: Option<i64>,
    ttl_secs: Option<i64>,
}

struct CodeExchangeRequest<'a> {
    token_endpoint: &'a str,
    client_id: &'a str,
    client_secret: Option<&'a str>,
    code: &'a str,
    redirect_uri: &'a str,
    code_verifier: &'a str,
    resource: &'a str,
}

async fn exchange_authorization_code(
    http: &reqwest::Client,
    req: &CodeExchangeRequest<'_>,
) -> Result<TokenExchangeResponse> {
    let mut form = vec![
        ("grant_type", "authorization_code"),
        ("code", req.code),
        ("redirect_uri", req.redirect_uri),
        ("client_id", req.client_id),
        ("code_verifier", req.code_verifier),
    ];
    if !req.resource.is_empty() {
        form.push(("resource", req.resource));
    }
    if let Some(secret) = req.client_secret {
        form.push(("client_secret", secret));
    }
    post_token_endpoint(http, req.token_endpoint, &form)
        .await
        .map_err(|e| anyhow!("{e}"))
}

async fn refresh_oauth_token(
    http: &reqwest::Client,
    meta: &McpOAuthMeta,
    refresh_token: &str,
    client_secret: Option<&str>,
) -> std::result::Result<TokenExchangeResponse, ResolveTokenError> {
    let mut form = vec![
        ("grant_type", "refresh_token"),
        ("refresh_token", refresh_token),
        ("client_id", meta.client_id.as_str()),
    ];
    if !meta.resource.is_empty() {
        form.push(("resource", meta.resource.as_str()));
    }
    if let Some(secret) = client_secret {
        form.push(("client_secret", secret));
    }
    post_token_endpoint(http, &meta.token_endpoint, &form).await
}

fn parse_expires_in_secs(val: &Value) -> Option<i64> {
    if let Some(i) = val.as_i64() {
        return Some(i);
    }
    if let Some(u) = val.as_u64() {
        return i64::try_from(u).ok();
    }
    val.as_f64()
        .filter(|f| f.is_finite() && *f >= 0.0 && *f <= (i64::MAX as f64))
        .map(|f| f as i64)
}

async fn post_token_endpoint(
    http: &reqwest::Client,
    token_endpoint: &str,
    form: &[(&str, &str)],
) -> std::result::Result<TokenExchangeResponse, ResolveTokenError> {
    let request_started = chrono::Utc::now().timestamp();
    let resp = http
        .post(token_endpoint)
        .header("Accept", "application/json")
        .form(form)
        .send()
        .await
        .map_err(|err| {
            ResolveTokenError::Transport(format!(
                "请求 OAuth token_endpoint 失败：{}",
                classify_reqwest_error(err)
            ))
        })?;
    let status = resp.status();
    let body = read_response_bounded(resp, MAX_OAUTH_JSON_BYTES, false)
        .await
        .unwrap_or_default();
    if !status.is_success() {
        let summary = summarize_oauth_error_body(status.as_u16(), &body);
        let msg = format!("获取 OAuth 令牌失败（{summary}）");
        return if matches!(status.as_u16(), 400 | 401 | 403) {
            Err(ResolveTokenError::ReauthRequired(msg))
        } else {
            Err(ResolveTokenError::Transport(msg))
        };
    }
    let val: Value = serde_json::from_str(&body)
        .map_err(|_| ResolveTokenError::Transport("解析 OAuth 令牌响应失败".to_owned()))?;
    let access_token = val["access_token"]
        .as_str()
        .filter(|s| {
            !s.is_empty() && !s.chars().any(|c| c.is_control() || c.is_whitespace())
        })
        .ok_or_else(|| {
            ResolveTokenError::Transport("OAuth 令牌响应缺少有效 access_token".to_owned())
        })?
        .to_owned();
    let refresh_token = val["refresh_token"]
        .as_str()
        .filter(|s| !s.trim().is_empty() && !s.chars().any(char::is_control))
        .map(str::to_owned);
    let scope = val["scope"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned);
    let ttl_secs = val.get("expires_in").and_then(parse_expires_in_secs);
    let expires_at_unix = ttl_secs.map(|secs| {
        if secs <= 0 {
            request_started
        } else {
            request_started.saturating_add(secs)
        }
    });

    Ok(TokenExchangeResponse {
        access_token,
        refresh_token,
        scope,
        expires_at_unix,
        ttl_secs,
    })
}

fn generate_random_urlsafe_token() -> String {
    let mut bytes = [0u8; 48];
    for chunk in bytes.as_chunks_mut::<16>().0 {
        chunk.copy_from_slice(uuid::Uuid::new_v4().as_bytes());
    }
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

fn pkce_s256_challenge(verifier: &str) -> String {
    let digest = sha256_bytes(verifier.as_bytes());
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(digest)
}

fn sha256_hex(input: &[u8]) -> String {
    let digest = sha256_bytes(input);
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

/// Pure-Rust RFC 6234 SHA-256 implementation (used for PKCE `S256` and keyring account hashing
/// without adding extra Cargo dependencies).
fn sha256_bytes(data: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = data.to_vec();
    padded.push(0x80);
    while (padded.len() % 64) != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    for block in padded.as_chunks::<64>().0 {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                block[i * 4],
                block[i * 4 + 1],
                block[i * 4 + 2],
                block[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }

        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }

        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }

    let mut out = [0u8; 32];
    for (i, word) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_and_pkce_s256_match_rfc_vectors() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        // RFC 7636 Appendix B test vector
        assert_eq!(
            pkce_s256_challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
    }

    #[test]
    fn parses_www_authenticate_bearer_header_with_metadata_and_scope() {
        let header = r#"Bearer resource_metadata="https://mcp-http.prod.corp.example.com/.well-known/oauth-protected-resource/mcp", scope="corp:app:read""#;
        let parsed = parse_www_authenticate_bearer(header).expect("parsed");
        assert_eq!(
            parsed.resource_metadata.as_deref(),
            Some("https://mcp-http.prod.corp.example.com/.well-known/oauth-protected-resource/mcp")
        );
        assert_eq!(parsed.scope.as_deref(), Some("corp:app:read"));
    }

    #[test]
    fn canonicalizes_mcp_urls_stripping_queries_and_rejecting_userinfo() {
        assert_eq!(
            canonical_mcp_url("HTTP://Example.COM:80/mcp/"),
            Some("http://example.com/mcp".to_owned())
        );
        assert_eq!(
            canonical_mcp_url("https://example.com:443/mcp/?token=secret#frag"),
            Some("https://example.com/mcp".to_owned())
        );
        assert_eq!(
            canonical_mcp_url("https://user:pass@example.com/mcp"),
            None
        );
        assert_eq!(canonical_mcp_url("ftp://example.com/mcp"), None);
    }

    #[test]
    fn validates_oauth_endpoints_against_uri_schemes_downgrade_ssrf_and_mixup() {
        let https_srv = Url::parse("https://mcp.corp.example.com/mcp").unwrap();
        let auth_as = Url::parse("https://auth.corp.example.com").unwrap();

        // Valid HTTPS endpoint sharing AS origin passes.
        assert!(
            validate_oauth_endpoint_url(
                "https://auth.corp.example.com/oauth2/authorize",
                &https_srv,
                Some(&auth_as)
            )
            .is_ok()
        );
        // Arbitrary OS schemes rejected.
        assert!(validate_oauth_endpoint_url("file:///etc/passwd", &https_srv, None).is_err());
        assert!(validate_oauth_endpoint_url("javascript:alert(1)", &https_srv, None).is_err());
        assert!(validate_oauth_endpoint_url("ms-msdt:id", &https_srv, None).is_err());
        // HTTPS -> HTTP downgrade rejected.
        assert!(
            validate_oauth_endpoint_url("http://auth.corp.example.com/token", &https_srv, None)
                .is_err()
        );
        // Loopback / cloud metadata SSRF rejected for non-loopback MCP server.
        assert!(
            validate_oauth_endpoint_url("https://127.0.0.1:9000/token", &https_srv, None).is_err()
        );
        assert!(
            validate_oauth_endpoint_url("https://169.254.169.254/latest", &https_srv, None)
                .is_err()
        );
        // Cross-origin token endpoint (mix-up) rejected.
        assert!(
            validate_oauth_endpoint_url(
                "https://evil.example.net/oauth2/token",
                &https_srv,
                Some(&auth_as)
            )
            .is_err()
        );
        // Resource mix-up validation.
        assert!(resource_matches_server(
            "https://mcp.corp.example.com/mcp",
            "https://mcp.corp.example.com/mcp"
        ));
        assert!(resource_matches_server(
            "https://mcp.corp.example.com",
            "https://mcp.corp.example.com/mcp"
        ));
        assert!(!resource_matches_server(
            "https://other.corp.example.com/mcp",
            "https://mcp.corp.example.com/mcp"
        ));
    }

    #[test]
    fn sse_and_json_rpc_payload_parser_extracts_tool_lists() {
        let sse = "event: message\ndata: {\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{\"tools\":[{\"name\":\"a\"},{\"name\":\"b\"}]}}\n\n";
        let val = parse_jsonrpc_or_sse_payload(sse).expect("sse");
        assert_eq!(val.pointer("/result/tools").unwrap().as_array().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn oauth_manager_isolates_secrets_clears_stale_on_relogin_and_cleans_up_on_logout() {
        let db = Database::open_in_memory().expect("db");
        let secrets = Arc::new(OsSecretStore::in_memory());
        let mgr = McpOAuthManager::new(db.clone(), secrets.clone(), Arc::new(EnvProxyCache::new()));
        let url = "http://mcp.corp.example.com/mcp";
        let canonical = canonical_mcp_url(url).unwrap();
        let meta = McpOAuthMeta {
            canonical_url: canonical.clone(),
            server_url: canonical.clone(),
            resource: canonical.clone(),
            token_endpoint: "http://mcp.corp.example.com/oauth2/token".to_owned(),
            client_id: "cid-1".to_owned(),
            scope: Some("corp:app:read".to_owned()),
            expires_at_unix: Some(chrono::Utc::now().timestamp() + 3600),
            has_refresh_token: true,
            has_client_secret: true,
            ttl_secs: Some(3600),
            updated_at: chrono::Utc::now().to_rfc3339(),
        };
        mgr.replace_oauth_session_async(
            &canonical,
            meta.clone(),
            "secret-access-tok",
            Some("secret-refresh-tok"),
            Some("secret-client-sec"),
        )
        .await
        .expect("persist");

        // SQLite KV stores metadata only, never access/refresh/client secrets.
        let kv_raw = db.get_kv(OAUTH_INDEX_KV_KEY).unwrap().unwrap();
        assert!(!kv_raw.contains("secret-access-tok"));
        assert!(!kv_raw.contains("secret-refresh-tok"));
        assert!(!kv_raw.contains("secret-client-sec"));

        let resolved = mgr
            .resolve_or_refresh_bearer_token(
                &ExecutionEnv::Local,
                &ResolvedAgentProxy::Direct,
                url,
                false,
            )
            .await
            .expect("resolve");
        assert_eq!(resolved.as_deref(), Some("secret-access-tok"));

        // Re-login without refresh_token or client_secret MUST forget stale secrets in keyring.
        let meta2 = McpOAuthMeta {
            has_refresh_token: false,
            has_client_secret: false,
            client_id: "cid-2".to_owned(),
            ..meta
        };
        mgr.replace_oauth_session_async(&canonical, meta2, "secret-access-tok-2", None, None)
            .await
            .expect("relogin");
        let hash = keyring_prefix(&canonical);
        assert!(secrets.load(&format!("{hash}-rt")).unwrap().is_none());
        assert!(secrets.load(&format!("{hash}-cs")).unwrap().is_none());

        mgr.logout_async(url).await.expect("logout");
        assert!(!mgr.has_token_for_url(url));
        assert_eq!(
            mgr.resolve_or_refresh_bearer_token(
                &ExecutionEnv::Local,
                &ResolvedAgentProxy::Direct,
                url,
                false,
            )
            .await
            .unwrap(),
            None
        );
    }

    #[test]
    fn builds_http_client_for_socks5_and_http_proxies() {
        assert!(
            build_mcp_http_client_sync(Some("http://127.0.0.1:7897"), "localhost,127.0.0.1,::1")
                .is_ok()
        );
        assert!(
            build_mcp_http_client_sync(Some("socks5://127.0.0.1:7897"), "localhost,127.0.0.1,::1")
                .is_ok()
        );
        assert!(
            build_mcp_http_client_sync(Some("socks5h://127.0.0.1:7897"), "localhost,127.0.0.1,::1")
                .is_ok()
        );
    }

    #[tokio::test]
    async fn concurrent_oauth_saves_and_logout_never_lose_updates_or_resurrect() {
        let db = Database::open_in_memory().unwrap();
        let secrets = Arc::new(OsSecretStore::in_memory());
        let proxy_cache = Arc::new(EnvProxyCache::new());
        let mgr = Arc::new(McpOAuthManager::new(
            db.clone(),
            Arc::clone(&secrets),
            Arc::clone(&proxy_cache),
        ));

        let url_a = "https://mcp-a.corp.example.com/mcp";
        let url_b = "https://mcp-b.corp.example.com/mcp";
        let canon_a = canonical_mcp_url(url_a).unwrap();
        let canon_b = canonical_mcp_url(url_b).unwrap();

        let make_meta = |canon: &str, cid: &str| McpOAuthMeta {
            canonical_url: canon.to_owned(),
            server_url: canon.to_owned(),
            resource: canon.to_owned(),
            token_endpoint: "https://oauth.corp.example.com/token".to_owned(),
            client_id: cid.to_owned(),
            scope: Some("read".to_owned()),
            expires_at_unix: Some(chrono::Utc::now().timestamp() + 3600),
            has_refresh_token: true,
            has_client_secret: false,
            ttl_secs: Some(3600),
            updated_at: chrono::Utc::now().to_rfc3339(),
        };

        // 1. Concurrent logins for two distinct servers must BOTH persist into SQLite KV.
        let (ra, rb) = tokio::join!(
            mgr.replace_oauth_session_async(&canon_a, make_meta(&canon_a, "cid-a"), "at-a", Some("rt-a"), None),
            mgr.replace_oauth_session_async(&canon_b, make_meta(&canon_b, "cid-b"), "at-b", Some("rt-b"), None),
        );
        ra.unwrap();
        rb.unwrap();

        let reloaded = McpOAuthManager::new(db.clone(), Arc::clone(&secrets), Arc::clone(&proxy_cache));
        assert!(reloaded.has_token_for_url(url_a));
        assert!(reloaded.has_token_for_url(url_b));

        // 2. Capture generation before logout, then verify stale refresh write cannot resurrect A.
        let stale_gen = mgr.current_generation(&canon_a);
        mgr.logout_async(url_a).await.unwrap();
        mgr.update_refreshed_tokens_async(
            &canon_a,
            stale_gen,
            make_meta(&canon_a, "cid-a"),
            "resurrected-at",
            Some("resurrected-rt"),
        )
        .await
        .unwrap();

        let reloaded_after = McpOAuthManager::new(db, Arc::clone(&secrets), proxy_cache);
        assert!(!reloaded_after.has_token_for_url(url_a));
        assert!(reloaded_after.has_token_for_url(url_b));
        let hash_a = keyring_prefix(&canon_a);
        assert!(secrets.load(&format!("{hash_a}-at")).unwrap().is_none());
        assert!(secrets.load(&format!("{hash_a}-rt")).unwrap().is_none());

        // 3. Multi-host IdP endpoints (e.g. separate accounts / oauth2 hosts) are accepted while
        //    downgrades and non-HTTP(S) schemes remain blocked.
        let mcp_url = Url::parse("https://mcp.corp.example.com/mcp").unwrap();
        assert!(
            validate_oauth_endpoint_url("https://oauth2.idp.example.com/token", &mcp_url, None)
                .is_ok()
        );
        assert!(
            validate_oauth_endpoint_url("http://oauth2.idp.example.com/token", &mcp_url, None)
                .is_err()
        );
    }
}
