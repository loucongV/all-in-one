//! Bridges AIO's existing SSH Host library (`aio_platform::ssh::Host`) into `ide_db::DbSsh`
//! so database connections can one-click reuse jump hosts and their OS keyring credentials.

use aio_platform::ssh::{Auth, Host};
use ide_db::{DbSsh, DbSshAuth};

/// Result of converting an AIO SSH `Host` into `ide-db` tunnel settings.
#[derive(Debug, Clone)]
pub struct MappedSshTunnel {
    pub ssh: DbSsh,
    /// Optional password or private-key passphrase retrieved in-memory from AIO's OS keyring.
    pub secret: Option<String>,
}

/// Maps an AIO `Host` profile into an enabled `ide_db::DbSsh` configuration and attempts to
/// load its saved password/passphrase from the OS keyring (strictly in memory).
pub fn map_aio_host_to_ssh(host: &Host) -> MappedSshTunnel {
    let auth = match host.auth {
        Auth::Password => DbSshAuth::Password,
        Auth::Key => DbSshAuth::KeyPair,
        Auth::Agent => DbSshAuth::OpenSsh,
    };
    let secret = match aio_platform::ssh::read_secret(host) {
        Ok(Some(s)) => Some(s.to_string()),
        Ok(None) => None,
        Err(err) => {
            tracing::warn!(host = %host.name, %err, "无法读取 AIO SSH 主机保存的凭据");
            None
        }
    };
    MappedSshTunnel {
        ssh: DbSsh {
            enabled: true,
            config: String::new(),
            host: host.address.clone(),
            port: Some(host.port),
            user: host.user.clone(),
            auth,
            key_file: host.identity.clone(),
            // Secrets stay managed by AIO's keyring, not duplicated into ide-db's file.
            save_secret: false,
        },
        secret,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_aio_ssh_host_auth_and_endpoint_fields() {
        let host = Host {
            name: "prod-bastion".into(),
            address: "10.0.1.5".into(),
            port: 2222,
            user: "ops".into(),
            auth: Auth::Key,
            identity: "/home/ops/.ssh/id_ed25519".into(),
            ..Host::default()
        };
        let mapped = map_aio_host_to_ssh(&host);
        assert!(mapped.ssh.enabled);
        assert_eq!(mapped.ssh.host, "10.0.1.5");
        assert_eq!(mapped.ssh.port, Some(2222));
        assert_eq!(mapped.ssh.user, "ops");
        assert_eq!(mapped.ssh.auth, DbSshAuth::KeyPair);
        assert_eq!(mapped.ssh.key_file, "/home/ops/.ssh/id_ed25519");
        assert!(!mapped.ssh.save_secret);
    }
}
