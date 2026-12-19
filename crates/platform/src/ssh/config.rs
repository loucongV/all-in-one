use super::{Auth, Host};
use crate::ExecutionEnv;
use anyhow::{Context, Result, ensure};

pub struct Import {
    pub hosts: Vec<Host>,
    pub skipped: usize,
}

async fn ssh_home(env: &ExecutionEnv) -> Result<String> {
    if env.is_wsl() {
        let result = env.exec("printenv", &["HOME"], None).await?;
        ensure!(
            result.success() && result.stdout.starts_with('/'),
            "无法定位 WSL 用户目录"
        );
        Ok(format!("{}/.ssh", result.stdout.trim_end()))
    } else {
        Ok(dirs::home_dir()
            .context("找不到用户目录")?
            .join(".ssh")
            .display()
            .to_string())
    }
}

/// Only probe standard identity filenames. Private key contents stay with OpenSSH.
pub async fn discover(env: &ExecutionEnv) -> Result<Vec<String>> {
    let home = ssh_home(env).await?;
    let mut paths = Vec::new();
    for name in [
        "id_ed25519",
        "id_ecdsa",
        "id_rsa",
        "id_ed25519_sk",
        "id_ecdsa_sk",
    ] {
        let path = format!("{home}/{name}");
        let exists = if env.is_wsl() {
            env.exec("test", &["-f", &path], None).await?.success()
        } else {
            tokio::fs::try_exists(&path).await?
        };
        if exists {
            paths.push(path);
        }
    }
    Ok(paths)
}

impl Import {
    pub async fn read(env: &ExecutionEnv) -> Result<Self> {
        let home = ssh_home(env).await?;
        let bytes = env
            .read_file_bytes(&format!("{home}/config"), 1024 * 1024)
            .await
            .context("无法读取所选环境的 ~/.ssh/config")?;
        Ok(Self::parse(std::str::from_utf8(&bytes)?, env))
    }

    // Parse a static subset. Never execute Match, expand Include or evaluate shell commands.
    pub fn parse(config: &str, env: &ExecutionEnv) -> Self {
        let mut imported = Self {
            hosts: vec![],
            skipped: 0,
        };
        let mut names: Vec<&str> = Vec::new();
        let mut options = std::collections::HashMap::new();
        for line in config.lines().chain(std::iter::once("Host ")) {
            let raw = line.split('#').next().unwrap_or("").trim();
            if raw.is_empty() {
                continue;
            }
            let (key, val) = raw.split_once([' ', '\t', '=']).unwrap_or((raw, ""));
            let key = key.to_ascii_lowercase();
            let val = val.trim_start_matches([' ', '\t', '=']).trim_matches('"');
            if !matches!(key.as_str(), "host" | "match") {
                options.entry(key).or_insert(val);
                continue;
            }
            for name in names.drain(..) {
                let get = |key: &str| options.get(key).copied().unwrap_or("");
                let mut host = Host {
                    env: env.clone(),
                    name: String::from(name),
                    address: options.get("hostname").copied().unwrap_or(name).to_string(),
                    port: options
                        .get("port")
                        .map_or(22, |p| p.parse().unwrap_or_default()),
                    user: get("user").into(),
                    identity: get("identityfile").into(),
                    jump: get("proxyjump").into(),
                    ..Host::default()
                };
                if host.jump == "none" {
                    host.jump.clear();
                }
                if let Some(v) = options.get("connecttimeout") {
                    host.timeout = v.parse().unwrap_or(0);
                }
                if let Some(v) = options.get("serveraliveinterval") {
                    let Ok(value) = v.parse() else {
                        imported.skipped += 1;
                        continue;
                    };
                    host.keepalive = value;
                }
                if host.identity == "none" {
                    host.auth = Auth::Agent;
                    host.identity.clear();
                } else if host.identity.is_empty()
                    && get("preferredauthentications").starts_with("password")
                {
                    host.auth = Auth::Password;
                }
                if name.contains(['*', '?', '!'])
                    || options.contains_key("proxycommand")
                    || host.validate().is_err()
                    || imported.hosts.iter().any(|h| h.name == host.name)
                {
                    imported.skipped += 1;
                    continue;
                }
                imported.hosts.push(host);
            }
            options.clear();
            if key == "host" {
                names.extend(val.split_whitespace());
            }
        }
        imported
    }
}
